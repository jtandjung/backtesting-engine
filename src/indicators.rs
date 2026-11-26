//! `Indicator` trait + SMA.
//!
//! TODO:
//! - trait with `update(&mut self, bar: &Bar) -> Option<f64>` (None during warm-up).
//! - `Sma` with a running sum, O(1) per bar.
