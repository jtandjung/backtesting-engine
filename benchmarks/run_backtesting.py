# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["backtesting==0.6.6", "pandas"]
# ///
"""SMA crossover in backtesting.py, written in the Rust engine's output format.

Usage: uv run benchmarks/run_backtesting.py --tickers AAPL [--commission-rate 0.001 ...] sma --fast 50 --slow 100

Settings that make it match the engine:
- trade_on_close=False (default): orders placed in next() fill at the next bar's open.
- self.buy() with the default size uses all available cash, rounded down to whole shares.
- self.position.close() sells everything.
- finalize_trades=False: a position still open at the end stays open (it is not
  sold at the last close), like the engine.
Known difference: backtesting.py's `spread` raises the price when a position is
opened (price * (1 + spread)) but closes it at the unadjusted price, so it charges
one side per round trip. The engine slips both buys and sells, so slippage is not
compared here.
"""

import os
import warnings

os.environ.setdefault("TQDM_DISABLE", "1")  # no progress bar

import numpy as np
import pandas as pd
from backtesting import Backtest, Strategy

from common import Case, Fill, cross_signal, run_cli


def sma(values: np.ndarray, period: int) -> np.ndarray:
    return pd.Series(values).rolling(period).mean().to_numpy()


def make_strategy(fast: int, slow: int) -> type[Strategy]:
    class SmaCross(Strategy):
        def init(self):
            self.fast_sma = self.I(sma, self.data.Close, fast)
            self.slow_sma = self.I(sma, self.data.Close, slow)

        def next(self):
            if len(self.fast_sma) < 2:
                return
            signal = cross_signal(self.fast_sma[-2], self.slow_sma[-2],
                                  self.fast_sma[-1], self.slow_sma[-1])
            if signal == 1:
                self.buy()
            elif signal == -1 and self.position:
                self.position.close()

    return SmaCross


MULTI_TICKER = False
SUPPORTS_SLIPPAGE = False
SLIPPAGE_NOTE = "backtesting.py's spread only slips entries, not exits"


def run(data: dict[str, pd.DataFrame], case: Case) -> tuple[list[Fill], pd.Series]:
    bars = data[case.ticker]
    data = bars.rename(columns=str.capitalize)
    data.index = data.index.tz_localize(None)  # backtesting.py wants naive timestamps

    bt = Backtest(
        data,
        make_strategy(case.fast, case.slow),
        cash=case.starting_cash,
        commission=case.commission_rate,
        trade_on_close=False,
        exclusive_orders=False,
        finalize_trades=False,
    )
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        stats = bt.run()

    rate = case.commission_rate
    fills: list[Fill] = []
    for t in stats._trades.itertuples():
        shares = int(t.Size)
        fills.append(Fill(t.EntryTime, case.ticker, "Buy", shares, t.EntryPrice,
                          shares * t.EntryPrice * rate))
        fills.append(Fill(t.ExitTime, case.ticker, "Sell", shares, t.ExitPrice,
                          shares * t.ExitPrice * rate))
    for t in stats._strategy.trades:  # still open at the end
        shares = int(t.size)
        fills.append(Fill(t.entry_time, case.ticker, "Buy", shares, t.entry_price,
                          shares * t.entry_price * rate))

    return fills, stats._equity_curve["Equity"]


if __name__ == "__main__":
    run_cli("backtesting_py", run, SUPPORTS_SLIPPAGE, SLIPPAGE_NOTE)
