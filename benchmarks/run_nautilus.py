# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["nautilus_trader==1.231.0", "pandas"]
# ///
"""SMA crossover in NautilusTrader, written in the Rust engine's output format.
Supports several tickers sharing one cash pool (equal weights).

Usage: uv run benchmarks/run_nautilus.py --tickers AAPL,MSFT [--commission-rate 0.001 ...] sma --fast 50 --slow 100

How it is made to match the engine:
- Fill timing: Nautilus processes a bar's open, high, low and close at one timestamp,
  so a market order sent from on_bar fills at that bar's close (or, with latency, at
  the next bar's close). Instead each daily bar is fed as two trade ticks: the open
  at the bar's timestamp and the close 6.5 hours later. Signals come from the close
  ticks; orders are sent after the next open ticks, so they fill at exactly the open.
- Order processing: a timer 1 ns after each open timestamp fires once every ticker's
  open has arrived. Orders for tickers with a bar then are processed sells first,
  otherwise oldest signal first and then by ticker name (the engine's BTreeMap
  order); orders for tickers without a bar wait.
  Fills arrive just after submission, so orders go one at a time: each is sized from
  the cash left by the previous fill.
- Sizing (closed-trade equity, as in the engine's broker): base = cash + cost of open
  positions (cost includes commission), updated by realized P&L after each sell.
  Buy budget = weight * base - cost already held, capped at cash;
  shares = floor(budget / (open * (1 + commission))). Sells sell everything.
- Equity: a timer 1 ns after each close timestamp records cash + shares * last close
  for every held ticker (the last known close if it had no bar that day).
- Precision: the instrument and currency use 16 decimals, because the default test
  equity rounds prices to cents and USD rounds cash to cents.
Known difference: Nautilus's built-in fill models slip by whole ticks, not by a
percentage, so run with --slippage-rate 0. (A custom FillModel could place the
simulated liquidity at open * (1 +/- rate); not done yet.)
"""

from __future__ import annotations

import math
import warnings
from decimal import Decimal

import pandas as pd
from nautilus_trader.backtest.engine import BacktestEngine, BacktestEngineConfig
from nautilus_trader.config import LoggingConfig, StrategyConfig
from nautilus_trader.indicators import SimpleMovingAverage
from nautilus_trader.model.currencies import Currency
from nautilus_trader.model.data import TradeTick
from nautilus_trader.model.enums import (
    AccountType,
    AggressorSide,
    CurrencyType,
    OmsType,
    OrderSide,
)
from nautilus_trader.model.identifiers import InstrumentId, Symbol, TradeId, Venue
from nautilus_trader.model.instruments import Equity
from nautilus_trader.model.objects import FIXED_PRECISION, Money, Price, Quantity
from nautilus_trader.trading.strategy import Strategy

from common import Case, Fill, cross_signal, run_cli

PRECISION = FIXED_PRECISION
CLOSE_OFFSET_NS = pd.Timedelta(hours=6, minutes=30).value  # open tick at ts, close tick 6.5h later
CASH = Currency("USDX", PRECISION, 0, "US dollar, high precision", CurrencyType.FIAT)
VENUE = Venue("XNAS")

MULTI_TICKER = True
SUPPORTS_SLIPPAGE = False
SLIPPAGE_NOTE = "Nautilus's built-in fill models slip by whole ticks, not a percentage"


class SmaCrossConfig(StrategyConfig, frozen=True):
    tickers: tuple[str, ...]
    fast: int
    slow: int
    weight: float
    commission: float


