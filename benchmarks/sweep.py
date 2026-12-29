# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = [
#     "backtesting==0.6.6",
#     "vectorbt==1.2.2",
#     "nautilus_trader==1.231.0",
#     "pandas",
# ]
# ///
"""Run many benchmark cases through the engine and every library, and report mismatches.

Usage: uv run benchmarks/sweep.py [--tickers AAPL,MSFT] [--pairs 10/30,50/200] [--cases none,commission]
       uv run benchmarks/sweep.py --portfolios AAPL+MSFT,SPY+TLT+GLD [--pairs ...] [--cases ...]

Without --portfolios each ticker runs alone (weight 1.0). With --portfolios each
group runs as one backtest with shared cash and equal weights, and only libraries
that support several tickers take part.

For every ticker (or portfolio) x SMA pair x cost case: run the engine's release binary, run each
library that supports the case in this one process (so vectorbt compiles its Numba
code once), compare each with the engine using compare.py, and print a summary.
Folders of failing cases are kept under --out for inspection; passing ones are removed.
Exits with status 1 if any case fails.
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

import run_backtesting
import run_nautilus
import run_vectorbt
from common import ROOT, Case, load_bars, write_results
from compare import compare_folders

LIBRARIES = {
    "backtesting_py": run_backtesting,
    "vectorbt": run_vectorbt,
    "nautilus": run_nautilus,
}
COST_CASES = {  # name -> (commission_rate, slippage_rate)
    "none": (0.0, 0.0),
    "commission": (0.001, 0.0),
    "costs": (0.001, 0.0005),
}
ENGINE = ROOT / "target" / "release" / "backtest_engine"


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--data", type=Path, default=ROOT / "data")
    parser.add_argument("--out", type=Path, default=ROOT / "results" / "sweep")
    parser.add_argument("--tickers", type=lambda s: s.split(","),
                        help="comma-separated (default: every CSV in --data)")
    parser.add_argument("--portfolios", type=lambda s: [tuple(g.split("+")) for g in s.split(",")],
                        help="comma-separated groups of +-joined tickers, e.g. AAPL+MSFT,SPY+TLT")
    parser.add_argument("--pairs", default="5/20,10/30,20/50,30/90,50/100,50/200",
                        help="comma-separated fast/slow SMA periods")
    parser.add_argument("--cases", default=",".join(COST_CASES),
                        help=f"comma-separated cost cases from: {', '.join(COST_CASES)}")
    parser.add_argument("--starting-cash", type=float, default=10_000.0)
    parser.add_argument("--keep", action="store_true", help="keep folders of passing cases too")
    args = parser.parse_args()
    args.tickers = args.tickers or sorted(p.stem for p in args.data.glob("*.csv"))
    args.pairs = [tuple(int(n) for n in pair.split("/")) for pair in args.pairs.split(",")]
    args.cases = args.cases.split(",")
    unknown = [c for c in args.cases if c not in COST_CASES]
    if unknown:
        parser.error(f"unknown cost case(s): {', '.join(unknown)}")
    return args


def run_engine(case: Case, data: Path, out: Path) -> None:
    """Writes the case as a TOML run config next to its results and runs the engine on it."""
    out.mkdir(parents=True, exist_ok=True)
    config = out / "run.toml"
    config.write_text(
        f"strategy = \"sma_crossover\"\n"
        f"tickers = {json.dumps(list(case.tickers))}\n"
        f"data = {json.dumps(str(data))}\n"
        f"out = {json.dumps(str(out))}\n"
        f"\n[broker]\n"
        f"starting_cash = {case.starting_cash!r}\n"
        f"commission_rate = {case.commission_rate!r}\n"
        f"slippage_rate = {case.slippage_rate!r}\n"
        f"\n[params]\n"
        f"fast = {case.fast}\n"
        f"slow = {case.slow}\n"
    )
    done = subprocess.run([str(ENGINE), "--config", str(config)], capture_output=True, text=True)
    if done.returncode != 0:
        raise RuntimeError(f"engine failed: {done.stderr.strip()}")


def main() -> None:
    args = parse_args()
    print("building the engine (release)...")
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)

    rows = []  # (case name, library, ok, report lines)
    started = time.perf_counter()
    groups = args.portfolios or [(ticker,) for ticker in args.tickers]
    for group in groups:
        data = {ticker: load_bars(args.data, ticker) for ticker in group}
        for fast, slow in args.pairs:
            for cost_name in args.cases:
                commission, slippage = COST_CASES[cost_name]
                case = Case(group, fast, slow, args.starting_cash, commission, slippage)
                name = f"{'+'.join(group)}_{fast}-{slow}_{cost_name}"
                folder = args.out / name
                run_engine(case, args.data, folder / "rust")

                case_ok = True
                status = []
                for lib, module in LIBRARIES.items():
                    if slippage and not module.SUPPORTS_SLIPPAGE:
                        continue
                    if len(group) > 1 and not module.MULTI_TICKER:
                        continue
                    try:
                        fills, equity = module.run(data, case)
                        write_results(folder / lib, fills, equity, quiet=True)
                        ok, lines = compare_folders(folder / "rust", folder / lib)
                    except Exception as e:  # report and keep going
                        ok, lines = False, [f"error: {type(e).__name__}: {e}"]
                    rows.append((name, lib, ok, lines))
                    case_ok &= ok
                    status.append(f"{lib} {'ok' if ok else 'FAIL'}")

                n_trades = sum(1 for _ in open(folder / "rust" / "trades.csv")) - 1
                print(f"{name:<32} {max(n_trades, 0):>4} trades  " + "  ".join(status))
                if case_ok and not args.keep:
                    shutil.rmtree(folder)

    print_summary(rows, time.perf_counter() - started, args.out)
    sys.exit(0 if all(ok for _, _, ok, _ in rows) else 1)


def print_summary(rows, seconds: float, out: Path) -> None:
    print(f"\nSummary ({seconds:.0f}s)")
    for lib in LIBRARIES:
        results = [ok for _, l, ok, _ in rows if l == lib]
        if results:
            print(f"  {lib:<15} {sum(results)}/{len(results)} cases match")
    failures = [(name, lib, lines) for name, lib, ok, lines in rows if not ok]
    if not failures:
        print("  every case matches")
        return
    print(f"\nFailures (folders kept in {out}):")
    for name, lib, lines in failures:
        print(f"- {name} / {lib}")
        for line in lines:
            print(f"    {line}")


if __name__ == "__main__":
    main()
