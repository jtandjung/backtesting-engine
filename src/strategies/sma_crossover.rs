//! SMA crossover: buy when the fast SMA crosses above the slow SMA, sell when
//! it crosses below.

use serde::Deserialize;

use super::indicators::{Indicator, sma::SMA};
use super::{Action, Context, Strategy};
use std::cmp::Ordering::{Equal, Greater, Less};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Params {
    pub fast: usize,
    pub slow: usize,
    pub weights: Option<BTreeMap<String, f64>>,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            fast: 30,
            slow: 90,
            weights: None,
        }
    }
}

struct TickerState {
    fast_sma: SMA,
    slow_sma: SMA,
    prev_fast_sma: Option<f64>,
    prev_slow_sma: Option<f64>,
}

impl TickerState {
    fn new(fast: usize, slow: usize) -> Self {
        Self {
            fast_sma: SMA::new(fast),
            slow_sma: SMA::new(slow),
            prev_fast_sma: None,
            prev_slow_sma: None,
        }
    }
}

pub struct SMACrossover {
    params: Params,
    weights: BTreeMap<String, f64>,
    state: BTreeMap<String, TickerState>,
}

impl SMACrossover {
    pub fn new(p: Params) -> Result<Self, String> {
        if p.fast >= p.slow {
            return Err(format!(
                "fast ({}) should be less than slow ({})",
                p.fast, p.slow
            ));
        }
        if p.fast == 0 || p.slow == 0 {
            return Err("neither fast nor slow should be 0".to_string());
        }
        Ok(Self {
            params: p,
            weights: BTreeMap::new(),
            state: BTreeMap::new(),
        })
    }
}

impl Strategy for SMACrossover {
    fn on_start(&mut self, tickers: &[String]) {
        match &self.params.weights {
            None => {
                for t in tickers {
                    self.weights.insert(t.clone(), 1.0 / tickers.len() as f64);
                }
            }
            Some(map) => {
                for t in tickers {
                    match map.get(t) {
                        Some(&w) => {
                            self.weights.insert(t.clone(), w);
                        }
                        None => panic!("no weight given for {t}"),
                    }
                }
            }
        }
    }

