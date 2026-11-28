# backtest_engine

Event-driven, bar-at-a-time backtester for single stocks.

## Data conventions
- One CSV per ticker in `data/` (gitignored), columns `ts,open,high,low,close,volume`.
- `ts` is a Unix timestamp in seconds (UTC). Bars strictly ascending by `ts`.
- TODO: adjusted vs. unadjusted prices; whether `ts` marks bar start or end.

## Fill rules
- Strategy decides using data through bar t; orders fill at bar t+1's open.
- This rule lives only in the engine/broker.

## Cost assumptions
- TODO: commission model, slippage model, position sizing.

## Running
    cargo test
    cargo run --release
    python analysis/plot_results.py
