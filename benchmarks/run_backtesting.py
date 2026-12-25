# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["backtesting==0.6.6", "pandas"]
# ///
"""SMA crossover in backtesting.py, written in the Rust engine's output format.

Usage: uv run benchmarks/run_backtesting.py [--ticker AAPL --fast 50 --slow 100 ...]

Settings that make it match the engine:
- trade_on_close=False (default): orders placed in next() fill at the next bar's open.
- self.buy() with the default size uses all available cash, rounded down to whole shares.
- self.position.close() sells everything.
- finalize_trades=False: a position still open at the end stays open (it is not
  sold at the last close), like the engine.
Known difference: backtesting.py has no percentage slippage. Its `spread` is
charged differently, so only commission is compared exactly.
"""

import warnings

import numpy as np
import pandas as pd
from backtesting import Backtest, Strategy

from common import Fill, crossover_signals, load_bars, parse_args, write_results


def sma(values: np.ndarray, period: int) -> np.ndarray:
    return pd.Series(values).rolling(period).mean().to_numpy()


def make_strategy(fast: int, slow: int) -> type[Strategy]:
    class SmaCross(Strategy):
        def init(self):
            self.fast_sma = self.I(sma, self.data.Close, fast)
            self.slow_sma = self.I(sma, self.data.Close, slow)

        def next(self):
            fast_now = pd.Series(self.fast_sma[-2:])
            slow_now = pd.Series(self.slow_sma[-2:])
            if len(fast_now) < 2:
                return
            signal = crossover_signals(fast_now, slow_now).iloc[-1]
            if signal == 1:
                self.buy()
            elif signal == -1 and self.position:
                self.position.close()

    return SmaCross


def main() -> None:
    args = parse_args("backtesting_py")
    if args.slippage:
        raise SystemExit("backtesting.py has no percentage slippage; run with --slippage 0")

    bars = load_bars(args.data, args.ticker)
    data = bars.rename(columns=str.capitalize)
    data.index = data.index.tz_localize(None)  # backtesting.py wants naive timestamps

    bt = Backtest(
        data,
        make_strategy(args.fast, args.slow),
        cash=args.cash,
        commission=args.commission,
        trade_on_close=False,
        exclusive_orders=False,
        finalize_trades=False,
    )
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        stats = bt.run()

    fills: list[Fill] = []
    for t in stats._trades.itertuples():
        shares = int(t.Size)
        fills.append(Fill(t.EntryTime, args.ticker, "Buy", shares, t.EntryPrice,
                          shares * t.EntryPrice * args.commission))
        fills.append(Fill(t.ExitTime, args.ticker, "Sell", shares, t.ExitPrice,
                          shares * t.ExitPrice * args.commission))
    for t in stats._strategy.trades:  # still open at the end
        fills.append(Fill(t.entry_time, args.ticker, "Buy", int(t.size), t.entry_price,
                          int(t.size) * t.entry_price * args.commission))

    equity = stats._equity_curve["Equity"]
    write_results(args.out, fills, equity)


if __name__ == "__main__":
    main()
