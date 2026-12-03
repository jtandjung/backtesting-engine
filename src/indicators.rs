//! `Indicator` trait + SMA.

use crate::data::Bar;
use std::cmp::Ordering;
use std::collections::VecDeque;

pub trait Indicator {
    fn update(&mut self, bar: &Bar) -> Option<f64>;
}

pub struct SMA {
    period: usize,
    window: VecDeque<f64>,
    sum: f64,
}

impl SMA {
    pub fn new(period: usize) -> Self {
        assert!(period > 0);
        Self {
            period,
            window: VecDeque::with_capacity(period),
            sum: 0.0,
        }
    }
}

impl Indicator for SMA {
    fn update(&mut self, bar: &Bar) -> Option<f64> {
        self.window.push_back(bar.close);
        self.sum += bar.close;

        match self.window.len().cmp(&self.period) {
            Ordering::Less => None,
            Ordering::Equal => Some(self.sum / self.period as f64),
            Ordering::Greater => {
                if let Some(front) = self.window.pop_front() {
                    self.sum -= front;
                }
                Some(self.sum / self.period as f64)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::load_csv;
    use approx::assert_abs_diff_eq;

    #[test]
    fn sma_3() {
        let data = load_csv("tests/fixtures/sma_period3.csv").unwrap();
        let mut sma = SMA::new(3);
        let expected = [None, None, Some(20.0), Some(30.0), Some(40.0)];
        assert_eq!(data.len(), expected.len());
        for (bar, wanted) in data.iter().zip(expected.iter()) {
            let val = sma.update(bar);
            assert_abs_diff_eq!(val, wanted, epsilon = 1e-9);
        }
    }
}
