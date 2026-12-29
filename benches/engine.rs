//! `cargo bench`: AAPL daily, SMA crossover, same grid as benchmarks/speed.py.

use std::hint::black_box;
use std::sync::Arc;

use backtest_engine::{
    broker::BrokerConfig,
    data::{AlignedData, load_tickers},
    engine::Engine,
    metrics::Metrics,
    strategies,
};
use criterion::{Criterion, criterion_group, criterion_main};
use rayon::prelude::*;

fn params(fast: i64, slow: i64) -> toml::Table {
    toml::from_str(&format!("fast = {fast}\nslow = {slow}")).unwrap()
}

/// fast 5..=100 step 5 × slow 50..=300 step 10, fast < slow: 484 runs.
fn grid() -> Vec<toml::Table> {
    let mut sets = Vec::new();
    for fast in (5..=100).step_by(5) {
        for slow in (50..=300).step_by(10) {
            if fast < slow {
                sets.push(params(fast, slow));
            }
        }
    }
    sets
}

fn sweep_one(data: &Arc<AlignedData>, params: &toml::Table) -> Metrics {
    let strategy = strategies::build("sma_crossover", params.clone()).unwrap();
    let result = Engine::new(BrokerConfig::default(), Arc::clone(data), strategy).run();
    Metrics::from_curve(&result.equity_curve, 252.0).unwrap()
}

fn benches(c: &mut Criterion) {
    c.bench_function("load AAPL", |b| {
        b.iter(|| load_tickers("data", &["AAPL"]).unwrap())
    });

    let data = load_tickers("data", &["AAPL"]).unwrap();
    c.bench_function("one backtest 50/100", |b| {
        b.iter(|| sweep_one(&data, black_box(&params(50, 100))))
    });

    let sets = grid();
    let mut group = c.benchmark_group("sweep 484");
    group.sample_size(20);
    group.bench_function("1 thread", |b| {
        b.iter(|| sets.iter().map(|p| sweep_one(&data, p)).collect::<Vec<_>>())
    });
    group.bench_function("all cores", |b| {
        b.iter(|| {
            sets.par_iter()
                .map(|p| sweep_one(&data, p))
                .collect::<Vec<_>>()
        })
    });
    group.finish();
}

criterion_group!(engine, benches);
criterion_main!(engine);
