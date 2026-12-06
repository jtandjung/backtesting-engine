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
    fn on_bar(&mut self, bar: &Bar, position: f64) -> Action;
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
    fn on_bar(&mut self, bar: &Bar, position: f64) -> Action {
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
            (Some(Less | Equal), Some(Greater)) if position == 0.0 => Action::Buy,
            (Some(Greater | Equal), Some(Less)) if position > 0.0 => Action::Sell,
            _ => Action::Hold,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Action::*;
    use super::*;
    use crate::data::load_csv;

    #[test]
    fn sma_crossover() {
        let data = load_csv("tests/fixtures/sma_crossover.csv").unwrap();
        let mut sma_crossover = SMACrossover::new(2, 3);
        let positions = [
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let expected = [
            Hold, Hold, Hold, Hold, Hold, Buy, Hold, Hold, Sell, Hold, Hold, Buy, Hold,
        ];
        assert_eq!(data.len(), expected.len());
        assert_eq!(data.len(), positions.len());
        for (i, ((bar, wanted), pos)) in data.iter().zip(expected).zip(positions).enumerate() {
            let val = sma_crossover.on_bar(bar, pos);
            assert_eq!(val, wanted, "error on bar {}", i + 1);
        }
    }

    #[test]
    fn sma_crossover_with_position() {
        let data = load_csv("tests/fixtures/sma_crossover.csv").unwrap();
        let mut sma_crossover = SMACrossover::new(2, 3);
        let positions = [
            1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let expected = [
            Hold, Hold, Hold, Hold, Hold, Hold, Hold, Hold, Sell, Hold, Hold, Buy, Hold,
        ];
        assert_eq!(data.len(), expected.len());
        assert_eq!(data.len(), positions.len());
        for (i, ((bar, wanted), pos)) in data.iter().zip(expected).zip(positions).enumerate() {
            let val = sma_crossover.on_bar(bar, pos);
            assert_eq!(val, wanted, "error on bar {}", i + 1);
        }
    }
}
