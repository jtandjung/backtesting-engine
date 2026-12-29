//! General runner: config → strategy → engine (or a parallel sweep) → CSVs.

use std::{
    fs::{File, create_dir_all},
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
};

use backtest_engine::{
    config::RunConfig,
    data::{list_tickers, load_tickers},
    engine::Engine,
    metrics::{Metrics, swept_values, write_equity, write_metrics, write_summary, write_trades},
    strategies,
};
use clap::Parser;
use rayon::prelude::*;

#[derive(Parser, Debug)]
#[command(version, about, long_about=None)]
struct Args {
    /// Source data folder
    #[arg(short, long)]
    data: Option<PathBuf>,

    /// Output folder
    #[arg(short, long)]
    out: Option<PathBuf>,

    /// Tickers (default: every CSV in the data folder)
    #[arg(short, long, value_delimiter = ',')]
    tickers: Option<Vec<String>>,

    /// TOML config file (required)
    #[arg(short, long)]
    config: PathBuf,

    /// Strategy name (its file in src/strategies/)
    #[arg(short, long)]
    strategy: Option<String>,

    /// Strategy parameters as key=value, e.g. --param fast=20 slow=50
    #[arg(short, long, num_args = 1..)]
    param: Vec<String>,
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let mut config = RunConfig::from_file(&args.config)?;

    if let Some(strategy) = args.strategy {
        config.strategy = strategy;
    }
    if let Some(tickers) = args.tickers {
        config.tickers = Some(tickers);
    }
    if let Some(data) = args.data {
        config.data = data;
    }
    if let Some(out) = args.out {
        config.out = out;
    }
    for kv in &args.param {
        config.set_param(kv)?;
    }

    if config.strategy.is_empty() {
        return Err(format!(
            "{}: no `strategy` set (add it to the file or pass --strategy)",
            args.config.display()
        )
        .into());
    }

    let tickers = match &config.tickers {
        Some(t) => t.clone(),
        None => list_tickers(&config.data)?,
    };

    let names: Vec<&str> = tickers.iter().map(String::as_str).collect();
    let data = load_tickers(&config.data, &names)?;

    if config.sweep.is_empty() {
        let strategy = strategies::build(&config.strategy, config.params.clone())?;
        let result = Engine::new(config.broker, data, strategy).run();

        create_dir_all(&config.out)?;
        write_equity(
            File::create(config.out.join("equity.csv"))?,
            &result.equity_curve,
        )?;
        write_trades(File::create(config.out.join("trades.csv"))?, &result.trades)?;
        if let Some(metrics) = Metrics::from_curve(&result.equity_curve, config.periods_per_year) {
            write_metrics(File::create(config.out.join("metrics.csv"))?, &metrics)?;
        }
        Ok(())
    } else {
        let sets = config.sweep_sets();
        if sets.is_empty() {
            return Err("no sweep parameters".into());
        }

        let results: Vec<Result<Metrics, String>> = sets
            .par_iter()
            .map(|params| {
                let strategy = strategies::build(&config.strategy, params.clone())?;
                let result = Engine::new(config.broker, Arc::clone(&data), strategy).run();
                Metrics::from_curve(&result.equity_curve, config.periods_per_year)
                    .ok_or_else(|| "too few bars for metrics".to_string())
            })
            .collect();

        let mut trials = Vec::new();
        for (params, result) in sets.iter().zip(results) {
            match result {
                Ok(metrics) => trials.push((params, metrics)),
                Err(e) => eprintln!(
                    "skipped {}: {e}",
                    swept_values(&config.sweep, params).join(" ")
                ),
            }
        }
        if trials.is_empty() {
            return Err("every parameter combination failed".into());
        }

        create_dir_all(&config.out)?;
        write_summary(
            File::create(config.out.join("summary.csv"))?,
            &config.sweep,
            &trials,
        )?;
        Ok(())
    }
}

fn main() -> ExitCode {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &[&str]) -> Result<Args, clap::Error> {
        Args::try_parse_from(std::iter::once("backtest_engine").chain(args.iter().copied()))
    }

    #[test]
    fn cli_definition_is_valid() {
        Args::command().debug_assert();
    }

    #[test]
    fn config_is_required() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["--strategy", "sma_crossover"]).is_err());
    }

    #[test]
    fn only_config_leaves_everything_else_unset() {
        let args = parse(&["--config", "configs/sma_aapl.toml"]).unwrap();
        assert_eq!(args.config, PathBuf::from("configs/sma_aapl.toml"));
        assert_eq!(args.strategy, None);
        assert_eq!(args.tickers, None);
        assert_eq!(args.data, None);
        assert_eq!(args.out, None);
        assert!(args.param.is_empty());
    }

    #[test]
    fn every_flag_long_and_short() {
        let long = parse(&[
            "--config",
            "c.toml",
            "--strategy",
            "s",
            "--tickers",
            "AAPL,SPY",
            "--data",
            "d",
            "--out",
            "o",
            "--param",
            "fast=20",
        ])
        .unwrap();
        let short = parse(&[
            "-c", "c.toml", "-s", "s", "-t", "AAPL,SPY", "-d", "d", "-o", "o", "-p", "fast=20",
        ])
        .unwrap();
        for args in [long, short] {
            assert_eq!(args.config, PathBuf::from("c.toml"));
            assert_eq!(args.strategy.as_deref(), Some("s"));
            assert_eq!(
                args.tickers,
                Some(vec!["AAPL".to_string(), "SPY".to_string()])
            );
            assert_eq!(args.data, Some(PathBuf::from("d")));
            assert_eq!(args.out, Some(PathBuf::from("o")));
            assert_eq!(args.param, ["fast=20"]);
        }
    }

    #[test]
    fn param_takes_several_values_until_the_next_flag() {
        let args = parse(&[
            "-c", "c.toml", "--param", "fast=20", "slow=50", "--out", "o",
        ])
        .unwrap();
        assert_eq!(args.param, ["fast=20", "slow=50"]);
        assert_eq!(args.out, Some(PathBuf::from("o")));
    }

    #[test]
    fn repeated_param_flags_add_up() {
        let args = parse(&["-c", "c.toml", "--param", "fast=20", "--param", "slow=50"]).unwrap();
        assert_eq!(args.param, ["fast=20", "slow=50"]);
    }
}
