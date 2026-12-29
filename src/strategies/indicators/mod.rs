//! The indicator interface and the list of indicator files. Indicators are
//! shared parts any strategy can use.

pub mod sma;

use crate::data::Bar;

pub trait Indicator {
    fn update(&mut self, bar: &Bar) -> Option<f64>;
}
