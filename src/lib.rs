//! Library crate: all engine logic lives here so both `main.rs` and the
//! integration tests in `tests/` can use it (`use backtest_engine::...`).

pub mod broker;
pub mod data;
pub mod engine;
pub mod indicators;
pub mod metrics;
pub mod strategy;