    fn on_bars(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let (fast, slow) = (self.params.fast, self.params.slow);

        for (ticker, bar) in ctx.bars {
            let state = self
                .state
                .entry(ticker.clone())
                .or_insert_with(|| TickerState::new(fast, slow));

            let cur_fast = state.fast_sma.update(bar);
            let cur_slow = state.slow_sma.update(bar);

            let (Some(cur_fast_sma), Some(cur_slow_sma)) = (cur_fast, cur_slow) else {
                continue;
            };

            let (Some(prev_fast), Some(prev_slow)) = (state.prev_fast_sma, state.prev_slow_sma)
            else {
                state.prev_fast_sma = cur_fast;
                state.prev_slow_sma = cur_slow;
                continue;
            };

            let prev_ordering = prev_fast.partial_cmp(&prev_slow);
            let cur_ordering = cur_fast_sma.partial_cmp(&cur_slow_sma);

            state.prev_fast_sma = cur_fast;
            state.prev_slow_sma = cur_slow;

            match (prev_ordering, cur_ordering) {
                (Some(Less | Equal), Some(Greater)) => actions.push(Action::Buy {
                    ticker: ticker.clone(),
                    weight: self.weights[ticker],
                }),
                (Some(Greater | Equal), Some(Less)) => actions.push(Action::Sell {
                    ticker: ticker.clone(),
                    frac: 1.0,
                }),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::{Broker, BrokerConfig};
    use crate::data::{AlignedData, Bar, align, load_csv};

    fn params(fast: usize, slow: usize) -> Params {
        Params {
            fast,
            slow,
            weights: None,
        }
    }

    fn fixture() -> Vec<Bar> {
        load_csv("tests/fixtures/sma_crossover.csv").unwrap()
    }

    fn aligned(tickers: Vec<(&str, Vec<Bar>)>) -> AlignedData {
        align(
            tickers
                .into_iter()
                .map(|(ticker, bars)| (ticker.to_string(), bars))
                .collect(),
        )
    }

    fn tickers(names: &[&str]) -> Vec<String> {
        names.iter().map(|t| t.to_string()).collect()
    }

    /// Calls on_start, then on_bars once per date, and returns each date's actions.
    fn run(strategy: &mut SMACrossover, names: &[&str], data: &AlignedData) -> Vec<Vec<Action>> {
        let broker = Broker::new(BrokerConfig {
            starting_cash: 1000.0,
            commission_rate: 0.0,
            slippage_rate: 0.0,
        });
        strategy.on_start(&tickers(names));
        data.dated_data
            .iter()
            .map(|(ts, bars)| {
                let ctx = Context {
                    ts: *ts,
                    bars,
                    broker: &broker,
                };
                let mut actions = Vec::new();
                strategy.on_bars(&ctx, &mut actions);
                actions
            })
            .collect()
    }

    fn buy(ticker: &str, weight: f64) -> Vec<Action> {
        vec![Action::Buy {
            ticker: ticker.to_string(),
            weight,
        }]
    }

    fn sell(ticker: &str) -> Vec<Action> {
        vec![Action::Sell {
            ticker: ticker.to_string(),
            frac: 1.0,
        }]
    }

    /// Every cross on sma_crossover.csv with SMA(2, 3): up on bars 6 and 12,
    /// down on bar 9 (bar 11 is the fast == slow case, which is not a cross).
    fn expected_single(ticker: &str, weight: f64) -> Vec<Vec<Action>> {
        let mut expected = vec![vec![]; 13];
        expected[5] = buy(ticker, weight);
        expected[8] = sell(ticker);
        expected[11] = buy(ticker, weight);
        expected
    }

    #[test]
    fn signals_every_cross() {
        let mut strategy = SMACrossover::new(params(2, 3)).unwrap();
        let data = aligned(vec![("A", fixture())]);
        assert_eq!(run(&mut strategy, &["A"], &data), expected_single("A", 1.0));
    }

    #[test]
    fn tickers_are_tracked_independently_in_ticker_order() {
        // Same prices for both: same signals on the same bars, A before B,
        // each at half weight.
        let mut strategy = SMACrossover::new(params(2, 3)).unwrap();
        let data = aligned(vec![("B", fixture()), ("A", fixture())]);
        let got = run(&mut strategy, &["A", "B"], &data);

        let (a, b) = (expected_single("A", 0.5), expected_single("B", 0.5));
        let expected: Vec<Vec<Action>> =
            a.into_iter().zip(b).map(|(a, b)| [a, b].concat()).collect();
        assert_eq!(got, expected);
    }

    /// Keeps only the actions for `ticker`.
    fn only(ticker: &str, days: Vec<Vec<Action>>) -> Vec<Vec<Action>> {
        days.into_iter()
            .map(|day| {
                day.into_iter()
                    .filter(|a| match a {
                        Action::Buy { ticker: t, .. } | Action::Sell { ticker: t, .. } => {
                            t == ticker
                        }
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn late_ticker_warms_up_from_its_own_first_bar() {
        // B has the fixture's prices but starts on the fixture's 4th date, so
        // its signals (own bars 6 and 9) land 3 dates later: dates 9 and 12.
        let mut strategy = SMACrossover::new(params(2, 3)).unwrap();
        let dates = fixture();
        let b: Vec<Bar> = fixture()
            .into_iter()
            .zip(dates.iter().skip(3))
            .map(|(prices, date)| Bar {
                ts: date.ts,
                ..prices
            })
            .collect();
        let data = aligned(vec![("A", fixture()), ("B", b)]);
        let got = run(&mut strategy, &["A", "B"], &data);

        let mut expected = vec![vec![]; 13];
        expected[8] = buy("B", 0.5);
        expected[11] = sell("B");
        assert_eq!(only("B", got.clone()), expected);
        assert_eq!(only("A", got), expected_single("A", 0.5));
    }

    #[test]
    fn given_weights_are_used() {
        let mut p = params(2, 3);
        p.weights = Some(BTreeMap::from([("A".to_string(), 0.3)]));
        let mut strategy = SMACrossover::new(p).unwrap();
        let data = aligned(vec![("A", fixture())]);
        assert_eq!(run(&mut strategy, &["A"], &data), expected_single("A", 0.3));
    }

    #[test]
    #[should_panic(expected = "no weight given for B")]
    fn missing_weight_panics_with_ticker() {
        let mut p = params(2, 3);
        p.weights = Some(BTreeMap::from([("A".to_string(), 0.5)]));
        let mut strategy = SMACrossover::new(p).unwrap();
        strategy.on_start(&tickers(&["A", "B"]));
    }

    #[test]
    fn rejects_fast_not_below_slow() {
        assert!(SMACrossover::new(params(3, 3)).is_err());
        assert!(SMACrossover::new(params(5, 3)).is_err());
    }

    #[test]
    fn rejects_zero_period() {
        assert!(SMACrossover::new(params(0, 3)).is_err());
    }

    #[test]
    fn default_params() {
        let p = Params::default();
        assert_eq!((p.fast, p.slow), (30, 90));
        assert!(p.weights.is_none());
    }
}
