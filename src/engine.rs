//! The date loop. `on_start` once with every ticker, then for each date:
//! 1. broker fills pending orders at this bar's open
//! 2. broker updates last prices to this bar's close
//! 3. record equity
//! 4. the strategy decides once, seeing every ticker (on_bars); its actions
//!    queue as orders for each ticker's next bar

use crate::{
    broker::{Broker, BrokerConfig, Side, Trade},
    data::AlignedData,
    strategies::{Action, Context, Strategy},
};
use chrono::{DateTime, Utc};
use std::sync::Arc;

pub struct BacktestResult {
    pub equity_curve: Vec<(DateTime<Utc>, f64)>,
    pub trades: Vec<Trade>,
}

pub struct Engine {
    aligned_data: Arc<AlignedData>,
    strategy: Box<dyn Strategy>,
    broker: Broker,
}

impl Engine {
    pub fn new(
        config: BrokerConfig,
        aligned_data: Arc<AlignedData>,
        strategy: Box<dyn Strategy>,
    ) -> Self {
        assert!(!aligned_data.dated_data.is_empty(), "no bar data");

        Self {
            aligned_data,
            strategy,
            broker: Broker::new(config),
        }
    }

    pub fn run(mut self) -> BacktestResult {
        let mut equity_curve = Vec::new();
        let mut actions = Vec::new();

        self.strategy.on_start(&self.aligned_data.tickers);

        for (ts, bars) in self.aligned_data.dated_data.iter() {
            self.broker.fill_pending(bars);
            self.broker.update_prices(bars);
            equity_curve.push((*ts, self.broker.check_balance()));

            let ctx = Context {
                ts: *ts,
                bars,
                broker: &self.broker,
            };

            self.strategy.on_bars(&ctx, &mut actions);

            for action in actions.drain(..) {
                match action {
                    Action::Buy { ticker, weight } => {
                        self.broker.submit_order(ticker, None, weight, Side::Buy, 1)
                    }
                    Action::Sell { ticker, frac } => {
                        self.broker.submit_order(ticker, None, frac, Side::Sell, 1)
                    }
                }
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
    use crate::broker::Side;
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

    /// What the strategy was shown on one call to on_bars.
    #[derive(Debug, Clone, PartialEq)]
    struct Seen {
        day: i64,
        tickers: Vec<String>,
        cash: f64,
        value_of_a: f64,
    }

    #[derive(Default)]
    struct Log {
        started_with: Vec<Vec<String>>,
        seen: Vec<Seen>,
    }

    /// Test double: on each date pushes that date's pre-set actions (nothing
    /// once they run out) and records what it was shown.
    struct Scripted {
        days: VecDeque<Vec<Action>>,
        log: Rc<RefCell<Log>>,
    }

    impl Strategy for Scripted {
        fn on_start(&mut self, tickers: &[String]) {
            self.log.borrow_mut().started_with.push(tickers.to_vec());
        }

        fn on_bars(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
            self.log.borrow_mut().seen.push(Seen {
                day: (ctx.ts.timestamp() - START) / DAY,
                tickers: ctx.bars.keys().cloned().collect(),
                cash: ctx.broker.check_cash(),
                value_of_a: ctx.broker.check_position("A").1,
            });
            actions.extend(self.days.pop_front().unwrap_or_default());
        }
    }

    /// Returns the boxed strategy plus a handle to read its log after the
    /// engine (which owns the strategy) has run.
    fn scripted(days: Vec<Vec<Action>>) -> (Box<dyn Strategy>, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log::default()));
        let strategy = Scripted {
            days: days.into(),
            log: Rc::clone(&log),
        };
        (Box::new(strategy), log)
    }

    fn buy(ticker: &str, weight: f64) -> Action {
        Action::Buy {
            ticker: ticker.to_string(),
            weight,
        }
    }

    fn sell(ticker: &str) -> Action {
        Action::Sell {
            ticker: ticker.to_string(),
            frac: 1.0,
        }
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

    fn run(cash: f64, data: Arc<AlignedData>, strategy: Box<dyn Strategy>) -> BacktestResult {
        Engine::new(config(cash), data, strategy).run()
    }

    fn assert_curve(result: &BacktestResult, expected: &[f64]) {
        let equity: Vec<f64> = result.equity_curve.iter().map(|&(_, e)| e).collect();
        assert_eq!(equity.len(), expected.len(), "equity curve length");
        for (i, (got, want)) in equity.iter().zip(expected).enumerate() {
            assert!((got - want).abs() < 1e-9, "bar {i}: got {got}, want {want}");
        }
    }

    fn trades(result: &BacktestResult) -> Vec<(&str, Side, u32)> {
        result
            .trades
            .iter()
            .map(|t| (t.ticker.as_str(), t.side, t.shares))
            .collect()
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

    // ---- the date loop ----

    #[test]
    fn decision_fills_at_next_open() {
        // Buy on day 0 fills at day 1's open (10): 100 shares.
        // Sell on day 2 fills at day 3's open (13), not day 2's close (12).
        let (strategy, _) = scripted(vec![vec![buy("A", 1.0)], vec![], vec![sell("A")]]);
        let result = run(1000.0, data(vec![("A", four_days())]), strategy);
        assert_curve(&result, &[1000.0, 1100.0, 1200.0, 1300.0]);
    }

    #[test]
    fn strategy_sees_broker_after_todays_fills() {
        // Day 1: 100 shares filled at the open, valued at the close (11).
        let (strategy, log) = scripted(vec![vec![buy("A", 1.0)], vec![], vec![sell("A")]]);
        run(1000.0, data(vec![("A", four_days())]), strategy);
        let seen: Vec<(f64, f64)> = log
            .borrow()
            .seen
            .iter()
            .map(|s| (s.cash, s.value_of_a))
            .collect();
        assert_eq!(
            seen,
            vec![(1000.0, 0.0), (0.0, 1100.0), (0.0, 1200.0), (1300.0, 0.0)]
        );
    }

    #[test]
    fn no_actions_never_trades() {
        let (strategy, _) = scripted(vec![]);
        let result = run(1000.0, data(vec![("A", four_days())]), strategy);
        assert_curve(&result, &[1000.0; 4]);
        assert!(result.trades.is_empty());
    }

    #[test]
    fn buy_on_last_bar_never_fills() {
        let (strategy, _) = scripted(vec![vec![], vec![], vec![], vec![buy("A", 1.0)]]);
        let result = run(1000.0, data(vec![("A", four_days())]), strategy);
        assert_curve(&result, &[1000.0; 4]);
    }

    // ---- several tickers ----

    #[test]
    fn on_start_gets_every_ticker_once() {
        // B only appears on day 2 but is still in the list given to on_start.
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0), bar(2, 10.0, 10.0)];
        let b = vec![bar(2, 20.0, 20.0)];
        let (strategy, log) = scripted(vec![]);
        run(1000.0, data(vec![("B", b), ("A", a)]), strategy);
        assert_eq!(
            log.borrow().started_with,
            vec![vec!["A".to_string(), "B".to_string()]]
        );
    }

    #[test]
    fn on_bars_called_once_per_date_with_only_that_dates_tickers() {
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0), bar(2, 10.0, 10.0)];
        let b = vec![bar(0, 20.0, 20.0), bar(2, 20.0, 20.0)];
        let (strategy, log) = scripted(vec![]);
        let result = run(1000.0, data(vec![("A", a), ("B", b)]), strategy);

