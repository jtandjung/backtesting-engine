//! Simple moving average of closes, O(1) per bar via a running sum.

use super::Indicator;
use crate::data::Bar;
use std::cmp::Ordering;
use std::collections::VecDeque;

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
    use chrono::DateTime;

    fn bar(close: f64) -> Bar {
        Bar {
            ts: DateTime::from_timestamp(0, 0).unwrap(),
            open: 0.0,
            high: 0.0,
            low: 0.0,
            close,
            volume: 0.0,
        }
    }

    fn run(period: usize, closes: &[f64]) -> Vec<Option<f64>> {
        let mut sma = SMA::new(period);
        closes.iter().map(|&c| sma.update(&bar(c))).collect()
    }

    fn assert_values(got: &[Option<f64>], expected: &[Option<f64>]) {
        assert_eq!(got.len(), expected.len());
        for (i, (g, e)) in got.iter().zip(expected).enumerate() {
            match (g, e) {
                (None, None) => {}
                (Some(g), Some(e)) => {
                    assert!((g - e).abs() < 1e-9, "bar {i}: got {g}, expected {e}")
                }
                _ => panic!("bar {i}: got {g:?}, expected {e:?}"),
            }
        }
    }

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

    #[test]
    fn uneven_prices() {
        // On a straight line the average is just the middle value, which can
        // hide a wrong window; here it isn't.
        let got = run(3, &[1.0, 2.0, 10.0, 4.0, 4.0]);
        assert_values(
            &got,
            &[None, None, Some(13.0 / 3.0), Some(16.0 / 3.0), Some(6.0)],
        );
    }

    #[test]
    fn period_one_is_the_close() {
        let got = run(1, &[5.0, 7.0, 3.0]);
        assert_values(&got, &[Some(5.0), Some(7.0), Some(3.0)]);
    }

    #[test]
    fn longer_period_than_data_never_warms_up() {
        assert_values(&run(10, &[1.0, 2.0, 3.0]), &[None, None, None]);
    }

    #[test]
    fn running_sum_matches_recomputing_over_a_long_series() {
        // The running sum adds and subtracts every price, so rounding error
        // could build up. Compare against summing each window from scratch.
        let closes: Vec<f64> = (0..20_000)
            .map(|i| 100.0 + 50.0 * ((i as f64) * 0.37).sin() + (i % 7) as f64 * 0.013)
            .collect();
        let period = 50;
        let got = run(period, &closes);
        for (i, value) in got.iter().enumerate() {
            if i + 1 < period {
                assert!(value.is_none(), "bar {i} should still be warming up");
                continue;
            }
            let window = &closes[i + 1 - period..=i];
            let exact = window.iter().sum::<f64>() / period as f64;
            let v = value.expect("warmed up");
            assert!(
                (v - exact).abs() < 1e-9,
                "bar {i}: running {v}, recomputed {exact}"
            );
        }
    }

    #[test]
    #[should_panic]
    fn zero_period_panics() {
        SMA::new(0);
    }
}
