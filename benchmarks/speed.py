# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["backtesting==0.6.6", "vectorbt==1.2.2", "pandas"]
# ///
"""Speed of the engine vs backtesting.py and vectorbt on the same SMA crossover.

Usage: cargo build --release && uv run benchmarks/speed.py [--ticker AAPL]

484 SMA pairs on one ticker, no costs. Checks every final equity against the
engine first, then times (medians): CSV load, one backtest, the sweep
(backtesting.py in a loop, vectorbt as one vectorized call after a Numba
warm-up), and the engine binary end to end on 1 thread and all cores.
In-process engine times: `cargo bench --bench engine`.
"""

from __future__ import annotations

import argparse
import os
import statistics
import subprocess
import time
import warnings

os.environ.setdefault("TQDM_DISABLE", "1")

import numpy as np
import pandas as pd
import vectorbt as vbt
from backtesting import Backtest

from common import ROOT, load_bars
from run_backtesting import make_strategy

ENGINE = ROOT / "target" / "release" / "backtest_engine"
CASH = 10_000.0
FASTS = list(range(5, 101, 5))
SLOWS = list(range(50, 301, 10))
PAIRS = [(f, s) for f in FASTS for s in SLOWS if f < s]


def timed(fn, repeats: int) -> tuple[float, object]:
    """Median seconds over `repeats` calls, and the last result."""
    times, result = [], None
    for _ in range(repeats):
        start = time.perf_counter()
        result = fn()
        times.append(time.perf_counter() - start)
    return statistics.median(times), result


# ---- engine ----

def engine_sweep(ticker: str, out, threads: int | None) -> None:
    config = out / "grid.toml"
    config.write_text(
        f'strategy = "sma_crossover"\ntickers = ["{ticker}"]\ndata = "{ROOT / "data"}"\n'
        f'out = "{out}"\n[sweep]\nfast = {FASTS}\nslow = {SLOWS}\n')
    env = dict(os.environ)
    if threads:
        env["RAYON_NUM_THREADS"] = str(threads)
    subprocess.run([ENGINE, "--config", config], check=True, env=env, stderr=subprocess.DEVNULL)


def engine_final_equity(out) -> dict[tuple[int, int], float]:
    summary = pd.read_csv(out / "summary.csv")
    return {(r.fast, r.slow): CASH * (1 + r.total_return) for r in summary.itertuples()}


# ---- backtesting.py ----

def bt_data(bars: pd.DataFrame) -> pd.DataFrame:
    data = bars.rename(columns=str.capitalize)
    data.index = data.index.tz_localize(None)
    return data


def bt_one(data: pd.DataFrame, fast: int, slow: int) -> float:
    bt = Backtest(data, make_strategy(fast, slow), cash=CASH, trade_on_close=False,
                  exclusive_orders=False, finalize_trades=False)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        return float(bt.run()["Equity Final [$]"])


def bt_sweep(data: pd.DataFrame) -> dict[tuple[int, int], float]:
    return {(f, s): bt_one(data, f, s) for f, s in PAIRS}


# ---- vectorbt ----

def vbt_portfolio(bars: pd.DataFrame, pairs: list[tuple[int, int]]) -> pd.Series:
    """Final value of every pair, one column each; crossover_signals' rule on arrays."""
    close = bars["close"]
    windows = sorted({w for pair in pairs for w in pair})
    ma = vbt.MA.run(close, windows).ma.to_numpy()  # one column per window
    col = {w: i for i, w in enumerate(windows)}
    fast = ma[:, [col[f] for f, _ in pairs]]
    slow = ma[:, [col[s] for _, s in pairs]]
    prev_fast, prev_slow = np.roll(fast, 1, axis=0), np.roll(slow, 1, axis=0)
    prev_fast[0] = prev_slow[0] = np.nan
    with np.errstate(invalid="ignore"):
        buy = (prev_fast <= prev_slow) & (fast > slow)
        sell = (prev_fast >= prev_slow) & (fast < slow)
    # A signal on bar t fills at bar t+1's open.
    entries = np.zeros_like(buy)
    exits = np.zeros_like(sell)
    entries[1:], exits[1:] = buy[:-1], sell[:-1]
    columns = pd.MultiIndex.from_tuples(pairs, names=["fast", "slow"])
    entries = pd.DataFrame(entries, index=close.index, columns=columns)
    exits = pd.DataFrame(exits, index=close.index, columns=columns)
    pf = vbt.Portfolio.from_signals(close=close, entries=entries, exits=exits, price=bars["open"],
                                    size=np.inf, size_granularity=1, init_cash=CASH, freq="1D")
    return pf.value().iloc[-1]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--ticker", default="AAPL")
    args = parser.parse_args()
    out = ROOT / "results" / "speed"
    out.mkdir(parents=True, exist_ok=True)
    print(f"{args.ticker}, {len(PAIRS)} SMA pairs\n")

    # Correctness first: every pair's final equity must match the engine's.
    bars = load_bars(ROOT / "data", args.ticker)
    data = bt_data(bars)
    engine_sweep(args.ticker, out, None)
    expected = engine_final_equity(out)
    bt_values = bt_sweep(data)
    vbt_values = vbt_portfolio(bars, PAIRS)  # also compiles Numba code
    for name, values in [("backtesting.py", bt_values), ("vectorbt", vbt_values.to_dict())]:
        bad = [p for p in PAIRS if abs(values[p] / expected[p] - 1) > 1e-9]
        print(f"correctness {name}: {len(PAIRS) - len(bad)}/{len(PAIRS)} final equities match"
              + (f", first mismatch {bad[0]}" if bad else ""))
    print()

    rows = []
    t, _ = timed(lambda: load_bars(ROOT / "data", args.ticker), 20)
    rows.append(("load CSV (pandas)", t))
    t, _ = timed(lambda: bt_one(data, 50, 100), 10)
    rows.append(("backtesting.py: one backtest", t))
    t, _ = timed(lambda: vbt_portfolio(bars, [(50, 100)]), 10)
    rows.append(("vectorbt: one backtest", t))
    t, _ = timed(lambda: bt_sweep(data), 1)
    rows.append((f"backtesting.py: sweep, loop (1 run)", t))
    t, _ = timed(lambda: vbt_portfolio(bars, PAIRS), 5)
    rows.append(("vectorbt: sweep, vectorized", t))
    for threads, label in [(1, "1 thread"), (None, "all cores")]:
        t, _ = timed(lambda: engine_sweep(args.ticker, out, threads), 10)
        rows.append((f"engine binary: sweep, {label}, end to end", t))

    width = max(len(name) for name, _ in rows)
    for name, t in rows:
        print(f"{name:<{width}}  {t * 1000:10.1f} ms")


if __name__ == "__main__":
    main()
