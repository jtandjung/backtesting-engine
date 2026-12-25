# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["vectorbt==1.2.2", "pandas"]
# ///
"""SMA crossover in vectorbt, written in the Rust engine's output format.

Usage: uv run benchmarks/run_vectorbt.py [--ticker AAPL --fast 50 --slow 100 ...]

Settings that make it match the engine:
- from_signals fills on the same bar as the signal, so signals are shifted one bar
  later and price=open: a signal on bar t's close fills at bar t+1's open.
- size=inf with size_granularity=1: all cash, whole shares (fees included in sizing).
- slippage: buy at open * (1 + s), sell at open * (1 - s); fees = rate * order value.
- accumulate=False (default): a Buy while already long is ignored. The engine would
  top up with leftover cash, which with all-in sizing is almost always 0 shares.
"""

import numpy as np
import vectorbt as vbt

from common import Fill, crossover_signals, load_bars, parse_args, write_results


def main() -> None:
    args = parse_args("vectorbt")
    bars = load_bars(args.data, args.ticker)
    close = bars["close"]

    fast = vbt.MA.run(close, args.fast).ma
    slow = vbt.MA.run(close, args.slow).ma
    signal = crossover_signals(fast, slow)

    entries = (signal == 1).shift(1, fill_value=False)
    exits = (signal == -1).shift(1, fill_value=False)

    pf = vbt.Portfolio.from_signals(
        close=close,
        entries=entries,
        exits=exits,
        price=bars["open"],
        size=np.inf,
        size_granularity=1,
        init_cash=args.cash,
        fees=args.commission,
        slippage=args.slippage,
        freq="1D",
    )

    fills = [
        Fill(o.Timestamp, args.ticker, o.Side, int(round(o.Size)), o.Price, o.Fees)
        for o in pf.orders.records_readable.itertuples()
    ]
    write_results(args.out, fills, pf.value())


if __name__ == "__main__":
    main()
