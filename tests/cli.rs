//! The binary end to end: TOML config and flags in, CSVs out (two_tickers fixture).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh, empty folder under the system temp dir, unique per test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("backtest_cli_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `config` into `dir` and runs the binary on it with `extra` flags.
fn run(dir: &Path, config: &str, extra: &[&str]) -> Output {
    let path = dir.join("run.toml");
    std::fs::write(&path, config).unwrap();
    Command::new(env!("CARGO_BIN_EXE_backtest_engine"))
        .arg("--config")
        .arg(&path)
        .args(extra)
        .output()
        .unwrap()
}

fn two_tickers_config(out: &Path) -> String {
    format!(
        r#"
strategy = "sma_crossover"
data = "tests/fixtures/two_tickers"
out = "{}"

[params]
fast = 2
slow = 3
"#,
        out.display()
    )
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn config_run_writes_the_known_answer() {
    let dir = temp_dir("known");
    let out = dir.join("results");
    let output = run(&dir, &two_tickers_config(&out), &[]);
    assert!(output.status.success(), "{}", stderr(&output));

    let trades = std::fs::read_to_string(out.join("trades.csv")).unwrap();
    let rows: Vec<&str> = trades.lines().collect();
    assert_eq!(rows[0], "ts,ticker,side,shares,price_per_share,commission");
    let short: Vec<String> = rows[1..]
        .iter()
        .map(|r| r.split(',').skip(1).take(3).collect::<Vec<_>>().join(","))
        .collect();
    assert_eq!(short, ["A,Buy,500", "A,Sell,500", "B,Buy,250", "A,Buy,440"]);

    let equity = std::fs::read_to_string(out.join("equity.csv")).unwrap();
    let last = equity.lines().last().unwrap();
    assert_eq!(
        last.split(',').nth(1).unwrap().parse::<f64>().unwrap(),
        11970.0
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn flags_override_the_config() {
    // --tickers A (all-in at weight 1) and another --out.
    let dir = temp_dir("override");
    let other_out = dir.join("other");
    let output = run(
        &dir,
        &two_tickers_config(&dir.join("results")),
        &["--tickers", "A", "--out", other_out.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        !dir.join("results").exists(),
        "config's out should be overridden"
    );
    let trades = std::fs::read_to_string(other_out.join("trades.csv")).unwrap();
    assert!(
        trades.lines().skip(1).all(|r| r.contains(",A,")),
        "{trades}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn param_flag_overrides_the_config() {
    // fast=3 slow=3 is invalid, so the error proves the flag got through.
    let dir = temp_dir("param");
    let output = run(
        &dir,
        &two_tickers_config(&dir.join("results")),
        &["--param", "fast=3"],
    );
    assert!(!output.status.success());
    assert!(stderr(&output).contains("fast (3)"), "{}", stderr(&output));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn missing_strategy_is_an_error() {
    let dir = temp_dir("nostrategy");
    let output = run(&dir, "data = \"tests/fixtures/two_tickers\"", &[]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("no `strategy` set"),
        "{}",
        stderr(&output)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unknown_strategy_is_an_error() {
    let dir = temp_dir("unknown");
    let output = run(
        &dir,
        &two_tickers_config(&dir.join("results")),
        &["--strategy", "nope"],
    );
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("unknown strategy 'nope'"),
        "{}",
        stderr(&output)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

fn sweep_config(out: &Path, fast: &str, slow: &str) -> String {
    format!(
        "strategy = \"sma_crossover\"\ndata = \"tests/fixtures/two_tickers\"\nout = \"{}\"\n\
         [sweep]\nfast = {fast}\nslow = {slow}\n",
        out.display()
    )
}

#[test]
fn sweep_writes_one_row_per_valid_combination() {
    let dir = temp_dir("sweep");
    let out = dir.join("results");
    let output = run(&dir, &sweep_config(&out, "[2, 3]", "[3]"), &[]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("skipped 3 3: fast (3)"),
        "{}",
        stderr(&output)
    );

    let summary = std::fs::read_to_string(out.join("summary.csv")).unwrap();
    let lines: Vec<&str> = summary.lines().collect();
    assert_eq!(
        lines[0],
        "fast,slow,total_return,cagr,volatility,sharpe,max_drawdown"
    );
    assert_eq!(lines.len(), 2, "{summary}");
    // 10000 -> 11970, as in the known answer.
    let total_return: f64 = lines[1].split(',').nth(2).unwrap().parse().unwrap();
    assert!(
        lines[1].starts_with("2,3,") && (total_return - 0.197).abs() < 1e-9,
        "{summary}"
    );
    assert!(!out.join("trades.csv").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sweep_where_every_combination_fails_is_an_error() {
    let dir = temp_dir("sweepfail");
    let output = run(&dir, &sweep_config(&dir.join("results"), "[5]", "[3]"), &[]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("every parameter combination failed"),
        "{}",
        stderr(&output)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
