//! Binary entry point. Hardcoded ticker + params for now (TOML configs later).

use std::{collections::BTreeMap, fs::File};

use backtest_engine::{
    broker::BrokerConfig,
    data::load_tickers,
    engine::Engine,
    metrics::{write_equity, write_trades},
    strategy::{SMACrossover, Strategy},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let allocations = [("AAPL", 0.5), ("SPY", 0.5)];
    let commission_rate = 0.0;
    let slippage_rate = 0.0;
    let starting_cash = 10000.0;
    let make_strategy = |fast, slow| SMACrossover::new(fast, slow);

    let data = load_tickers("data", &allocations.map(|(t, _)| t))?;

    let config = BrokerConfig {
        starting_cash,
        commission_rate,
        slippage_rate,
    };

    let mut weights_dict = BTreeMap::new();
    let mut strategies_dict: BTreeMap<String, Box<dyn Strategy>> = BTreeMap::new();
    for (ticker, weight) in allocations {
        weights_dict.insert(ticker.to_string(), weight);
        strategies_dict.insert(ticker.to_string(), Box::new(make_strategy(50, 100)));
    }

    let result = Engine::new(config, data, strategies_dict, weights_dict).run();

    std::fs::create_dir_all("results")?;
    write_equity(File::create("results/equity.csv")?, &result.equity_curve)?;
    write_trades(File::create("results/trades.csv")?, &result.trades)?;
    Ok(())
}
