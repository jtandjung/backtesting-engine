# backtest_engine

Event-driven, bar-at-a-time backtester in Rust for stocks you choose. Several
tickers can share one cash pool, and parameter sweeps run in parallel. Trade
logs and equity curves are checked against backtesting.py, vectorbt and
NautilusTrader; a 484-run sweep takes 0.08 s (vectorbt ~0.46 s, backtesting.py
~18 s). See [benchmarks/README.md](benchmarks/README.md).

## Quick start
    uv run analysis/fetch_data.py AAPL MSFT          # daily bars into data/
    cargo test
    cargo run --release -- --config configs/sma_aapl.toml

Results go to the config's `out` folder (see [Output](#output)).

## Running a backtest
Every run needs a TOML config; command-line flags override it.

```toml
# configs/sma_portfolio.toml
strategy = "sma_crossover"          # a file in src/strategies/
tickers = ["AAPL", "MSFT", "SPY"]   # leave out = every CSV in data/
data = "data"                       # default "data"
out = "results/sma_portfolio"       # default "results"
periods_per_year = 252              # bars per year for annualizing; default 252 (US hourly: 1638)

[broker]                            # each key optional
starting_cash = 10000               # default 10000
commission_rate = 0.001             # fraction of trade value; default 0
slippage_rate = 0.0005              # fraction of price; default 0

[params]                            # the strategy's own parameters (its Params struct)
fast = 20
slow = 50
weights = { AAPL = 0.4, MSFT = 0.4, SPY = 0.2 }   # optional; equal weights if left out
```

| Flag | Overrides |
|---|---|
| `-c, --config <file>` | required |
| `-s, --strategy <name>` | `strategy` |
| `-t, --tickers A,B` | `tickers` |
| `-d, --data <dir>`, `-o, --out <dir>` | `data`, `out` |
| `-p, --param key=value ...` | entries of `[params]`, e.g. `-p fast=10 slow=40` |

Unknown keys and parameters are errors, so typos don't pass silently. When
running through cargo, `--` separates cargo's own flags from the engine's.

## Parameter sweeps
Add a `[sweep]` table of lists; every combination runs (in parallel), each on
top of `[params]`:

```toml
# configs/sma_sweep.toml
strategy = "sma_crossover"
tickers = ["AAPL"]
out = "results/sma_sweep"

[sweep]
fast = [5, 10, 20, 30, 50]
slow = [50, 100, 150, 200]
```

This writes `summary.csv` (one row per combination) instead of the single-run
files. Combinations the strategy rejects (here fast ≥ slow) are skipped with a
message on stderr.

## Adding a strategy or indicator
- Strategy: copy `src/strategies/template.rs.txt` to `src/strategies/<name>.rs`,
  fill in `Params` and `on_bars`, then add `pub mod <name>;` and one `build`
  line in `src/strategies/mod.rs`. Use it with `strategy = "<name>"`.
- Indicator: add `src/strategies/indicators/<name>.rs` implementing
  `Indicator`, and `pub mod <name>;` in `indicators/mod.rs`.

A strategy sees every ticker each date (`on_bars`), keeps its own indicators,
and pushes `Buy { ticker, weight }` / `Sell { ticker, frac }` actions; it
chooses its own weights.

| Strategy | Params |
|---|---|
| `sma_crossover`: buy when the fast SMA crosses above the slow one, sell when it crosses below | `fast` (30), `slow` (90), `weights` (equal) |

## Data conventions
- One CSV per ticker in `data/` (gitignored), columns `ts,open,high,low,close,volume`.
- `ts` is a Unix timestamp in seconds (UTC), strictly ascending.
- `analysis/fetch_data.py` downloads split- and dividend-adjusted daily bars
  from Yahoo Finance, with `ts` set to the 9:30 New York open of each day.
- Tickers don't need the same dates. Bars are aligned by timestamp, and a
  ticker with no bar on a date simply sits out that date.

## Fill rules
- Strategies decide using data through bar t; orders fill at the ticker's next
  bar's open. The rule lives only in the engine and broker, never in
  strategies or indicators.
- An order for a ticker with no bar on the next date waits for its next bar.
- Sells fill before buys. Same-day orders otherwise fill in the order the
  strategy pushed them, with older waiting orders first.
- Long only, whole shares. A Buy while already holding tops the position up to
  its weight (or does nothing); a Sell when flat does nothing.

## Costs and sizing
- **Slippage** moves the fill price against you: buys pay `open × (1 + slippage)`,
  sells get `open × (1 − slippage)`.
- **Commission** is `commission_rate × shares × fill price`, paid on both buys
  and sells.
- **Sizing** uses closed-trade equity: base = cash + cost of open positions
  (starting cash plus realized P&L; unrealized gains and losses are ignored).
  A buy's budget is `weight × base − cost already held`, capped at cash, and
  buys `floor(budget / (fill price × (1 + commission_rate)))` shares.
  A single ticker at weight 1.0 is all-in / all-out.
- The equity curve marks every position to market at its ticker's last known
  close.

## Output
Single run:
- `equity.csv`: `ts,equity`, one row per date.
- `trades.csv`: `ts,ticker,side,shares,price_per_share,commission`, one row
  per fill. `price_per_share` includes slippage; `commission` is in dollars.
- `metrics.csv`: `total_return,cagr,volatility,sharpe,max_drawdown`, one row.

Sweep: `summary.csv`, the swept parameters then the same metrics, one row per
combination.

Metrics are fractions (0.25 = 25%), from the mark-to-market equity curve:
volatility is the sample std of per-bar returns × √`periods_per_year`; Sharpe
uses a risk-free rate of 0 (NaN if equity never moves); max drawdown is the
largest fall from a peak.

## Plotting
    uv run analysis/plot_results.py results/sma_aapl          # → plot.html
    uv run analysis/plot_results.py results/sma_sweep         # → sweep.html

A single run gives price with buy/sell fills per ticker, the equity curve and
drawdown on one time axis. A sweep gives a heatmap of `--metric` (default
`sharpe`) over two swept parameters, best cell outlined. `--show` opens it in
the browser.

## Layout
    src/
      main.rs        general runner: config + flags → strategy → engine → files
      config.rs      the TOML run config
      data.rs        Bar, CSV loading, aligning tickers by timestamp
      broker.rs      cash, positions, sizing, costs, next-bar fills, trade log
      engine.rs      the date loop
      metrics.rs     metrics; writing equity, trades, metrics, summary CSVs
      strategies/    Strategy trait, build(), one file per strategy, template
        indicators/  Indicator trait, one file per indicator
    configs/         saved runs
    tests/           known-answer and end-to-end tests on hand-checked fixtures
    benches/         criterion speed benchmark (cargo bench)
    benchmarks/      runners for backtesting.py, vectorbt, Nautilus; compare.py;
                     sweep.py (correctness); speed.py (speed)
    analysis/        fetch_data.py, plot_results.py