class SmaCross(Strategy):
    def __init__(self, config: SmaCrossConfig) -> None:
        super().__init__(config)
        self.ids = {t: InstrumentId(Symbol(t), VENUE) for t in config.tickers}
        self.fast_sma = {t: SimpleMovingAverage(config.fast) for t in config.tickers}
        self.slow_sma = {t: SimpleMovingAverage(config.slow) for t in config.tickers}
        self.prev: dict[str, tuple[float, float]] = {}
        self.last_close: dict[str, float] = {}
        self.cost: dict[str, float] = {}  # cost of each open position, incl. commission
        # ticker -> (signal, (signal ts, ticker)). Orders go in that order, like the engine:
        # older waiting orders first, then tickers in name order (its BTreeMap order).
        self.pending: dict[str, tuple[int, tuple[int, str]]] = {}
        self.open_ts: int | None = None
        self.close_ts: int | None = None
        self.opens_now: dict[str, float] = {}  # ticker -> open, at the current open timestamp
        self.queue: list[tuple[str, int, float]] = []  # orders still to process this morning
        self.base = 0.0
        self.equity: list[tuple[int, float]] = []  # (bar ts in ns, equity)
        self.fills: list[Fill] = []  # in the order they happened

    def on_start(self) -> None:
        for instrument_id in self.ids.values():
            self.subscribe_trade_ticks(instrument_id)

    # ---- data ----

    def on_trade_tick(self, tick: TradeTick) -> None:
        ticker = tick.instrument_id.symbol.value
        ts = tick.ts_event
        price = tick.price.as_double()
        is_open = int(tick.trade_id.value.rsplit("-", 1)[1]) % 2 == 0
        if is_open:
            if ts != self.open_ts:
                self.open_ts, self.opens_now = ts, {}
                self.clock.set_time_alert_ns(f"open-{ts}", ts + 1, self.on_opens_done)
            self.opens_now[ticker] = price
        else:
            if ts != self.close_ts:
                self.close_ts = ts
                self.clock.set_time_alert_ns(f"close-{ts}", ts + 1, self.on_closes_done)
            self.on_close(ticker, price)

    def on_close(self, ticker: str, close: float) -> None:
        self.last_close[ticker] = close
        fast, slow = self.fast_sma[ticker], self.slow_sma[ticker]
        fast.update_raw(close)
        slow.update_raw(close)
        if not slow.initialized:
            return
        now = (fast.value, slow.value)
        if ticker in self.prev:
            signal = cross_signal(*self.prev[ticker], *now)
            if signal:
                self.pending[ticker] = (signal, (self.close_ts, ticker))
        self.prev[ticker] = now

    def on_closes_done(self, event) -> None:
        self.record_equity(event.ts_event - 1 - CLOSE_OFFSET_NS)

    def record_equity(self, day: int) -> None:
        value = self.cash() + sum(
            self.shares_held(t) * self.last_close[t] for t in self.cost
        )
        self.equity.append((day, value))

    # ---- orders ----

    def on_opens_done(self, event) -> None:
        today = [(t, *self.pending.pop(t)) for t in list(self.pending) if t in self.opens_now]
        today.sort(key=lambda order: (order[1] != -1, order[2]))  # sells first, then signal order
        self.queue = [(ticker, signal, self.opens_now[ticker]) for ticker, signal, _ in today]
        self.base = self.cash() + sum(self.cost.values())
        self.next_order()

    def next_order(self) -> None:
        """Submit the next order that trades anything; the rest wait for its fill."""
        while self.queue:
            ticker, signal, open_price = self.queue.pop(0)
            if signal == -1:
                held = self.shares_held(ticker)
                if held > 0:
                    self.submit(ticker, OrderSide.SELL, held)
                    return
            else:
                budget = self.config.weight * self.base - self.cost.get(ticker, 0.0)
                budget = min(max(budget, 0.0), self.cash())
                shares = math.floor(budget / (open_price * (1.0 + self.config.commission)))
                if shares > 0:
                    self.submit(ticker, OrderSide.BUY, shares)
                    return

    def on_order_filled(self, event) -> None:
        ticker = event.instrument_id.symbol.value
        value = event.last_qty.as_double() * event.last_px.as_double()
        commission = event.commission.as_double()
        self.fills.append(Fill(
            ts=pd.Timestamp(self.open_ts, unit="ns", tz="UTC"),  # fills happen on this open
            ticker=ticker,
            side="Buy" if event.order_side == OrderSide.BUY else "Sell",
            shares=int(event.last_qty.as_double()),
            price_per_share=event.last_px.as_double(),
            commission=commission,
        ))
        if event.order_side == OrderSide.BUY:
            self.cost[ticker] = self.cost.get(ticker, 0.0) + value + commission
        else:
            cost_removed = self.cost.pop(ticker)  # sells always sell the whole position
            self.base += value - commission - cost_removed
        self.next_order()

    def on_order_rejected(self, event) -> None:
        raise RuntimeError(f"order rejected: {event.reason}")

    def submit(self, ticker: str, side: OrderSide, shares: int) -> None:
        order = self.order_factory.market(self.ids[ticker], side, Quantity.from_int(shares))
        self.submit_order(order)

    def cash(self) -> float:
        return self.portfolio.account(VENUE).balance_total(CASH).as_double()

    def shares_held(self, ticker: str) -> int:
        return int(self.portfolio.net_position(self.ids[ticker]))


