use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::broker::BrokerConfig;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RunConfig {
    pub strategy: String,
    pub tickers: Option<Vec<String>>, // None = every CSV in `data`
    pub data: PathBuf,
    pub out: PathBuf,
    pub broker: BrokerConfig,                      // the [broker] table
    pub params: toml::Table,                       // the [params] table, read by build()
    pub sweep: BTreeMap<String, Vec<toml::Value>>, // the [sweep] table; empty = single run
    pub periods_per_year: f64,                     // daily 252, US hourly 1638
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            strategy: String::new(),
            tickers: None,
            data: PathBuf::from("data"),
            out: PathBuf::from("results"),
            broker: BrokerConfig::default(),
            params: toml::Table::new(),
            sweep: BTreeMap::new(),
            periods_per_year: 252.0,
        }
    }
}

impl RunConfig {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, Box<dyn std::error::Error>> {
        let path = path.as_ref();
        let config_file =
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let config =
            toml::from_str(&config_file).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(config)
    }

    pub fn set_param(&mut self, key_value: &str) -> Result<(), String> {
        let Some((key, value)) = key_value.split_once('=') else {
            return Err(format!("--param {key_value}: expected key=value"));
        };

        let mut doc: toml::Table = toml::from_str(&format!("v = {value}"))
            .map_err(|e| format!("--param {key_value}: {e}"))?;

        let parsed = doc.remove("v").unwrap();
        self.params.insert(key.trim().to_string(), parsed);
        Ok(())
    }

