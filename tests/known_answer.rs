//! End-to-end: run the engine on small fixtures and assert the trade log and
//! equity curve match a hand calculation bar by bar.
//! - sma_crossover.csv: one ticker (equal weight = 1.0), no costs
//! - two_tickers/{A,B}.csv: shared cash, a missing bar, closed-trade sizing,
//!   with and without costs

use std::collections::BTreeMap;

use backtest_engine::{
    broker::{BrokerConfig, Side},
    data::load_tickers,
    engine::{BacktestResult, Engine},
    strategies::sma_crossover::{Params, SMACrossover},
};

fn sma(weights: Option<BTreeMap<String, f64>>) -> Box<SMACrossover> {
    Box::new(
        SMACrossover::new(Params {
            fast: 2,
            slow: 3,
            weights,
        })
        .unwrap(),
    )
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

fn assert_trades(result: &BacktestResult, expected: &[(usize, &str, Side, u32, f64)]) {
    assert_eq!(
        result.trades.len(),
        expected.len(),
        "wrong number of trades"
    );
    for (trade, &(bar, ticker, side, shares, price)) in result.trades.iter().zip(expected) {
        let ts = result.equity_curve[bar - 1].0;
        assert_eq!(
            (trade.ts, trade.ticker.as_str(), trade.side, trade.shares),
            (ts, ticker, side, shares),
            "trade expected on bar {bar}"
        );
        assert!(
            (trade.price_per_share - price).abs() < 1e-9,
            "bar {bar}: price {}, expected {price}",
            trade.price_per_share
        );
    }
}

#[test]
fn single_ticker_match() {
    let data = load_tickers("tests/fixtures", &["sma_crossover"]).unwrap();

    let config = BrokerConfig {
        starting_cash: 1000.0,
        commission_rate: 0.0,
        slippage_rate: 0.0,
    };

    let result = Engine::new(config, data, sma(None)).run();

    let expected = [
        1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1142.5, 1047.5, 857.5, 810.0, 810.0, 810.0,
        842.0,
    ];
    assert_curve(&result, &expected, 1e-9);
    assert_trades(
        &result,
        &[
            (7, "sma_crossover", Side::Buy, 95, 10.5),
            (10, "sma_crossover", Side::Sell, 95, 8.5),
            (13, "sma_crossover", Side::Buy, 64, 12.5),
        ],
    );
}

fn run_two_tickers(
    commission_rate: f64,
    slippage_rate: f64,
    weights: Option<BTreeMap<String, f64>>,
) -> BacktestResult {
    let tickers = ["A", "B"];
    let data = load_tickers("tests/fixtures/two_tickers", &tickers).unwrap();

    let config = BrokerConfig {
        starting_cash: 10000.0,
        commission_rate,
        slippage_rate,
    };

    Engine::new(config, data, sma(weights)).run()
}

#[test]
fn two_tickers_no_costs_match() {
    let result = run_two_tickers(0.0, 0.0, None);

    let expected = [
        10000.0, 10000.0, 10000.0, 10000.0, 10000.0, 10000.0, 11000.0, 10500.0, 9500.0, 11000.0,
        11250.0, 11500.0, 11970.0,
    ];
    assert_curve(&result, &expected, 1e-9);
    assert_trades(
        &result,
        &[
            (7, "A", Side::Buy, 500, 10.0),
            (10, "A", Side::Sell, 500, 12.0),
            (11, "B", Side::Buy, 250, 22.0),
            (13, "A", Side::Buy, 440, 12.5),
        ],
    );
}

#[test]
fn two_tickers_with_costs_match() {
    let result = run_two_tickers(0.001, 0.0005, None);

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
    assert_trades(
        &result,
        &[
            (7, "A", Side::Buy, 499, 10.0 * 1.0005),
            (10, "A", Side::Sell, 499, 12.0 * 0.9995),
            (11, "B", Side::Buy, 249, 22.0 * 1.0005),
            (13, "A", Side::Buy, 438, 12.5 * 1.0005),
        ],
    );
}

#[test]
fn two_tickers_given_equal_weights_match_default() {
    let given = BTreeMap::from([("A".to_string(), 0.5), ("B".to_string(), 0.5)]);
    let default = run_two_tickers(0.0, 0.0, None);
    let explicit = run_two_tickers(0.0, 0.0, Some(given));
    assert_eq!(default.equity_curve, explicit.equity_curve);
    assert_eq!(default.trades.len(), explicit.trades.len());
}