        let seen: Vec<(i64, Vec<String>)> = log
            .borrow()
            .seen
            .iter()
            .map(|s| (s.day, s.tickers.clone()))
            .collect();
        let ab = vec!["A".to_string(), "B".to_string()];
        assert_eq!(
            seen,
            vec![(0, ab.clone()), (1, vec!["A".to_string()]), (2, ab)]
        );
        assert_eq!(result.equity_curve.len(), 3, "one equity point per date");
    }

    #[test]
    fn each_buy_uses_its_own_weight() {
        // A at 0.4, B at 0.6, both bought at 10 on day 1: 40 A + 60 B, cash 0.
        // Day 1 closes A at 10 and B at 20: 400 + 1200 = 1600.
        // (Swapped weights would give 600 + 800 = 1400.)
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0)];
        let b = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 20.0)];
        let (strategy, _) = scripted(vec![vec![buy("A", 0.4), buy("B", 0.6)]]);
        let result = run(1000.0, data(vec![("A", a), ("B", b)]), strategy);
        assert_curve(&result, &[1000.0, 1600.0]);
    }

    #[test]
    fn buys_beyond_the_cash_are_capped() {
        // Weights may sum past 1: A takes 600 of the 1000, B gets the 400 left.
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0)];
        let b = vec![bar(0, 20.0, 20.0), bar(1, 20.0, 20.0)];
        let (strategy, _) = scripted(vec![vec![buy("A", 0.6), buy("B", 0.6)]]);
        let result = run(1000.0, data(vec![("A", a), ("B", b)]), strategy);
        assert_eq!(
            trades(&result),
            vec![("A", Side::Buy, 60), ("B", Side::Buy, 20)]
        );
    }

    #[test]
    fn sells_fill_before_buys_whatever_the_push_order() {
        // Day 1 pushes Buy B before Sell A. Sell A fills first on day 2, so
        // its proceeds pay for B.
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0), bar(2, 10.0, 10.0)];
        let b = vec![bar(0, 20.0, 20.0), bar(1, 20.0, 20.0), bar(2, 20.0, 20.0)];
        let (strategy, _) = scripted(vec![vec![buy("A", 1.0)], vec![buy("B", 1.0), sell("A")]]);
        let result = run(1000.0, data(vec![("A", a), ("B", b)]), strategy);
        assert_eq!(
            trades(&result),
            vec![
                ("A", Side::Buy, 100),
                ("A", Side::Sell, 100),
                ("B", Side::Buy, 50)
            ]
        );
    }

    #[test]
    fn buys_fill_in_push_order() {
        // Not enough cash for both: whichever was pushed first gets it.
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0)];
        let b = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0)];
        let (strategy, _) = scripted(vec![vec![buy("B", 1.0), buy("A", 1.0)]]);
        let result = run(1000.0, data(vec![("A", a), ("B", b)]), strategy);
        assert_eq!(trades(&result), vec![("B", Side::Buy, 100)]);
    }

    #[test]
    fn order_waits_for_tickers_next_bar() {
        // B has no bar on day 1, so B's Buy from day 0 fills at its day 2 open (20).
        let a = vec![bar(0, 10.0, 10.0), bar(1, 10.0, 10.0), bar(2, 10.0, 10.0)];
        let b = vec![bar(0, 10.0, 10.0), bar(2, 20.0, 25.0)];
        let (strategy, _) = scripted(vec![vec![buy("B", 0.5)]]);
        let result = run(1000.0, data(vec![("A", a), ("B", b)]), strategy);

        // Day 2: 25 shares bought at 20 (500), valued at the 25 close: 500 + 625.
        assert_curve(&result, &[1000.0, 1000.0, 1125.0]);
    }

    // ---- invalid setup ----

    #[test]
    #[should_panic(expected = "no bar data")]
    fn empty_data_panics() {
        let (strategy, _) = scripted(vec![]);
        Engine::new(config(1000.0), data(vec![]), strategy);
    }
}
