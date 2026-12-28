# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["vectorbt==1.2.2", "pandas"]
# ///
"""SMA crossover in vectorbt, written in the Rust engine's output format.

Usage: uv run benchmarks/run_vectorbt.py --tickers AAPL [--commission-rate 0.001 ...] sma --fast 50 --slow 100

Settings that make it match the engine:
- from_signals fills on the same bar as the signal, so signals are shifted one bar
  later and price=open: a signal on bar t's close fills at bar t+1's open.
- size=inf with size_granularity=1: all cash, whole shares (fees included in sizing).
- slippage: buy at open * (1 + s), sell at open * (1 - s); fees = rate * order value.
- accumulate=False (default): a Buy while already long is ignored. The engine would
  top up with leftover cash, which with all-in sizing is almost always 0 shares.
"""

import numpy as np
import pandas as pd
import vectorbt as vbt

from common import Case, Fill, crossover_signals, run_cli


MULTI_TICKER = False
SUPPORTS_SLIPPAGE = True


def run(data: dict[str, pd.DataFrame], case: Case) -> tuple[list[Fill], pd.Series]:
    bars = data[case.ticker]
    close = bars["close"]
    fast = vbt.MA.run(close, case.fast).ma
    slow = vbt.MA.run(close, case.slow).ma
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
        init_cash=case.starting_cash,
        fees=case.commission_rate,
        slippage=case.slippage_rate,
        freq="1D",
    )

    fills = [
        Fill(o.Timestamp, case.ticker, o.Side, int(round(o.Size)), o.Price, o.Fees)
        for o in pf.orders.records_readable.itertuples()
    ]
    return fills, pf.value()


if __name__ == "__main__":
    run_cli("vectorbt", run, SUPPORTS_SLIPPAGE)
