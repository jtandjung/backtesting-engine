# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Compare two result folders (trades.csv + equity.csv) and report where they differ.

Usage: uv run benchmarks/compare.py results results/vectorbt [results/backtesting_py ...]

The first folder is the reference (normally the Rust engine's). Each other folder
is compared with it:
- trades: same count, then trade by trade: ts, ticker, side, shares exactly;
  price and commission within a relative tolerance. Stops at the first mismatch
  and prints the trades around it, since later trades usually differ because of it.
- equity: same timestamps, then the largest gap and the first bar over tolerance.
Exits with status 1 if anything differs, so it can run in scripts.
"""

from __future__ import annotations

import argparse
import csv
import sys
from datetime import datetime, timezone
from pathlib import Path


def read_trades(folder: Path) -> list[dict]:
    path = folder / "trades.csv"
    if not path.exists() or path.stat().st_size == 0:
        return []  # the engine writes an empty file when there are no trades
    with open(path, newline="") as f:
        return [
            {
                "ts": int(row["ts"]),
                "ticker": row["ticker"],
                "side": row["side"],
                "shares": int(row["shares"]),
                "price": float(row["price_per_share"]),
                "commission": float(row["commission"]),
            }
            for row in csv.DictReader(f)
        ]


def read_equity(folder: Path) -> dict[int, float]:
    with open(folder / "equity.csv", newline="") as f:
        return {int(row["ts"]): float(row["equity"]) for row in csv.DictReader(f)}


def day(ts: int) -> str:
    return datetime.fromtimestamp(ts, timezone.utc).strftime("%Y-%m-%d")


def fmt(trade: dict | None) -> str:
    if trade is None:
        return "(none)"
    return (f"{day(trade['ts'])} {trade['ticker']:<6} {trade['side']:<4} "
            f"{trade['shares']:>8} @ {trade['price']:.6f}  comm {trade['commission']:.6f}")


def close(a: float, b: float, rel: float) -> bool:
    return abs(a - b) <= rel * max(1.0, abs(a), abs(b))


def compare_trades(ref: list[dict], other: list[dict], rel: float) -> tuple[bool, list[str]]:
    """Returns (all match, report lines)."""
    for i in range(max(len(ref), len(other))):
        a = ref[i] if i < len(ref) else None
        b = other[i] if i < len(other) else None
        same = (
            a is not None and b is not None
            and (a["ts"], a["ticker"], a["side"], a["shares"])
            == (b["ts"], b["ticker"], b["side"], b["shares"])
            and close(a["price"], b["price"], rel)
            and close(a["commission"], b["commission"], rel)
        )
        if not same:
            lines = [f"trades: FIRST MISMATCH at trade #{i + 1} "
                     f"(reference has {len(ref)}, other has {len(other)})"]
            for j in range(max(0, i - 2), min(i + 3, max(len(ref), len(other)))):
                marker = ">>" if j == i else "  "
                ra = ref[j] if j < len(ref) else None
                rb = other[j] if j < len(other) else None
                lines.append(f" {marker} #{j + 1:<4} ref:   {fmt(ra)}")
                lines.append(f"         other: {fmt(rb)}")
            return False, lines
    return True, [f"trades: all {len(ref)} match"]


def compare_equity(ref: dict[int, float], other: dict[int, float], rel: float) -> tuple[bool, list[str]]:
    """Returns (all match, report lines)."""
    only_ref = sorted(set(ref) - set(other))
    only_other = sorted(set(other) - set(ref))
    if only_ref or only_other:
        lines = [f"equity: timestamps differ ({len(only_ref)} only in reference, "
                 f"{len(only_other)} only in other)"]
        lines += [f"   e.g. {day(ts)} ({ts})" for ts in only_ref[:3] + only_other[:3]]
        return False, lines

    worst_ts, worst_gap, first_bad = None, 0.0, None
    for ts in sorted(ref):
        gap = abs(ref[ts] - other[ts])
        if gap > worst_gap:
            worst_ts, worst_gap = ts, gap
        if first_bad is None and not close(ref[ts], other[ts], rel):
            first_bad = ts

    if first_bad is None:
        where = f" on {day(worst_ts)}" if worst_ts is not None else ""
        return True, [f"equity: all {len(ref)} points match (largest gap {worst_gap:.3g}{where})"]
    return False, [
        f"equity: FIRST MISMATCH on {day(first_bad)}: "
        f"ref {ref[first_bad]:.6f}, other {other[first_bad]:.6f}",
        f"        largest gap {worst_gap:.6f} on {day(worst_ts)}",
    ]


def compare_folders(reference: Path, other: Path, rel: float = 1e-9) -> tuple[bool, list[str]]:
    """Compares trades and equity of two result folders. Returns (all match, report lines)."""
    ok_t, lines_t = compare_trades(read_trades(reference), read_trades(other), rel)
    ok_e, lines_e = compare_equity(read_equity(reference), read_equity(other), rel)
    return ok_t and ok_e, lines_t + lines_e


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("reference", type=Path)
    parser.add_argument("others", type=Path, nargs="+")
    parser.add_argument("--rel", type=float, default=1e-9,
                        help="relative tolerance for prices, commissions and equity")
    args = parser.parse_args()

    all_ok = True
    for folder in args.others:
        print(f"{folder} vs {args.reference}")
        ok, lines = compare_folders(args.reference, folder, args.rel)
        for line in lines:
            print("  " + line)
        all_ok &= ok
    sys.exit(0 if all_ok else 1)


if __name__ == "__main__":
    main()
