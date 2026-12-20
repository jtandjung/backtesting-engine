//! End-to-end: run the engine on small fixtures and assert the equity curve
//! matches a hand calculation bar by bar.
//! - sma_crossover.csv: one ticker, weight 1.0, no costs
//! - two_tickers/{A,B}.csv: shared cash, a missing bar, closed-trade sizing,
//!   with and without costs

use std::collections::BTreeMap;

use backtest_engine::{
    broker::BrokerConfig,
    data::{AlignedData, align, load_csv},
    engine::{BacktestResult, Engine},
    strategy::{SMACrossover, Strategy},
};
use std::sync::Arc;

fn load(dir: &str, tickers: &[&str]) -> Arc<AlignedData> {
    let mut data = BTreeMap::new();
    for ticker in tickers {
        let path = format!("{dir}/{ticker}.csv");
        let bars = load_csv(&path).unwrap();
        data.insert(ticker.to_string(), bars);
    }

    Arc::new(align(data))
}

fn assert_curve(result: &BacktestResult, expected: &[f64], tolerance: f64) {
    assert_eq!(
        result.equity_curve.len(),
        expected.len(),
        "wrong number of equity points"
    );
    for (i, ((ts, actual), want)) in result.equity_curve.iter().zip(expected).enumerate() {
        assert!(
            (actual - want).abs() < tolerance,
            "bar {} ({ts}): got {actual}, expected {want}",
            i + 1
        );
    }
}

#[test]
fn single_ticker_match() {
    let data = load("tests/fixtures", &["sma_crossover"]);

    let config = BrokerConfig {
        starting_cash: 1000.0,
        commission_rate: 0.0,
        slippage_rate: 0.0,
    };

    let mut weights = BTreeMap::new();
    weights.insert("sma_crossover".to_string(), 1.0);

    let mut strategies: BTreeMap<String, Box<dyn Strategy>> = BTreeMap::new();
    strategies.insert(
        "sma_crossover".to_string(),
        Box::new(SMACrossover::new(2, 3)),
    );

    let result = Engine::new(config, data, strategies, weights).run();

    let expected = [
        1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1142.5, 1047.5, 857.5, 810.0, 810.0, 810.0,
        842.0,
    ];
    assert_curve(&result, &expected, 1e-9);
}

fn run_two_tickers(commission_rate: f64, slippage_rate: f64) -> BacktestResult {
    let tickers = ["A", "B"];
    let data = load("tests/fixtures/two_tickers", &tickers);

    let config = BrokerConfig {
        starting_cash: 10000.0,
        commission_rate,
        slippage_rate,
    };

    let mut weights = BTreeMap::new();
    let mut strategies: BTreeMap<String, Box<dyn Strategy>> = BTreeMap::new();
    for ticker in tickers {
        weights.insert(ticker.to_string(), 0.5);
        strategies.insert(ticker.to_string(), Box::new(SMACrossover::new(2, 3)));
    }

    Engine::new(config, data, strategies, weights).run()
}

#[test]
fn two_tickers_no_costs_match() {
    let result = run_two_tickers(0.0, 0.0);

    let expected = [
        10000.0, 10000.0, 10000.0, 10000.0, 10000.0, 10000.0, 11000.0, 10500.0, 9500.0, 11000.0,
        11250.0, 11500.0, 11970.0,
    ];
    assert_curve(&result, &expected, 1e-9);
}

#[test]
fn two_tickers_with_costs_match() {
    let result = run_two_tickers(0.001, 0.0005);

    let expected = [
        10000.0,
        10000.0,
        10000.0,
        10000.0,
        10000.0,
        10000.0,
        10990.512505,
        10491.512505,
        9493.512505,
        10981.533499,
        11222.313760,
        11471.313760,
        11931.098523,
    ];
    assert_curve(&result, &expected, 1e-6);
}
