"""Shared helpers for the benchmark runners.

Every runner reads data/{TICKER}.csv, runs the same SMA crossover as the Rust
engine, and writes results/<library>/trades.csv and equity.csv in the engine's
format, so compare.py can diff them against the engine's output.

Rules every runner must reproduce (see CLAUDE.md, src/strategy.rs, src/broker.rs):
- Signals on bar t's close: Buy when the fast SMA crosses above the slow one
  (prev fast <= prev slow and now fast > slow), Sell when it crosses below
  (prev fast >= prev slow and now fast < slow). Both SMAs must be warmed up on
  bars t-1 and t, so the first possible signal is on bar `slow + 1`.
- Orders fill at bar t+1's open. Signals on the last bar never fill.
- Buy: whole shares, all cash (single ticker, weight 1.0). Sell: all shares.
- Buy price = open * (1 + slippage); sell price = open * (1 - slippage);
  commission = shares * price * commission_rate, in dollars.
- Equity = cash + shares * close, one point per bar.
"""

from __future__ import annotations

import argparse
import csv
from dataclasses import dataclass
from pathlib import Path

import pandas as pd

ROOT = Path(__file__).resolve().parent.parent


@dataclass
class Fill:
    ts: pd.Timestamp
    ticker: str
    side: str  # "Buy" or "Sell"
    shares: int
    price_per_share: float
    commission: float


def parse_args(library: str) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=f"Run the SMA crossover benchmark in {library}.")
    parser.add_argument("--ticker", default="AAPL")
    parser.add_argument("--fast", type=int, default=50)
    parser.add_argument("--slow", type=int, default=100)
    parser.add_argument("--cash", type=float, default=10_000.0)
    parser.add_argument("--commission", type=float, default=0.0, help="rate, e.g. 0.001")
    parser.add_argument("--slippage", type=float, default=0.0, help="rate, e.g. 0.0005")
    parser.add_argument("--data", type=Path, default=ROOT / "data")
    parser.add_argument("--out", type=Path, default=ROOT / "results" / library)
    args = parser.parse_args()
    if not 0 < args.fast < args.slow:
        parser.error("need 0 < fast < slow")
    return args


def load_bars(data_dir: Path, ticker: str) -> pd.DataFrame:
    """Bars indexed by UTC timestamp, columns open/high/low/close/volume."""
    df = pd.read_csv(data_dir / f"{ticker}.csv")
    df.index = pd.to_datetime(df.pop("ts"), unit="s", utc=True)
    return df


def crossover_signals(fast: pd.Series, slow: pd.Series) -> pd.Series:
    """+1 = Buy, -1 = Sell, 0 = Hold, for each bar. Same rule as SMACrossover."""
    prev_fast, prev_slow = fast.shift(1), slow.shift(1)
    ready = fast.notna() & slow.notna() & prev_fast.notna() & prev_slow.notna()
    buy = ready & (prev_fast <= prev_slow) & (fast > slow)
    sell = ready & (prev_fast >= prev_slow) & (fast < slow)
    return buy.astype(int) - sell.astype(int)


def write_results(out_dir: Path, fills: list[Fill], equity: pd.Series) -> None:
    """Writes trades.csv and equity.csv in the Rust engine's format (ts in Unix seconds)."""
    out_dir.mkdir(parents=True, exist_ok=True)

    with open(out_dir / "trades.csv", "w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["ts", "ticker", "side", "shares", "price_per_share", "commission"])
        for fill in sorted(fills, key=lambda x: (x.ts, x.side != "Sell")):
            writer.writerow([
                unix_seconds(fill.ts), fill.ticker, fill.side, fill.shares,
                repr(float(fill.price_per_share)), repr(float(fill.commission)),
            ])

    with open(out_dir / "equity.csv", "w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["ts", "equity"])
        for ts, value in equity.items():
            writer.writerow([unix_seconds(ts), repr(float(value))])

    print(f"{len(fills)} fills, final equity {equity.iloc[-1]:.2f} -> {out_dir}")


def unix_seconds(ts: pd.Timestamp) -> int:
    ts = pd.Timestamp(ts)
    if ts.tzinfo is None:
        ts = ts.tz_localize("UTC")
    return int(ts.timestamp())
