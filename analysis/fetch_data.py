# /// script
# requires-python = ">=3.10"
# dependencies = ["yfinance", "pandas"]
# ///
"""Download daily bars from Yahoo Finance into data/{TICKER}.csv.

Usage: uv run analysis/fetch_data.py AAPL MSFT [--start 2010-01-01] [--end 2025-01-01]

Output matches what src/data.rs expects: ts,open,high,low,close,volume
- ts = Unix seconds (UTC) at the bar's start: 9:30 New York on the trading day,
  same convention as tests/fixtures (DST handled by the timezone conversion).
- Prices are split- and dividend-adjusted (auto_adjust=True), so splits don't look
  like crashes. Volume is as reported.
"""

import argparse
from pathlib import Path

import pandas as pd
import yfinance as yf

DATA_DIR = Path(__file__).resolve().parent.parent / "data"


def fetch(ticker: str, start: str, end: str | None) -> pd.DataFrame:
    df = yf.download(
        ticker,
        start=start,
        end=end,
        interval="1d",
        auto_adjust=True,
        progress=False,
        multi_level_index=False,
    )
    if df.empty:
        raise SystemExit(f"{ticker}: no data returned (bad ticker or date range?)")

    df = df.dropna(subset=["Open", "High", "Low", "Close"])
    dates = pd.DatetimeIndex(df.index).tz_localize(None).normalize()
    opens = (dates + pd.Timedelta(hours=9, minutes=30)).tz_localize("America/New_York")
    epoch = pd.Timestamp("1970-01-01", tz="UTC")
    ts = (opens.tz_convert("UTC") - epoch) // pd.Timedelta(seconds=1)

    out = pd.DataFrame(
        {
            "ts": ts,
            "open": df["Open"].to_numpy(),
            "high": df["High"].to_numpy(),
            "low": df["Low"].to_numpy(),
            "close": df["Close"].to_numpy(),
            "volume": df["Volume"].to_numpy(dtype=float),
        }
    )
    out = out.drop_duplicates("ts").sort_values("ts")
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("tickers", nargs="+")
    parser.add_argument("--start", default="2010-01-01")
    parser.add_argument("--end", default=None, help="exclusive; default = today")
    args = parser.parse_args()

    DATA_DIR.mkdir(exist_ok=True)
    for ticker in args.tickers:
        ticker = ticker.upper()
        df = fetch(ticker, args.start, args.end)
        path = DATA_DIR / f"{ticker}.csv"
        df.to_csv(path, index=False)
        first = pd.Timestamp(df["ts"].iloc[0], unit="s").date()
        last = pd.Timestamp(df["ts"].iloc[-1], unit="s").date()
        print(f"{ticker}: {len(df)} bars, {first} to {last} -> {path}")


if __name__ == "__main__":
    main()
