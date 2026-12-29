//! The `Indicator` trait and the list of indicator files, shared by all strategies.

pub mod sma;

use crate::data::Bar;

pub trait Indicator {
    fn update(&mut self, bar: &Bar) -> Option<f64>;
}
