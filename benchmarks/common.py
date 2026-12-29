"""Shared helpers for the benchmark runners.

Every runner reads data/{TICKER}.csv, runs the same SMA crossover as the Rust
engine, and writes results/<library>/trades.csv and equity.csv in the engine's
format, so compare.py can diff them against the engine's output.

Rules every runner must reproduce (see CLAUDE.md, src/strategies/sma_crossover.rs, src/broker.rs):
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
import math
from dataclasses import dataclass
from pathlib import Path

import pandas as pd

ROOT = Path(__file__).resolve().parent.parent


@dataclass(frozen=True)
class Case:
    """One benchmark configuration: what every program must run identically.
    Each ticker gets weight 1 / len(tickers), like the engine's equal weights."""
    tickers: tuple[str, ...]
    fast: int
    slow: int
    starting_cash: float = 10_000.0
    commission_rate: float = 0.0
    slippage_rate: float = 0.0

    @property
    def ticker(self) -> str:
        """The only ticker, for runners that support a single one."""
        if len(self.tickers) != 1:
            raise ValueError(f"expected one ticker, got {len(self.tickers)}")
        return self.tickers[0]

    @property
    def weight(self) -> float:
        return 1.0 / len(self.tickers)

    @classmethod
    def from_args(cls, args: argparse.Namespace) -> "Case":
        return cls(tuple(args.tickers), args.fast, args.slow, args.starting_cash,
                   args.commission_rate, args.slippage_rate)


@dataclass
class Fill:
    ts: pd.Timestamp
    ticker: str
    side: str  # "Buy" or "Sell"
    shares: int
    price_per_share: float
    commission: float


def parse_args(library: str, multi_ticker: bool = False) -> argparse.Namespace:
    """Same flags and defaults as the Rust engine's command line, so one argument
    list works for every program, e.g. `--tickers AAPL sma --fast 50 --slow 100`.
    """
    parser = argparse.ArgumentParser(description=f"Run the benchmark strategy in {library}.")
    parser.add_argument("-d", "--data", type=Path, default=ROOT / "data",
                        help="source data folder")
    parser.add_argument("-o", "--out", type=Path, default=ROOT / "results" / library,
                        help="output folder")
    parser.add_argument("-t", "--tickers", type=lambda s: s.split(","),
                        help="comma-separated (default: every CSV in --data)")
    parser.add_argument("--starting-cash", type=float, default=10_000.0)
    parser.add_argument("--commission-rate", type=float, default=0.0,
                        help="fraction of trade value, e.g. 0.001")
    parser.add_argument("--slippage-rate", type=float, default=0.0,
                        help="fraction of the open price, e.g. 0.0005")

    strategies = parser.add_subparsers(dest="strategy", required=True)
    sma = strategies.add_parser("sma", help="SMA crossover strategy")
    sma.add_argument("-f", "--fast", type=int, default=30)
    sma.add_argument("-s", "--slow", type=int, default=90)

    args = parser.parse_args()
    if not args.tickers:
        args.tickers = sorted(p.stem for p in args.data.glob("*.csv"))
    if not multi_ticker and len(args.tickers) != 1:
        parser.error(f"{library} runner supports exactly one ticker")
    if not 0 < args.fast < args.slow:
        parser.error("need 0 < fast < slow")
    return args


def load_bars(data_dir: Path, ticker: str) -> pd.DataFrame:
    """Bars indexed by UTC timestamp, columns open/high/low/close/volume."""
    df = pd.read_csv(data_dir / f"{ticker}.csv")
    df.index = pd.to_datetime(df.pop("ts"), unit="s", utc=True)
    return df


def cross_signal(prev_fast: float, prev_slow: float, fast: float, slow: float) -> int:
    """One bar of crossover_signals, on plain floats: +1 Buy, -1 Sell, 0 Hold.
    Any missing (NaN) value means Hold, as during warm-up."""
    if any(math.isnan(x) for x in (prev_fast, prev_slow, fast, slow)):
        return 0
    if prev_fast <= prev_slow and fast > slow:
        return 1
    if prev_fast >= prev_slow and fast < slow:
        return -1
    return 0


def crossover_signals(fast: pd.Series, slow: pd.Series) -> pd.Series:
    """+1 = Buy, -1 = Sell, 0 = Hold, for each bar. Same rule as SMACrossover."""
    prev_fast, prev_slow = fast.shift(1), slow.shift(1)
    ready = fast.notna() & slow.notna() & prev_fast.notna() & prev_slow.notna()
    buy = ready & (prev_fast <= prev_slow) & (fast > slow)
    sell = ready & (prev_fast >= prev_slow) & (fast < slow)
    return buy.astype(int) - sell.astype(int)


def run_cli(library: str, run, supports_slippage: bool, slippage_note: str = "",
            multi_ticker: bool = False) -> None:
    """Command-line wrapper shared by the runners: parse flags, run, write results.
    `run(data, case)` gets {ticker: bars} and returns (fills, equity)."""
    args = parse_args(library, multi_ticker)
    case = Case.from_args(args)
    if case.slippage_rate and not supports_slippage:
        raise SystemExit(f"{slippage_note}; run with --slippage-rate 0")
    data = {ticker: load_bars(args.data, ticker) for ticker in case.tickers}
    fills, equity = run(data, case)
    write_results(args.out, fills, equity)


def write_results(out_dir: Path, fills: list[Fill], equity: pd.Series, quiet: bool = False) -> None:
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

    if not quiet:
        print(f"{len(fills)} fills, final equity {equity.iloc[-1]:.2f} -> {out_dir}")


def unix_seconds(ts: pd.Timestamp) -> int:
    ts = pd.Timestamp(ts)
    if ts.tzinfo is None:
        ts = ts.tz_localize("UTC")
    return int(ts.timestamp())
