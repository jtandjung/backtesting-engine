//! Binary entry point. Command-line entry point for now (TOML configs later).

use std::{collections::BTreeMap, fs::File, fs::create_dir_all, path::PathBuf};

use backtest_engine::{
    broker::BrokerConfig,
    data::{list_tickers, load_tickers},
    engine::Engine,
    metrics::{write_equity, write_trades},
    strategy::{SMACrossover, Strategy},
};
use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(version, about, long_about=None)]
struct Args {
    /// Source data folder
    #[arg(short, long, default_value = "data")]
    data: PathBuf,

    /// Output folder
    #[arg(short, long, default_value = "results")]
    out: PathBuf,

    /// Tickers to run backtest on
    #[arg(short, long, value_delimiter = ',')]
    tickers: Vec<String>,

    #[arg(long, default_value_t = 10000.0)]
    starting_cash: f64,

    #[arg(long, default_value_t = 0.0)]
    commission_rate: f64,

    #[arg(long, default_value_t = 0.0)]
    slippage_rate: f64,

    /// Backtesting strategy
    #[command(subcommand)]
    strategy: StrategySubcommand,
}

#[derive(Subcommand, Debug)]
enum StrategySubcommand {
    /// SMA crossover strategy
    Sma {
        #[arg(short, long, default_value_t = 30)]
        fast: usize,

        #[arg(short, long, default_value_t = 90)]
        slow: usize,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();

    let make_strategy = || -> Box<dyn Strategy> {
        match &args.strategy {
            StrategySubcommand::Sma { fast, slow } => Box::new(SMACrossover::new(*fast, *slow)),
        }
    };

    let tickers = if args.tickers.is_empty() {
        list_tickers(&args.data)?
    } else {
        args.tickers.clone()
    };

    let weight = 1.0 / tickers.len() as f64;

    let mut weights_dict = BTreeMap::new();
    let mut strategies_dict: BTreeMap<String, Box<dyn Strategy>> = BTreeMap::new();
    for ticker in &tickers {
        weights_dict.insert(ticker.clone(), weight);
        strategies_dict.insert(ticker.clone(), make_strategy());
    }

    let names: Vec<&str> = tickers.iter().map(String::as_str).collect();
    let data = load_tickers(&args.data, &names)?;

    let config = BrokerConfig {
        starting_cash: args.starting_cash,
        commission_rate: args.commission_rate,
        slippage_rate: args.slippage_rate,
    };

    let result = Engine::new(config, data, strategies_dict, weights_dict).run();

    create_dir_all(&args.out)?;
    write_equity(
        File::create(args.out.join("equity.csv"))?,
        &result.equity_curve,
    )?;
    write_trades(File::create(args.out.join("trades.csv"))?, &result.trades)?;
    Ok(())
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
    fn defaults() {
        let args = parse(&["sma"]).unwrap();
        assert!(
            args.tickers.is_empty(),
            "no --tickers means all tickers in --data"
        );
        assert_eq!(args.data, PathBuf::from("data"));
        assert_eq!(args.out, PathBuf::from("results"));
        assert_eq!(args.starting_cash, 10000.0);
        assert_eq!(args.commission_rate, 0.0);
        assert_eq!(args.slippage_rate, 0.0);
    }

    #[test]
    fn comma_separated_tickers_and_strategy_flags() {
        let args = parse(&[
            "--tickers",
            "AAPL,SPY",
            "--commission-rate",
            "0.001",
            "sma",
            "--fast",
            "20",
            "--slow",
            "50",
        ])
        .unwrap();
        assert_eq!(args.tickers, ["AAPL", "SPY"]);
        assert_eq!(args.commission_rate, 0.001);
        let StrategySubcommand::Sma { fast, slow } = args.strategy;
        assert_eq!((fast, slow), (20, 50));
    }

    #[test]
    fn strategy_is_required() {
        assert!(parse(&["--tickers", "AAPL"]).is_err());
    }

    #[test]
    fn strategy_flags_must_follow_the_subcommand() {
        assert!(parse(&["--fast", "20", "sma"]).is_err());
    }

    #[test]
    fn bad_number_is_an_error() {
        assert!(parse(&["--starting-cash", "lots", "sma"]).is_err());
    }
}
