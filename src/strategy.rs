//! `Strategy` trait + SMA crossover strategy implementation.

use crate::data::Bar;
use crate::indicators::{Indicator, SMA};
use std::cmp::Ordering::{Equal, Greater, Less};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Buy,
    Sell,
    Hold,
}

pub trait Strategy {
    fn on_bar(&mut self, bar: &Bar, position_val: f64) -> Action;
}

pub struct SMACrossover {
    fast_sma: SMA,
    slow_sma: SMA,
    prev_fast_sma: Option<f64>,
    prev_slow_sma: Option<f64>,
}

impl SMACrossover {
    pub fn new(fast: usize, slow: usize) -> Self {
        assert!(fast < slow);
        Self {
            fast_sma: SMA::new(fast),
            slow_sma: SMA::new(slow),
            prev_fast_sma: None,
            prev_slow_sma: None,
        }
    }
}

impl Strategy for SMACrossover {
    fn on_bar(&mut self, bar: &Bar, _position_val: f64) -> Action {
        let cur_fast_sma = self.fast_sma.update(bar);
        let cur_slow_sma = self.slow_sma.update(bar);

        let (Some(cur_fast_sma_val), Some(cur_slow_sma_val)) = (cur_fast_sma, cur_slow_sma) else {
            return Action::Hold;
        };

        let (Some(prev_fast_sma_val), Some(prev_slow_sma_val)) =
            (self.prev_fast_sma, self.prev_slow_sma)
        else {
            self.prev_fast_sma = cur_fast_sma;
            self.prev_slow_sma = cur_slow_sma;
            return Action::Hold;
        };

        let prev_ordering = prev_fast_sma_val.partial_cmp(&prev_slow_sma_val);
        let cur_ordering = cur_fast_sma_val.partial_cmp(&cur_slow_sma_val);

        self.prev_fast_sma = cur_fast_sma;
        self.prev_slow_sma = cur_slow_sma;

        match (prev_ordering, cur_ordering) {
            (Some(Less | Equal), Some(Greater)) => Action::Buy,
            (Some(Greater | Equal), Some(Less)) => Action::Sell,
            _ => Action::Hold,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Action::*;
    use super::*;
    use crate::data::load_csv;

    /// Every cross on sma_crossover.csv with SMA(2, 3): up on bars 6 and 12,
    /// down on bar 9 (bar 11 is the fast == slow case, which is not a cross).
    const EXPECTED: [Action; 13] = [
        Hold, Hold, Hold, Hold, Hold, Buy, Hold, Hold, Sell, Hold, Hold, Buy, Hold,
    ];

    /// Runs a fresh SMACrossover(2, 3) over the fixture, passing `positions[i]`
    /// on bar i, and returns the actions.
    fn run(positions: &[f64]) -> Vec<Action> {
        let data = load_csv("tests/fixtures/sma_crossover.csv").unwrap();
        assert_eq!(data.len(), positions.len());
        let mut strategy = SMACrossover::new(2, 3);
        data.iter()
            .zip(positions)
            .map(|(bar, &position)| strategy.on_bar(bar, position))
            .collect()
    }

    #[test]
    fn signals_every_cross() {
        assert_eq!(run(&[0.0; 13]), EXPECTED);
    }

    #[test]
    fn position_does_not_affect_signals() {
        // Position is the dollar value held. The crossover reports every cross
        // regardless; the broker decides whether there is anything to trade.
        let flat = [0.0; 13];
        let always_held = [1_000.0; 13];
        let realistic = [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1_050.0, 1_200.0, 1_100.0, 0.0, 0.0, 0.0, 1_250.0,
        ];
        for positions in [flat, always_held, realistic] {
            assert_eq!(run(&positions), EXPECTED, "positions: {positions:?}");
        }
    }
}