def make_instrument(ticker: str, commission: float) -> Equity:
    return Equity(
        instrument_id=InstrumentId(Symbol(ticker), VENUE),
        raw_symbol=Symbol(ticker),
        currency=CASH,
        price_precision=PRECISION,
        price_increment=Price(10.0**-PRECISION, PRECISION),
        lot_size=Quantity.from_int(1),
        ts_event=0,
        ts_init=0,
        maker_fee=Decimal(str(commission)),
        taker_fee=Decimal(str(commission)),
    )


def make_ticks(bars: pd.DataFrame, instrument: Equity) -> list[TradeTick]:
    ticks = []
    ticker = instrument.id.symbol.value
    for i, (ts, bar) in enumerate(zip(bars.index, bars.itertuples())):
        for k, (ns, price) in enumerate([(ts.value, bar.open),
                                         (ts.value + CLOSE_OFFSET_NS, bar.close)]):
            ticks.append(TradeTick(
                instrument.id,
                Price(price, PRECISION),
                Quantity.from_int(1_000_000_000),  # plenty of size: never a partial fill
                AggressorSide.NO_AGGRESSOR,
                TradeId(f"{ticker}-{2 * i + k}"),  # even = open, odd = close
                ns,
                ns,
            ))
    return ticks


def run(data: dict[str, pd.DataFrame], case: Case) -> tuple[list[Fill], pd.Series]:
    engine = BacktestEngine(BacktestEngineConfig(logging=LoggingConfig(log_level="ERROR")))
    engine.add_venue(
        VENUE,
        oms_type=OmsType.NETTING,
        account_type=AccountType.CASH,
        base_currency=CASH,
        starting_balances=[Money(case.starting_cash, CASH)],
    )
    for ticker in case.tickers:
        instrument = make_instrument(ticker, case.commission_rate)
        engine.add_instrument(instrument)
        engine.add_data(make_ticks(data[ticker], instrument))

    strategy = SmaCross(SmaCrossConfig(
        tickers=tuple(case.tickers), fast=case.fast, slow=case.slow,
        weight=case.weight, commission=case.commission_rate,
    ))
    engine.add_strategy(strategy)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")  # pandas deprecation warnings from inside Nautilus
        engine.run()
    # The engine stops at the last tick, so the timer after the last close never fires.
    strategy.record_equity(strategy.close_ts - CLOSE_OFFSET_NS)

    fills = strategy.fills
    equity = pd.Series({pd.Timestamp(ns, unit="ns", tz="UTC"): v for ns, v in strategy.equity})
    engine.dispose()
    return fills, equity


if __name__ == "__main__":
    run_cli("nautilus", run, SUPPORTS_SLIPPAGE, SLIPPAGE_NOTE, multi_ticker=True)
