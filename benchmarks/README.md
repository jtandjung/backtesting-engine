# Benchmarks: correctness and speed

Each runner reproduces the engine's SMA crossover in another library and writes
`results/<library>/trades.csv` and `equity.csv` in the engine's format.
`compare.py` diffs them against the engine's run in `results/rust`.

The engine runs from a TOML config (`--config`, flags override it); the runners
take command-line arguments (`--tickers`, `--data`, `--out`, `--starting-cash`,
`--commission-rate`, `--slippage-rate`, then the `sma` subcommand with
`--fast`/`--slow`) with the engine's defaults. `configs/sma_aapl.toml` is AAPL
with SMA 50/100, so this compares all four:

```bash
cargo run --release -- --config configs/sma_aapl.toml --out results/rust
ARGS="--tickers AAPL sma --fast 50 --slow 100"
uv run benchmarks/run_backtesting.py $ARGS
uv run benchmarks/run_vectorbt.py    $ARGS
uv run benchmarks/run_nautilus.py    $ARGS
uv run benchmarks/compare.py results/rust results/backtesting_py results/vectorbt results/nautilus
```

`--out` defaults to `results/<library>` for each runner. `--tickers` defaults to
every CSV in `--data`. Several tickers share one cash pool with equal weights;
only the Nautilus runner supports that (backtesting.py is single-asset, and
vectorbt's shared-cash sizing is mark-to-market, not closed-trade equity).

## Sweep: many cases at once
```bash
uv run benchmarks/sweep.py                                  # every ticker in data/, all pairs and cost cases
uv run benchmarks/sweep.py --tickers AAPL,F --pairs 10/30,50/200 --cases none,commission
uv run benchmarks/sweep.py --portfolios AAPL+MSFT,SPY+TLT+GLD   # shared-cash portfolios
```
For each ticker × SMA pair × cost case it writes a TOML config, runs the
engine's release binary on it, runs every library that supports the case (all in
one Python process), compares them with `compare.py`, and prints one line per case plus a summary. Cost cases:
`none`, `commission` (0.1%), `costs` (0.1% commission + 0.05% slippage, vectorbt
only). With `--portfolios`, each `+`-joined group is one shared-cash backtest and
only multi-ticker runners (Nautilus) take part. Failing cases keep their folders
in `results/sweep/` for inspection.

## Shared rules (see common.py)
Signal on bar t's close (fast crosses slow; ties are not a cross), fill at bar
t+1's open, all cash in whole shares, sell everything, equity = cash + shares × close.

## Known differences
| Library | Difference | Effect |
|---|---|---|
| backtesting.py | `spread` raises the entry price (× (1 + spread)) but exits at the raw price: one side per round trip, while the engine slips both | runner refuses `--slippage-rate` |
| backtesting.py | Reports commission per round trip, not per fill | runner computes per-fill commission from the rate; equity still checks the real charges |
| vectorbt | `accumulate=False`: a Buy while long is ignored; the engine tops up with leftover cash | only matters if a Buy repeats without a Sell between (ties in the SMAs) |
| Nautilus | All of a bar's prices share one timestamp, so on_bar orders fill at the close | runner feeds each bar as an open tick and a close tick, and submits after the open ticks |
| Nautilus | Fills arrive just after submission, not immediately | runner submits one order at a time, sizing each after the previous fill |
| Nautilus | No closed-trade equity sizing | runner computes the engine's budget itself (weight × (cash + cost of open positions) − cost held, capped at cash); Nautilus does execution, fees, cash and positions |
| Nautilus | Default test equity and USD round to cents | runner uses a 16-decimal instrument and currency |
| Nautilus | Built-in fill models slip by whole ticks, not a percentage | runner refuses `--slippage-rate`; a custom `FillModel` could match it |

## Results so far (AAPL 2010-2026, SMA 50/100, $10,000)
| Case | backtesting.py | vectorbt | Nautilus |
|---|---|---|---|
| No costs | 39/39 trades, equity within 2e-11 | 39/39, exact | 39/39, within 3e-11 |
| Commission 0.1% | 39/39, within 3e-11 | 39/39, exact | 39/39, within 8e-11 |
| Commission 0.1% + slippage 0.05% | n/a | 39/39, exact | n/a |

## Sweep results (20 tickers, 2010-2026, $10,000)
Tickers: AAPL AMD AMZN BAC F GE GLD GME INTC IWM JPM KO META MSFT NVDA QQQ SPY
TLT TSLA XOM. SMA pairs: 5/20, 10/30, 20/50, 30/90, 50/100, 50/200. Cost cases:
none, commission 0.1%, commission 0.1% + slippage 0.05%.

| Library | Cases matched (trades and equity, rel. tolerance 1e-9) |
|---|---|
| backtesting.py | 240/240 |
| vectorbt | 360/360 |
| Nautilus | 240/240 |

360 cases, 37,329 engine trades in total (13 to 291 per case); about 15 minutes.

## Portfolio results (shared cash, equal weights, Nautilus)
Portfolios: AAPL+MSFT, SPY+TLT+GLD, F+BAC+GE+AMD, TSLA+META+NVDA (late listings),
AAPL+AMZN+JPM+XOM+KO, and all 20 tickers together. SMA pairs 5/20, 20/50,
50/200; cost cases none and commission 0.1%.

| Library | Cases matched |
|---|---|
| Nautilus | 36/36 (27,354 trades) |

Also matches the hand-calculated two-ticker fixture (`tests/fixtures/two_tickers`,
SMA 2/3), which includes a missing bar.

## Speed
```bash
cargo bench --bench engine          # engine in-process: load, one backtest, 484-run sweep
cargo build --release && uv run benchmarks/speed.py
```
Same work everywhere: AAPL daily (4,267 bars), SMA crossover, no costs, all-in.
The sweep is fast 5..100 step 5 × slow 50..300 step 10 with fast < slow (484
runs). `speed.py` first checks that all 484 final equities from backtesting.py
and vectorbt match the engine, then times. backtesting.py loops over the runs;
vectorbt runs them as 484 columns of one call (its intended use, single thread,
Numba warmed up). Every program builds the full equity curve of every run.

Results on a 4-core / 8-thread laptop (i7-1185G7, WSL2), medians of three
`speed.py` runs and `cargo bench`, data already loaded unless noted:

| | one backtest | 484-run sweep |
|---|---|---|
| backtesting.py | ~38 ms | ~18 s |
| vectorbt | ~32 ms (mostly pandas overhead) | ~0.46 s |
| engine, 1 thread | 0.34 ms | 0.16 s |
| engine, all cores | – | 0.077 s |
| engine binary end to end (start, load, run, summary.csv) | – | 0.17 s (1 thread), 0.08 s (all cores) |

Runs agree within ~5% on a quiet machine; under background load everything
was 25–40% slower, but the ratios held roughly. vectorbt's sweep is about half
Numba simulation and half wrapping 484 equity curves into pandas. Loading
AAPL: engine 3.3 ms, pandas 1.7 ms. The 8-thread sweep speedup is only ~2×:
4 physical cores, and each run is short (0.34 ms), so scheduling overhead and
memory bandwidth limit it.
