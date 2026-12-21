//! The bar loop. For each timestamp:
//! 1. broker fills pending orders at this bar's open
//! 2. broker updates last prices to this bar's close
//! 3. record equity
//! 4. each ticker's strategy decides (on_bar); orders queue for the next bar

use crate::{
    broker::{Broker, BrokerConfig, Side, Trade},
    data::AlignedData,
    strategy::{Action, Strategy},
};
use chrono::{DateTime, Utc};
use std::{collections::BTreeMap, sync::Arc};

pub struct BacktestResult {
    pub equity_curve: Vec<(DateTime<Utc>, f64)>,
    pub trades: Vec<Trade>,
}

pub struct Engine {
    aligned_data: Arc<AlignedData>,
    strategies: BTreeMap<String, Box<dyn Strategy>>,
    weights: BTreeMap<String, f64>,
    broker: Broker,
}

impl Engine {
    pub fn new(
        config: BrokerConfig,
        aligned_data: Arc<AlignedData>,
        strategies: BTreeMap<String, Box<dyn Strategy>>,
        weights: BTreeMap<String, f64>,
    ) -> Self {
        assert!(!aligned_data.is_empty(), "no bar data");
        assert!(
            weights.keys().eq(strategies.keys()),
            "tickers in weights and strategies differ"
        );
        assert!(
            weights.values().all(|&w| w > 0.0 && w <= 1.0),
            "not all weights are in bounds"
        );
        let total: f64 = weights.values().sum();
        assert!(total <= 1.0 + 1e-9, "weights sum to {total}, more than 1.0");

        Self {
            aligned_data,
            strategies,
            weights,
            broker: Broker::new(config),
        }
    }

