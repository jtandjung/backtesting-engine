# Correctness benchmarks

Each runner reproduces the engine's SMA crossover in another library and writes
`results/<library>/trades.csv` and `equity.csv` in the engine's format.
`compare.py` diffs them against the engine's run in `results/rust`.

```bash
cargo run --release -- --tickers AAPL --out results/rust sma --fast 50 --slow 100
uv run benchmarks/run_backtesting.py --ticker AAPL --fast 50 --slow 100
uv run benchmarks/run_vectorbt.py    --ticker AAPL --fast 50 --slow 100
uv run benchmarks/run_nautilus.py    --ticker AAPL --fast 50 --slow 100
uv run benchmarks/compare.py results/rust results/backtesting_py results/vectorbt results/nautilus
```

Every run must use the same case: one ticker (weight 1.0), the same SMA periods,
the same cash and the same costs. Always pass the SMA periods explicitly: the
engine's `sma` defaults (30/90) differ from the runners' defaults (50/100).

Flag names still differ between the two sides:

| Setting | Engine | Runners |
|---|---|---|
| starting cash | `--starting-cash` | `--cash` |
| commission | `--commission-rate` | `--commission` |
| slippage | `--slippage-rate` | `--slippage` |

All runners also accept `--data` and `--out`.

## Shared rules (see common.py)
Signal on bar t's close (fast crosses slow; ties are not a cross), fill at bar
t+1's open, all cash in whole shares, sell everything, equity = cash + shares × close.

## Known differences
| Library | Difference | Effect |
|---|---|---|
| backtesting.py | No percentage slippage (`spread` works differently) | runner refuses `--slippage` |
| backtesting.py | Reports commission per round trip, not per fill | runner computes per-fill commission from the rate; equity still checks the real charges |
| vectorbt | `accumulate=False`: a Buy while long is ignored; the engine tops up with leftover cash | only matters if a Buy repeats without a Sell between (ties in the SMAs) |
| Nautilus | All of a bar's prices share one timestamp, so on_bar orders fill at the close | runner feeds each bar as an open tick and a close tick, and submits on the open tick |
| Nautilus | Default test equity and USD round to cents | runner uses a 16-decimal instrument and currency |
| Nautilus | No percentage slippage (slips by whole ticks) | runner refuses `--slippage` |

## Results so far (AAPL 2010-2026, SMA 50/100, $10,000)
| Case | backtesting.py | vectorbt | Nautilus |
|---|---|---|---|
| No costs | 39/39 trades, equity within 2e-11 | 39/39, exact | 39/39, within 3e-11 |
| Commission 0.1% | 39/39, within 3e-11 | 39/39, exact | 39/39, within 8e-11 |
| Commission 0.1% + slippage 0.05% | n/a | 39/39, exact | n/a |
