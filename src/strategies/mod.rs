//! The strategy interface (`Strategy`, `Action`, `Context`) and the list of
//! strategy files. Each strategy lives in its own file in this folder;
//! shared indicators live in `indicators/`.
//! To add strategies, write in pub mod {new_strategy} and copy paste the
//! match arm in fn build

pub mod indicators;
pub mod sma_crossover;

pub fn build(name: &str, params: toml::Table) -> Result<Box<dyn Strategy>, String> {
    match name {
        "sma_crossover" => Ok(Box::new(sma_crossover::SMACrossover::new(parse(params)?)?)),
        other => Err(format!("unknown strategy '{other}'")),
    }
}

use chrono::{DateTime, Utc};

use crate::broker::Broker;
use crate::data::Bar;
use std::collections::BTreeMap;

use serde::de::DeserializeOwned;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Buy { ticker: String, weight: f64 },
    Sell { ticker: String, frac: f64 },
}

pub struct Context<'a> {
    pub ts: DateTime<Utc>,
    pub bars: &'a BTreeMap<String, Bar>,
    pub broker: &'a Broker,
}

pub trait Strategy {
    fn on_start(&mut self, _tickers: &[String]) {}
    fn on_bars(&mut self, ctx: &Context, actions: &mut Vec<Action>);
}

fn parse<P: DeserializeOwned>(params: toml::Table) -> Result<P, String> {
    params
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    /// The error from `build` (Box<dyn Strategy> isn't Debug, so no unwrap_err).
    fn error(name: &str, text: &str) -> String {
        match build(name, params(text)) {
            Ok(_) => panic!("expected an error"),
            Err(e) => e,
        }
    }

    #[test]
    fn builds_strategy_by_name() {
        assert!(build("sma_crossover", params("fast = 2\nslow = 3")).is_ok());
    }

    #[test]
    fn empty_params_use_defaults() {
        assert!(build("sma_crossover", toml::Table::new()).is_ok());
    }

    #[test]
    fn unknown_strategy_is_an_error() {
        let e = error("sma_crosover", "");
        assert!(e.contains("unknown strategy 'sma_crosover'"), "{e}");
    }

    #[test]
    fn unknown_param_is_an_error() {
        let e = error("sma_crossover", "fsat = 20");
        assert!(e.contains("unknown field `fsat`"), "{e}");
    }

    #[test]
    fn wrong_type_is_an_error() {
        let e = error("sma_crossover", "fast = \"twenty\"");
        assert!(e.contains("invalid type"), "{e}");
    }

    #[test]
    fn params_reach_the_strategy() {
        // fast >= slow is rejected by SMACrossover::new, so this error proves
        // the values were passed through (the defaults 30/90 are valid).
        assert!(build("sma_crossover", params("fast = 50\nslow = 20")).is_err());
    }

    #[test]
    fn weights_table_is_read() {
        assert!(
            build(
                "sma_crossover",
                params("weights = { AAPL = 0.6, MSFT = 0.4 }")
            )
            .is_ok()
        );
        let e = error("sma_crossover", "weights = { AAPL = \"lots\" }");
        assert!(e.contains("invalid type"), "{e}");
    }
}