    pub fn run(mut self) -> BacktestResult {
        let mut equity_curve = Vec::new();

        for (ts, bars) in self.aligned_data.iter() {
            self.broker.fill_pending(bars);
            self.broker.update_prices(bars);
            equity_curve.push((*ts, self.broker.check_balance()));

            for (ticker, bar) in bars {
                let position_val = self.broker.check_position(ticker).1;
                let strategy = self
                    .strategies
                    .get_mut(ticker)
                    .unwrap_or_else(|| panic!("strategy does not exist for {ticker}"));
                let (amount, side) = match strategy.on_bar(bar, position_val) {
                    Action::Buy => (self.weights[ticker], Side::Buy),
                    Action::Sell => (1.0, Side::Sell),
                    Action::Hold => continue,
                };
                self.broker
                    .submit_order(ticker.clone(), None, amount, side, 1);
            }
        }
        BacktestResult {
            equity_curve,
            trades: self.broker.into_trades(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{Bar, align};
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};

    const START: i64 = 1_704_205_800; // 2024-01-02 14:30 UTC
    const DAY: i64 = 86_400;

    /// A bar `day` days after START. Only open and close matter to the engine.
    fn bar(day: i64, open: f64, close: f64) -> Bar {
        Bar {
            ts: DateTime::from_timestamp(START + day * DAY, 0).unwrap(),
            open,
            high: open.max(close),
            low: open.min(close),
            close,
            volume: 1000.0,
        }
    }

    /// Test double: returns pre-set actions in order (Hold once they run out)
    /// and records the position it was given on every call.
    struct Scripted {
        actions: VecDeque<Action>,
        seen: Rc<RefCell<Vec<f64>>>,
    }

    impl Strategy for Scripted {
        fn on_bar(&mut self, _bar: &Bar, position: f64) -> Action {
            self.seen.borrow_mut().push(position);
            self.actions.pop_front().unwrap_or(Action::Hold)
        }
    }

    /// Returns the boxed strategy plus a handle to read what it saw after the
    /// engine (which owns the strategy) has run.
    fn scripted(actions: &[Action]) -> (Box<dyn Strategy>, Rc<RefCell<Vec<f64>>>) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let strategy = Scripted {
            actions: actions.iter().copied().collect(),
            seen: Rc::clone(&seen),
        };
        (Box::new(strategy), seen)
    }

    fn config(cash: f64) -> BrokerConfig {
        BrokerConfig {
            starting_cash: cash,
            commission_rate: 0.0,
            slippage_rate: 0.0,
        }
    }

    fn data(tickers: Vec<(&str, Vec<Bar>)>) -> Arc<AlignedData> {
        Arc::new(align(
            tickers
                .into_iter()
                .map(|(ticker, bars)| (ticker.to_string(), bars))
                .collect(),
        ))
    }

    /// Builds an engine from (ticker, strategy, weight) triples.
    fn engine(
        cash: f64,
        data: Arc<AlignedData>,
        setup: Vec<(&str, Box<dyn Strategy>, f64)>,
    ) -> Engine {
        let mut strategies = BTreeMap::new();
        let mut weights = BTreeMap::new();
        for (ticker, strategy, weight) in setup {
            strategies.insert(ticker.to_string(), strategy);
            weights.insert(ticker.to_string(), weight);
        }
        Engine::new(config(cash), data, strategies, weights)
    }

    fn assert_curve(result: &BacktestResult, expected: &[f64]) {
        let equity: Vec<f64> = result.equity_curve.iter().map(|&(_, e)| e).collect();
        assert_eq!(equity.len(), expected.len(), "equity curve length");
        for (i, (got, want)) in equity.iter().zip(expected).enumerate() {
            assert!((got - want).abs() < 1e-9, "bar {i}: got {got}, want {want}");
        }
    }

    /// Four days of one ticker. The open differs from the previous close on
    /// days 2 and 3, so filling at the wrong price changes the equity.
    fn four_days() -> Vec<Bar> {
        vec![
            bar(0, 10.0, 10.0),
            bar(1, 10.0, 11.0),
            bar(2, 12.0, 12.0),
            bar(3, 13.0, 13.0),
        ]
    }

    // ---- the bar loop ----

    #[test]
    fn decision_fills_at_next_open() {
        // Buy on day 0 fills at day 1's open (10): 100 shares.
        // Sell on day 2 fills at day 3's open (13), not day 2's close (12).
        let (strategy, _) = scripted(&[Action::Buy, Action::Hold, Action::Sell]);
        let result = engine(
            1000.0,
            data(vec![("A", four_days())]),
            vec![("A", strategy, 1.0)],
        )
        .run();
        assert_curve(&result, &[1000.0, 1100.0, 1200.0, 1300.0]);
    }

    #[test]
    fn strategy_sees_market_value_of_position() {
        // Day 1: 100 shares filled at the open, valued at the close (11).
        let (strategy, seen) = scripted(&[Action::Buy, Action::Hold, Action::Sell]);
        engine(
            1000.0,
            data(vec![("A", four_days())]),
            vec![("A", strategy, 1.0)],
        )
        .run();
        assert_eq!(*seen.borrow(), vec![0.0, 1100.0, 1200.0, 0.0]);
    }

    #[test]
    fn hold_never_trades() {
        let (strategy, _) = scripted(&[]);
        let result = engine(
            1000.0,
            data(vec![("A", four_days())]),
            vec![("A", strategy, 1.0)],
        )
        .run();
        assert_curve(&result, &[1000.0; 4]);
    }

    #[test]
    fn buy_on_last_bar_never_fills() {
        let (strategy, _) = scripted(&[Action::Hold, Action::Hold, Action::Hold, Action::Buy]);
        let result = engine(
            1000.0,
            data(vec![("A", four_days())]),
            vec![("A", strategy, 1.0)],
        )
        .run();
        assert_curve(&result, &[1000.0; 4]);
    }

    // ---- several tickers ----

    #[test]
    fn one_equity_point_per_timestamp_across_tickers() {
        // A trades days 0, 1, 2; B only days 0 and 2. The curve covers all three days.
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0), bar(2, 10.0, 10.0)];
        let b = vec![bar(0, 20.0, 20.0), bar(2, 20.0, 20.0)];
        let (strat_a, _) = scripted(&[]);
        let (strat_b, _) = scripted(&[]);
        let result = engine(
            1000.0,
            data(vec![("A", a), ("B", b)]),
            vec![("A", strat_a, 0.5), ("B", strat_b, 0.5)],
        )
        .run();