    /// Every [sweep] combination on top of [params]; no [sweep] gives [params] alone.
    pub fn sweep_sets(&self) -> Vec<toml::Table> {
        self.sweep
            .iter()
            .fold(vec![self.params.clone()], |sets, (key, values)| {
                sets.iter()
                    .flat_map(|set| {
                        values.iter().map(move |value| {
                            let mut new_set = set.clone();
                            new_set.insert(key.clone(), value.clone());
                            new_set
                        })
                    })
                    .collect()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `text` to a fresh temp file and returns its path.
    fn write_config(name: &str, text: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "backtest_engine_{name}_{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, text).unwrap();
        path
    }

    fn read(name: &str, text: &str) -> Result<RunConfig, String> {
        let path = write_config(name, text);
        let result = RunConfig::from_file(&path).map_err(|e| e.to_string());
        std::fs::remove_file(&path).unwrap();
        result
    }

    #[test]
    fn defaults() {
        let c = RunConfig::default();
        assert_eq!(c.strategy, "");
        assert_eq!(c.tickers, None);
        assert_eq!(c.data, PathBuf::from("data"));
        assert_eq!(c.out, PathBuf::from("results"));
        assert_eq!(c.broker.starting_cash, 10000.0);
        assert!(c.params.is_empty());
        assert!(c.sweep.is_empty());
    }

    #[test]
    fn reads_a_full_file() {
        let c = read(
            "full",
            r#"
strategy = "sma_crossover"
tickers = ["AAPL", "MSFT"]
data = "other_data"
out = "results/sma"

[broker]
starting_cash = 5000
commission_rate = 0.001

[params]
fast = 20
weights = { AAPL = 0.6, MSFT = 0.4 }

[sweep]
slow = [50, 100, 200]
"#,
        )
        .unwrap();
        assert_eq!(c.strategy, "sma_crossover");
        assert_eq!(
            c.tickers,
            Some(vec!["AAPL".to_string(), "MSFT".to_string()])
        );
        assert_eq!(c.data, PathBuf::from("other_data"));
        assert_eq!(c.out, PathBuf::from("results/sma"));
        assert_eq!(c.broker.starting_cash, 5000.0);
        assert_eq!(c.broker.commission_rate, 0.001);
        assert_eq!(c.params["fast"].as_integer(), Some(20));
        assert!(c.params["weights"].is_table());
        assert_eq!(c.sweep["slow"].len(), 3);
    }

    #[test]
    fn missing_keys_use_defaults() {
        let c = read("minimal", "strategy = \"sma_crossover\"").unwrap();
        assert_eq!(c.strategy, "sma_crossover");
        assert_eq!(c.tickers, None);
        assert_eq!(c.data, PathBuf::from("data"));
        assert_eq!(c.broker.starting_cash, 10000.0);
        assert!(c.params.is_empty());
    }

    #[test]
    fn unknown_key_is_an_error_naming_the_file() {
        let e = read("typo", "stratgy = \"sma_crossover\"").unwrap_err();
        assert!(e.contains("unknown field `stratgy`"), "{e}");
        assert!(e.contains("backtest_engine_typo_"), "{e}");
    }

    #[test]
    fn missing_file_is_an_error_naming_the_file() {
        let e = RunConfig::from_file("configs/does_not_exist.toml").unwrap_err();
        assert!(e.to_string().contains("configs/does_not_exist.toml"), "{e}");
    }

    #[test]
    fn set_param_converts_values() {
        let mut c = RunConfig::default();
        c.set_param("fast=20").unwrap();
        c.set_param("rate=0.5").unwrap();
        c.set_param("periods=[5, 10]").unwrap();
        c.set_param("weights={ AAPL = 0.6 }").unwrap();
        assert_eq!(c.params["fast"].as_integer(), Some(20));
        assert_eq!(c.params["rate"].as_float(), Some(0.5));
        assert_eq!(c.params["periods"].as_array().unwrap().len(), 2);
        assert_eq!(c.params["weights"]["AAPL"].as_float(), Some(0.6));
    }

    #[test]
    fn set_param_overrides_the_file() {
        let mut c = read("override", "[params]\nfast = 50\nslow = 200").unwrap();
        c.set_param("fast=20").unwrap();
        assert_eq!(c.params["fast"].as_integer(), Some(20));
        assert_eq!(c.params["slow"].as_integer(), Some(200));
    }

    #[test]
    fn set_param_without_equals_is_an_error() {
        let e = RunConfig::default().set_param("fast").unwrap_err();
        assert!(e.contains("expected key=value"), "{e}");
    }

    #[test]
    fn set_param_bad_value_is_an_error() {
        // TOML strings need quotes, so a bare word is not a value.
        assert!(RunConfig::default().set_param("fast=twenty").is_err());
    }

    /// Each set's swept values as "key=value" strings, for compact asserts.
    fn summarize(sets: &[toml::Table], keys: &[&str]) -> Vec<String> {
        sets.iter()
            .map(|set| {
                keys.iter()
                    .map(|k| format!("{k}={}", set[*k]))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    #[test]
    fn no_sweep_gives_params_alone() {
        let c = read("nosweep", "[params]\nfast = 20").unwrap();
        assert_eq!(c.sweep_sets(), vec![c.params.clone()]);
    }

    #[test]
    fn one_swept_key_gives_one_set_per_value() {
        let c = read("onekey", "[sweep]\nfast = [5, 10, 20]").unwrap();
        assert_eq!(
            summarize(&c.sweep_sets(), &["fast"]),
            ["fast=5", "fast=10", "fast=20"]
        );
    }

    #[test]
    fn two_swept_keys_give_every_combination_in_order() {
        let c = read("twokeys", "[sweep]\nslow = [50, 100]\nfast = [5, 10]").unwrap();
        // Keys go alphabetically (fast, then slow), so slow changes fastest.
        assert_eq!(
            summarize(&c.sweep_sets(), &["fast", "slow"]),
            [
                "fast=5 slow=50",
                "fast=5 slow=100",
                "fast=10 slow=50",
                "fast=10 slow=100"
            ]
        );
    }

    #[test]
    fn fixed_params_are_in_every_set_and_sweep_wins_a_clash() {
        let c = read(
            "clash",
            "[params]\nfast = 99\nweights = { AAPL = 1.0 }\n[sweep]\nfast = [5, 10]",
        )
        .unwrap();
        let sets = c.sweep_sets();
        assert_eq!(summarize(&sets, &["fast"]), ["fast=5", "fast=10"]);
        assert!(
            sets.iter()
                .all(|s| s["weights"]["AAPL"].as_float() == Some(1.0))
        );
    }

    #[test]
    fn an_empty_value_list_gives_no_sets() {
        let c = read("empty", "[sweep]\nfast = []").unwrap();
        assert!(c.sweep_sets().is_empty());
    }
}
