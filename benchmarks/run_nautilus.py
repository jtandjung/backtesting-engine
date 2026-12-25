# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["nautilus_trader==1.231.0", "pandas"]
# ///
"""SMA crossover in NautilusTrader, written in the Rust engine's output format.

Usage: uv run benchmarks/run_nautilus.py [--ticker AAPL --fast 50 --slow 100 ...]

How it is made to match the engine:
- Fill timing: Nautilus processes a bar's open, high, low and close at one timestamp,
  so a market order sent from on_bar fills at that bar's close (or, with latency, at
  the next bar's close). Instead each daily bar is fed as two trade ticks: the open
  at the bar's timestamp and the close 6.5 hours later. The strategy updates its SMAs
  and decides on the close tick, then submits on the next open tick, so the order
  fills at exactly that open.
- Precision: the instrument and currency use 16 decimals, because the default test
  equity rounds prices to cents and USD rounds cash to cents.
- Sizing: on the open tick, shares = floor(cash / (open * (1 + commission))), the
  engine's formula. Commission = instrument taker fee (rate * order value).
Known difference: Nautilus has no percentage slippage (its fill model slips by whole
ticks), so run with --slippage 0.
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

from common import Fill, crossover_signals, load_bars, parse_args, write_results

PRECISION = FIXED_PRECISION
CLOSE_OFFSET = pd.Timedelta(hours=6, minutes=30)  # open tick at ts, close tick at ts + 6.5h
CASH = Currency("USDX", PRECISION, 0, "US dollar, high precision", CurrencyType.FIAT)
VENUE = Venue("XNAS")


class SmaCrossConfig(StrategyConfig, frozen=True):
    instrument_id: InstrumentId
    fast: int
    slow: int
    commission: float


class SmaCross(Strategy):
    def __init__(self, config: SmaCrossConfig) -> None:
        super().__init__(config)
        self.fast_sma = SimpleMovingAverage(config.fast)
        self.slow_sma = SimpleMovingAverage(config.slow)
        self.prev: tuple[float, float] | None = None
        self.pending: int = 0  # signal from the last close: +1 Buy, -1 Sell
        self.equity: list[tuple[pd.Timestamp, float]] = []

    def on_start(self) -> None:
        self.subscribe_trade_ticks(self.config.instrument_id)

    def on_trade_tick(self, tick: TradeTick) -> None:
        ts = pd.Timestamp(tick.ts_event, unit="ns", tz="UTC")
        price = tick.price.as_double()
        if int(tick.trade_id.value) % 2 == 0:
            self.on_open(price)
        else:
            self.on_close(ts - CLOSE_OFFSET, price)

    def on_open(self, open_price: float) -> None:
        signal, self.pending = self.pending, 0
        held = self.shares_held()
        if signal == 1:
            cash = self.cash()
            shares = math.floor(cash / (open_price * (1.0 + self.config.commission)))
            if shares > 0:
                self.market(OrderSide.BUY, shares)
        elif signal == -1 and held > 0:
            self.market(OrderSide.SELL, held)

    def on_close(self, day: pd.Timestamp, close: float) -> None:
        self.fast_sma.update_raw(close)
        self.slow_sma.update_raw(close)
        self.equity.append((day, self.cash() + self.shares_held() * close))

        if not self.slow_sma.initialized:
            return
        now = (self.fast_sma.value, self.slow_sma.value)
        if self.prev is not None:
            fast = pd.Series([self.prev[0], now[0]])
            slow = pd.Series([self.prev[1], now[1]])
            self.pending = int(crossover_signals(fast, slow).iloc[-1])
        self.prev = now

    def market(self, side: OrderSide, shares: int) -> None:
        order = self.order_factory.market(self.config.instrument_id, side, Quantity.from_int(shares))
        self.submit_order(order)

    def cash(self) -> float:
        return self.portfolio.account(VENUE).balance_total(CASH).as_double()

    def shares_held(self) -> int:
        position = self.portfolio.net_position(self.config.instrument_id)
        return int(position)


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
    for i, (ts, bar) in enumerate(zip(bars.index, bars.itertuples())):
        for k, (when, price) in enumerate([(ts, bar.open), (ts + CLOSE_OFFSET, bar.close)]):
            ns = when.value
            ticks.append(TradeTick(
                instrument.id,
                Price(price, PRECISION),
                Quantity.from_int(1_000_000_000),  # plenty of size: never a partial fill
                AggressorSide.NO_AGGRESSOR,
                TradeId(str(2 * i + k)),  # even = open, odd = close
                ns,
                ns,
            ))
    return ticks


def main() -> None:
    args = parse_args("nautilus")
    if args.slippage:
        raise SystemExit("Nautilus has no percentage slippage; run with --slippage 0")

    bars = load_bars(args.data, args.ticker)
    instrument = make_instrument(args.ticker, args.commission)

    engine = BacktestEngine(BacktestEngineConfig(logging=LoggingConfig(log_level="ERROR")))
    engine.add_venue(
        VENUE,
        oms_type=OmsType.NETTING,
        account_type=AccountType.CASH,
        base_currency=CASH,
        starting_balances=[Money(args.cash, CASH)],
    )
    engine.add_instrument(instrument)
    engine.add_data(make_ticks(bars, instrument))

    strategy = SmaCross(SmaCrossConfig(
        instrument_id=instrument.id, fast=args.fast, slow=args.slow, commission=args.commission,
    ))
    engine.add_strategy(strategy)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")  # pandas deprecation warnings from inside Nautilus
        engine.run()

    fills = []
    for _, row in engine.trader.generate_fills_report().iterrows():
        fills.append(Fill(
            ts=pd.Timestamp(row["ts_event"]),
            ticker=args.ticker,
            side="Buy" if row["order_side"] == "BUY" else "Sell",
            shares=int(float(row["last_qty"])),
            price_per_share=float(row["last_px"]),
            commission=float(str(row["commission"]).split()[0]),
        ))
    equity = pd.Series(dict(strategy.equity))
    engine.dispose()
    write_results(args.out, fills, equity)


if __name__ == "__main__":
    main()