        let days: Vec<i64> = result
            .equity_curve
            .iter()
            .map(|(ts, _)| (ts.timestamp() - START) / DAY)
            .collect();
        assert_eq!(days, vec![0, 1, 2]);
    }

    #[test]
    fn strategy_only_called_on_its_own_bars() {
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0), bar(2, 10.0, 10.0)];
        let b = vec![bar(0, 20.0, 20.0), bar(2, 20.0, 20.0)];
        let (strat_a, seen_a) = scripted(&[]);
        let (strat_b, seen_b) = scripted(&[]);
        engine(
            1000.0,
            data(vec![("A", a), ("B", b)]),
            vec![("A", strat_a, 0.5), ("B", strat_b, 0.5)],
        )
        .run();

        assert_eq!(seen_a.borrow().len(), 3);
        assert_eq!(seen_b.borrow().len(), 2); // never asked about day 1
    }

    #[test]
    fn buys_use_each_tickers_weight() {
        // A at 0.4, B at 0.6, both bought at 10 on day 1: 40 A + 60 B, cash 0.
        // Day 1 closes A at 10 and B at 20: 400 + 1200 = 1600.
        // (Swapped weights would give 600 + 800 = 1400.)
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0)];
        let b = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 20.0)];
        let (strat_a, _) = scripted(&[Action::Buy]);
        let (strat_b, _) = scripted(&[Action::Buy]);
        let result = engine(
            1000.0,
            data(vec![("A", a), ("B", b)]),
            vec![("A", strat_a, 0.4), ("B", strat_b, 0.6)],
        )
        .run();
        assert_curve(&result, &[1000.0, 1600.0]);
    }

    #[test]
    fn order_waits_for_tickers_next_bar() {
        // B has no bar on day 1, so B's Buy from day 0 fills at its day 2 open (20).
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0), bar(2, 10.0, 10.0)];
        let b = vec![bar(0, 10.0, 10.0), bar(2, 20.0, 25.0)];
        let (strat_a, _) = scripted(&[]);
        let (strat_b, seen_b) = scripted(&[Action::Buy]);
        let result = engine(
            1000.0,
            data(vec![("A", a), ("B", b)]),
            vec![("A", strat_a, 0.5), ("B", strat_b, 0.5)],
        )
        .run();

        // Day 2: 25 shares bought at 20 (500), valued at the 25 close: 500 + 625.
        assert_curve(&result, &[1000.0, 1000.0, 1125.0]);
        assert_eq!(*seen_b.borrow(), vec![0.0, 625.0]);
    }

    // ---- invalid setup ----

    #[test]
    #[should_panic(expected = "no bar data")]
    fn empty_data_panics() {
        let (strategy, _) = scripted(&[]);
        engine(1000.0, data(vec![]), vec![("A", strategy, 1.0)]);
    }

    #[test]
    #[should_panic(expected = "tickers in weights and strategies differ")]
    fn mismatched_tickers_panic() {
        let (strategy, _) = scripted(&[]);
        let strategies = BTreeMap::from([("A".to_string(), strategy)]);
        let weights = BTreeMap::from([("B".to_string(), 1.0)]);
        Engine::new(
            config(1000.0),
            data(vec![("A", four_days())]),
            strategies,
            weights,
        );
    }

    #[test]
    #[should_panic(expected = "not all weights are in bounds")]
    fn zero_weight_panics() {
        let (strategy, _) = scripted(&[]);
        engine(
            1000.0,
            data(vec![("A", four_days())]),
            vec![("A", strategy, 0.0)],
        );
    }

    #[test]
    #[should_panic(expected = "not all weights are in bounds")]
    fn weight_above_one_panics() {
        let (strategy, _) = scripted(&[]);
        engine(
            1000.0,
            data(vec![("A", four_days())]),
            vec![("A", strategy, 1.5)],
        );
    }

    #[test]
    #[should_panic(expected = "more than 1.0")]
    fn weights_summing_above_one_panic() {
        let (strat_a, _) = scripted(&[]);
        let (strat_b, _) = scripted(&[]);
        engine(
            1000.0,
            data(vec![("A", four_days()), ("B", four_days())]),
            vec![("A", strat_a, 0.6), ("B", strat_b, 0.6)],
        );
    }

    #[test]
    fn weights_summing_to_one_with_rounding_are_accepted() {
        // 0.1 + 0.2 + 0.7 = 1.0000000000000002 in floating point.
        let (a, _) = scripted(&[]);
        let (b, _) = scripted(&[]);
        let (c, _) = scripted(&[]);
        engine(
            1000.0,
            data(vec![
                ("A", four_days()),
                ("B", four_days()),
                ("C", four_days()),
            ]),
            vec![("A", a, 0.1), ("B", b, 0.2), ("C", c, 0.7)],
        );
    }

    #[test]
    #[should_panic(expected = "strategy does not exist for C")]
    fn bar_without_strategy_panics_with_ticker() {
        let (strategy, _) = scripted(&[]);
        engine(
            1000.0,
            data(vec![("A", four_days()), ("C", four_days())]),
            vec![("A", strategy, 1.0)],
        )
        .run();
    }
}
