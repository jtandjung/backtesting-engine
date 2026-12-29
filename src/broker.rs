//! Cash, position, sizing, commissions/slippage, and next-bar fills.
//!
//! The "decide on bar t, fill at bar t+1's open" rule lives here and in
//! engine.rs only.
use std::collections::{BTreeMap, VecDeque};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::data::Bar;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BrokerConfig {
    pub starting_cash: f64,
    pub commission_rate: f64,
    pub slippage_rate: f64,
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            starting_cash: 10000.0,
            commission_rate: 0.0,
            slippage_rate: 0.0,
        }
    }
}

#[derive(Default)]
struct Position {
    shares: u32,
    cost: f64,
}

struct Order {
    ticker: String,
    limit_price: Option<f64>, // None = market order
    amount: f64, // buy: target fraction of closed-trade equity; sell: fraction of shares held
    side: Side,
    age: u32,
    max_age: u32,
}

impl Order {
    fn new(
        ticker: String,
        limit_price: Option<f64>,
        amount: f64,
        side: Side,
        max_age: u32,
    ) -> Self {
        assert!(
            limit_price.is_none_or(|price| price > 0.0),
            "price cannot be negative or 0"
        );
        assert!(max_age > 0, "order lifetime cannot be 0");
        assert!(amount > 0.0 && amount <= 1.0, "order weight out of bounds");
        Self {
            ticker,
            limit_price,
            amount,
            side,
            age: 0,
            max_age,
        }
    }

    fn fills_at(&self, price: f64) -> bool {
        self.limit_price.is_none_or(|limit| match self.side {
            Side::Buy => price <= limit,
            Side::Sell => price >= limit,
        })
    }

    fn keep_waiting(&mut self) -> bool {
        self.age += 1;
        self.age < self.max_age
    }
}

#[derive(Serialize)]
pub struct Trade {
    #[serde(with = "chrono::serde::ts_seconds")]
    pub ts: DateTime<Utc>,
    pub ticker: String,
    pub side: Side,
    pub shares: u32,
    pub price_per_share: f64,
    pub commission: f64,
}

pub struct Broker {
    current_cash: f64,
    commission_rate: f64,
    slippage_rate: f64,
    pending_orders: VecDeque<Order>,
    positions: BTreeMap<String, Position>,
    last_prices: BTreeMap<String, f64>,
    trades: Vec<Trade>,
}

impl Broker {
    pub fn new(config: BrokerConfig) -> Self {
        assert!(
            config.starting_cash > 0.0,
            "starting cash cannot be negative or 0"
        );
        assert!(
            config.commission_rate >= 0.0 && config.commission_rate < 1.0,
            "commission rate out of bounds"
        );
        assert!(
            config.slippage_rate >= 0.0 && config.slippage_rate < 1.0,
            "slippage rate out of bounds"
        );
        Self {
            current_cash: config.starting_cash,
            commission_rate: config.commission_rate,
            slippage_rate: config.slippage_rate,
            pending_orders: VecDeque::new(),
            positions: BTreeMap::new(),
            last_prices: BTreeMap::new(),
            trades: Vec::new(),
        }
    }

    pub fn update_prices(&mut self, bars: &BTreeMap<String, Bar>) {
        for (ticker, bar) in bars {
            if let Some(price) = self.last_prices.get_mut(ticker) {
                *price = bar.close;
            } else {
                self.last_prices.insert(ticker.clone(), bar.close);
            }
        }
    }

    pub fn check_position(&self, ticker: &str) -> (u32, f64) {
        let Some(position) = self.positions.get(ticker) else {
            return (0, 0.0);
        };
        let shares = position.shares;
        let price = self
            .last_prices
            .get(ticker)
            .expect("Held ticker has no previous known price");
        (shares, f64::from(shares) * price)
    }

    pub fn check_balance(&self) -> f64 {
        let mut total = self.current_cash;
        for (ticker, position) in &self.positions {
            total += f64::from(position.shares)
                * self
                    .last_prices
                    .get(ticker)
                    .expect("Held ticker has no previous known price");
        }
        total
    }

    pub fn check_cash(&self) -> f64 {
        self.current_cash
    }

    pub fn submit_order(
        &mut self,
        ticker: String,
        limit_price: Option<f64>,
        amount: f64,
        side: Side,
        max_age: u32,
    ) {
        let order = Order::new(ticker, limit_price, amount, side, max_age);
        self.pending_orders.push_back(order);
    }

    pub fn into_trades(self) -> Vec<Trade> {
        self.trades
    }

    pub fn fill_pending(&mut self, bars: &BTreeMap<String, Bar>) {
        self.pending_orders
            .make_contiguous()
            .sort_by_key(|order| matches!(order.side, Side::Buy));

        let total_cost: f64 = self.positions.values().map(|position| position.cost).sum();
        let mut base = self.current_cash + total_cost;
        let mut waiting: VecDeque<Order> = VecDeque::new();

        while let Some(mut current_order) = self.pending_orders.pop_front() {
            let Some(bar) = bars.get(&current_order.ticker) else {
                waiting.push_back(current_order);
                continue;
            };
            if !current_order.fills_at(bar.open) {
                if current_order.keep_waiting() {
                    waiting.push_back(current_order);
                }
                continue;
            }
            let open_price = bar.open;

            match current_order.side {
                Side::Buy => {
                    let held_cost = self
                        .positions
                        .get(&current_order.ticker)
                        .map_or(0.0, |position| position.cost);

                    let budget = (current_order.amount * base - held_cost)
                        .max(0.0)
                        .min(self.current_cash);

                    let (bought_shares, price_per_share, cost, commission) =
                        size_buy(open_price, budget, self.commission_rate, self.slippage_rate);

                    if bought_shares == 0 {
                        continue;
                    }

                    let position = self
                        .positions
                        .entry(current_order.ticker.clone())
                        .or_default();
                    position.shares += bought_shares;
                    position.cost += cost + commission;

                    self.current_cash -= cost + commission;
                    self.trades.push(Trade {
                        ts: bar.ts,
                        ticker: current_order.ticker.clone(),
                        side: current_order.side,
                        shares: bought_shares,
                        price_per_share,
                        commission,
                    });
                }

                Side::Sell => {
                    let Some(position) = self.positions.get_mut(&current_order.ticker) else {
                        continue;
                    };
                    let held = position.shares;

                    let shares = (current_order.amount * f64::from(held)).floor() as u32;
                    if shares == 0 {
                        continue;
                    }

                    let (price_per_share, gain, commission) =
                        size_sell(open_price, shares, self.commission_rate, self.slippage_rate);
                    let cost_removed =
                        position.cost / f64::from(position.shares) * f64::from(shares);

                    if shares == held {
                        self.positions.remove(&current_order.ticker);
                    } else {
                        position.cost -= cost_removed;
                        position.shares -= shares;
                    }

                    self.current_cash += gain - commission;
                    base += gain - commission - cost_removed;
                    self.trades.push(Trade {
                        ts: bar.ts,
                        ticker: current_order.ticker.clone(),
                        side: current_order.side,
                        shares,
                        price_per_share,
                        commission,
                    });
                }
            }
        }
        self.pending_orders = waiting;
    }
}

fn size_buy(
    price: f64,
    cash: f64,
    commission_rate: f64,
    slippage_rate: f64,
) -> (u32, f64, f64, f64) {
    let adj_price = price * (1.0 + slippage_rate);
    let whole_shares = (cash / (adj_price * (1.0 + commission_rate))).floor() as u32;
    let cost = f64::from(whole_shares) * adj_price;
    let commission = cost * commission_rate;
    (whole_shares, adj_price, cost, commission)
}

fn size_sell(price: f64, shares: u32, commission_rate: f64, slippage_rate: f64) -> (f64, f64, f64) {
    let adj_price = price * (1.0 - slippage_rate);
    let gain = f64::from(shares) * adj_price;
    let commission = gain * commission_rate;
    (adj_price, gain, commission)
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;
    use chrono::DateTime;

    // Helpers
    /// A bar where only open and close matter. The timestamp is ignored by the broker.
    fn bar(open: f64, close: f64) -> Bar {
        Bar {
            ts: DateTime::UNIX_EPOCH,
            open,
            high: open.max(close),
            low: open.min(close),
            close,
            volume: 1000.0,
        }
    }

    /// One bar per ticker, with open == close.
    fn bars(prices: &[(&str, f64)]) -> BTreeMap<String, Bar> {
        prices
            .iter()
            .map(|&(ticker, price)| (ticker.to_string(), bar(price, price)))
            .collect()
    }

    fn broker_with(cash: f64, commission_rate: f64, slippage_rate: f64) -> Broker {
        Broker::new(BrokerConfig {
            starting_cash: cash,
            commission_rate,
            slippage_rate,
        })
    }

    fn broker(cash: f64) -> Broker {
        broker_with(cash, 0.0, 0.0)
    }

    fn shares(broker: &Broker, ticker: &str) -> u32 {
        broker
            .positions
            .get(ticker)
            .map_or(0, |position| position.shares)
    }

    // ---- size_buy / size_sell ----
    // size_buy -> (shares, price per share, cost before commission, commission)
    // size_sell -> (price per share, proceeds before commission, commission)

    #[test]
    fn size_buy_no_costs() {
        let (shares, price, cost, commission) = size_buy(10.5, 1000.0, 0.0, 0.0);
        assert_eq!(shares, 95);
        assert_abs_diff_eq!(price, 10.5, epsilon = 1e-9);
        assert_abs_diff_eq!(cost, 997.5, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn size_buy_commission_reduces_shares() {
        // Ignoring commission would give 100 shares costing 1010 in total.
        let (shares, price, cost, commission) = size_buy(10.0, 1000.0, 0.01, 0.0);
        assert_eq!(shares, 99);
        assert_abs_diff_eq!(price, 10.0, epsilon = 1e-9);
        assert_abs_diff_eq!(cost, 990.0, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 9.9, epsilon = 1e-9);
    }

    #[test]
    fn size_buy_slippage_raises_price_per_share() {
        let (shares, price, cost, commission) = size_buy(10.0, 1000.0, 0.0, 0.01);
        assert_eq!(shares, 99);
        assert_abs_diff_eq!(price, 10.1, epsilon = 1e-9);
        assert_abs_diff_eq!(cost, 999.9, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn size_buy_both_costs() {
        // 10 * 1.01 * 1.01 = 10.201 per share all-in; 1000 / 10.201 = 98.03 -> 98 shares.
        let (shares, price, cost, commission) = size_buy(10.0, 1000.0, 0.01, 0.01);
        assert_eq!(shares, 98);
        assert_abs_diff_eq!(price, 10.1, epsilon = 1e-9);
        assert_abs_diff_eq!(cost, 989.8, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 9.898, epsilon = 1e-9);
        assert_abs_diff_eq!(cost + commission, 999.698, epsilon = 1e-9);
    }

    #[test]
    fn size_buy_never_exceeds_cash() {
        for cash in [1.0, 99.99, 1000.0, 12345.67] {
            let (_, _, cost, commission) = size_buy(10.0, cash, 0.01, 0.01);
            assert!(cost + commission <= cash + 1e-9, "cash {cash}");
        }
    }

    #[test]
    fn size_buy_cannot_afford_one_share() {
        let (shares, _, cost, commission) = size_buy(10.0, 9.99, 0.0, 0.0);
        assert_eq!(shares, 0);
        assert_abs_diff_eq!(cost, 0.0, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn size_sell_commission_reduces_net() {
        let (price, proceeds, commission) = size_sell(10.0, 100, 0.01, 0.0);
        assert_abs_diff_eq!(price, 10.0, epsilon = 1e-9);
        assert_abs_diff_eq!(proceeds, 1000.0, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 10.0, epsilon = 1e-9);
    }

    #[test]
    fn size_sell_slippage_lowers_price_per_share() {
        let (price, proceeds, commission) = size_sell(10.0, 100, 0.0, 0.01);
        assert_abs_diff_eq!(price, 9.9, epsilon = 1e-9);
        assert_abs_diff_eq!(proceeds, 990.0, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn size_sell_both_costs() {
        // 10 * 0.99 = 9.9 per share; commission 1% of 990; net 10 * 0.99 * 0.99 * 100.
        let (price, proceeds, commission) = size_sell(10.0, 100, 0.01, 0.01);
        assert_abs_diff_eq!(price, 9.9, epsilon = 1e-9);
        assert_abs_diff_eq!(proceeds, 990.0, epsilon = 1e-9);
        assert_abs_diff_eq!(commission, 9.9, epsilon = 1e-9);
        assert_abs_diff_eq!(proceeds - commission, 980.1, epsilon = 1e-9);
    }

    // ---- market orders ----

    #[test]
    fn buy_then_sell_round_trip() {
        // Same opens as the sma_crossover.csv fills: buy at 10.5, sell at 8.5.
        let mut broker = broker(1000.0);

        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.5)]));
        assert_eq!(shares(&broker, "A"), 95);
        assert_abs_diff_eq!(broker.current_cash, 2.5, epsilon = 1e-9);

        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 8.5)]));
        assert_eq!(shares(&broker, "A"), 0);
        assert!(!broker.positions.contains_key("A")); // full sell removes the entry
        assert_abs_diff_eq!(broker.current_cash, 810.0, epsilon = 1e-9);
    }

    #[test]
    fn two_buys_never_overspend() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 0.8, Side::Buy, 1);
        broker.submit_order("B".to_string(), None, 0.8, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0), ("B", 10.0)]));

        assert_eq!(shares(&broker, "A"), 80);
        assert_eq!(shares(&broker, "B"), 20); // capped at the 200 left
        assert_abs_diff_eq!(broker.current_cash, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn buys_share_cash_saved_before_first_buy() {
        // Two 0.5 buys should each get 500, not 500 then 250.
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 0.5, Side::Buy, 1);
        broker.submit_order("B".to_string(), None, 0.5, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0), ("B", 10.0)]));

        assert_eq!(shares(&broker, "A"), 50);
        assert_eq!(shares(&broker, "B"), 50);
        assert_abs_diff_eq!(broker.current_cash, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn sells_fill_before_buys() {
        // Fully invested in A, then switch to B on the same bar. The buy is
        // submitted first on purpose: the sort must still run the sell first.
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));
        assert_abs_diff_eq!(broker.current_cash, 0.0, epsilon = 1e-9);

        broker.submit_order("B".to_string(), None, 1.0, Side::Buy, 1);
        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 10.0), ("B", 20.0)]));

        assert_eq!(shares(&broker, "A"), 0);
        assert_eq!(shares(&broker, "B"), 50);
        assert_abs_diff_eq!(broker.current_cash, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn partial_sell_rounds_down() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.5)])); // 95 shares

        broker.submit_order("A".to_string(), None, 0.5, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        assert_eq!(shares(&broker, "A"), 48); // sold floor(47.5) = 47
        assert_abs_diff_eq!(broker.current_cash, 2.5 + 470.0, epsilon = 1e-9);
    }

    #[test]
    fn unaffordable_buy_does_not_block_later_orders() {
        // A can't afford one share; B, queued after it, must still fill.
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 0.5, Side::Buy, 1);
        broker.submit_order("B".to_string(), None, 0.5, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 2000.0), ("B", 10.0)]));

        assert_eq!(shares(&broker, "A"), 0);
        assert!(!broker.positions.contains_key("A")); // no empty entry
        assert_eq!(shares(&broker, "B"), 50);
        assert_abs_diff_eq!(broker.current_cash, 500.0, epsilon = 1e-9);
    }

    #[test]
    fn unaffordable_buy_does_not_drop_waiting_orders() {
        // C has no bar today, so it goes into `waiting` before A is processed.
        // Skipping A must not throw away what's already waiting.
        let mut broker = broker(1000.0);
        broker.submit_order("C".to_string(), None, 0.5, Side::Buy, 2);
        broker.submit_order("A".to_string(), None, 0.5, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 2000.0)]));

        assert_eq!(broker.pending_orders.len(), 1);
        broker.fill_pending(&bars(&[("C", 10.0)]));
        assert_eq!(shares(&broker, "C"), 50);
    }

    // ---- closed-trade equity sizing ----

    #[test]
    fn second_buy_sized_from_closed_trade_equity() {
        // Base = cash + cost of holdings = 6,000 + 4,000 = 10,000, so B gets
        // 0.6 * 10,000. Sizing from cash alone would give 0.6 * 6,000 = 360 shares.
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        broker.submit_order("B".to_string(), None, 0.6, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0), ("B", 10.0)]));

        assert_eq!(shares(&broker, "A"), 400);
        assert_eq!(shares(&broker, "B"), 600);
        assert_abs_diff_eq!(broker.current_cash, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn unrealized_gain_does_not_change_base() {
        // A doubles while held. B's target still uses 10,000, not 14,000.
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        broker.submit_order("B".to_string(), None, 0.5, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 20.0), ("B", 10.0)]));

        assert_eq!(shares(&broker, "B"), 500);
    }

    #[test]
    fn realized_gain_grows_base() {
        // Buy 400 A at 10 (cost 4,000), sell at 12 (+800). Base = 10,800.
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 12.0)]));
        assert_abs_diff_eq!(broker.current_cash, 10_800.0, epsilon = 1e-9);

        broker.submit_order("B".to_string(), None, 0.6, Side::Buy, 1);
        broker.fill_pending(&bars(&[("B", 10.0)]));
        assert_eq!(shares(&broker, "B"), 648); // 0.6 * 10,800 / 10
    }

    #[test]
    fn realized_loss_shrinks_base() {
        // Buy 400 A at 10 (cost 4,000), sell at 5 (-2,000). Base = 8,000.
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 5.0)]));

        broker.submit_order("B".to_string(), None, 0.6, Side::Buy, 1);
        broker.fill_pending(&bars(&[("B", 10.0)]));
        assert_eq!(shares(&broker, "B"), 480); // 0.6 * 8,000 / 10
    }

    #[test]
    fn sell_and_buy_same_bar_uses_realized_base() {
        // The sell fills first, so the buy on the same bar sees the new base.
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        broker.submit_order("B".to_string(), None, 0.6, Side::Buy, 1);
        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 12.0), ("B", 10.0)]));

        assert_eq!(shares(&broker, "A"), 0);
        assert_eq!(shares(&broker, "B"), 648);
    }

    #[test]
    fn buy_capped_by_cash_after_realized_loss() {
        // A and B each take 5,000. A is sold at half price: cash 2,500,
        // base = 2,500 + 5,000 (B's cost) = 7,500. Re-buying A at 0.5 targets
        // 3,750, but only 2,500 cash is left.
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.5, Side::Buy, 1);
        broker.submit_order("B".to_string(), None, 0.5, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0), ("B", 10.0)]));

        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 5.0), ("B", 10.0)]));

        broker.submit_order("A".to_string(), None, 0.5, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 5.0), ("B", 10.0)]));

        assert_eq!(shares(&broker, "A"), 500); // 2,500 / 5, not 3,750 / 5 = 750
        assert_abs_diff_eq!(broker.current_cash, 0.0, epsilon = 1e-9);
    }

    #[test]
    fn repeat_buy_does_not_add_to_position() {
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        assert_eq!(shares(&broker, "A"), 400);
        assert_abs_diff_eq!(broker.current_cash, 6_000.0, epsilon = 1e-9);
    }

    #[test]
    fn buy_tops_up_to_higher_weight() {
        let mut broker = broker(10_000.0);
        broker.submit_order("A".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        broker.submit_order("A".to_string(), None, 0.6, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        assert_eq!(shares(&broker, "A"), 600); // 400 + (6,000 - 4,000) / 10
    }

    #[test]
    fn partial_sell_removes_proportional_cost() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)])); // 100 shares, cost 1,000

        broker.submit_order("A".to_string(), None, 0.5, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 12.0)]));

        assert_eq!(shares(&broker, "A"), 50);
        assert_abs_diff_eq!(broker.positions["A"].cost, 500.0, epsilon = 1e-9);
    }

    #[test]
    fn cost_includes_commission() {
        // 1% commission: 99 shares at 10.10 each.
        let mut broker = broker_with(1000.0, 0.01, 0.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        assert_eq!(shares(&broker, "A"), 99);
        assert_abs_diff_eq!(broker.positions["A"].cost, 999.9, epsilon = 1e-9);
    }

    #[test]
    fn sell_without_position_does_nothing() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        assert_eq!(shares(&broker, "A"), 0);
        assert_abs_diff_eq!(broker.current_cash, 1000.0, epsilon = 1e-9);
        assert!(broker.pending_orders.is_empty());
    }

    // ---- waiting and expiry ----

    #[test]
    fn order_waits_when_ticker_has_no_bar() {
        // max_age 1 = one chance on the ticker's next bar, however late it comes.
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);

        broker.fill_pending(&bars(&[("B", 10.0)])); // no bar for A today
        assert_eq!(broker.pending_orders.len(), 1);
        assert_eq!(shares(&broker, "A"), 0);

        broker.fill_pending(&bars(&[("A", 10.0)]));
        assert!(broker.pending_orders.is_empty());
        assert_eq!(shares(&broker, "A"), 100);
    }

    #[test]
    fn days_without_a_bar_do_not_age_the_order() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);

        broker.fill_pending(&BTreeMap::new());
        broker.fill_pending(&bars(&[("B", 10.0)]));
        broker.fill_pending(&BTreeMap::new());
        assert_eq!(broker.pending_orders.len(), 1);

        broker.fill_pending(&bars(&[("A", 12.5)]));
        assert_eq!(shares(&broker, "A"), 80); // 1000 / 12.5
        assert!(broker.pending_orders.is_empty());
    }

    #[test]
    fn order_expires_after_max_age_of_its_tickers_bars() {
        // A limit that is never reached: each of A's bars ages the order.
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), Some(5.0), 1.0, Side::Buy, 2);

        broker.fill_pending(&bars(&[("A", 10.0)])); // age 1
        assert_eq!(broker.pending_orders.len(), 1);

        broker.fill_pending(&BTreeMap::new()); // no bar: doesn't count
        assert_eq!(broker.pending_orders.len(), 1);

        broker.fill_pending(&bars(&[("A", 10.0)])); // age 2: expired
        assert!(broker.pending_orders.is_empty());

        // Gone for good: a bar at the limit later does not fill it.
        broker.fill_pending(&bars(&[("A", 4.0)]));
        assert_eq!(shares(&broker, "A"), 0);
        assert_abs_diff_eq!(broker.current_cash, 1000.0, epsilon = 1e-9);
    }

    // ---- limit orders ----

    #[test]
    fn limit_buy_waits_until_open_at_or_below_limit() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), Some(9.0), 1.0, Side::Buy, 2);

        broker.fill_pending(&bars(&[("A", 10.0)])); // above the limit
        assert_eq!(shares(&broker, "A"), 0);
        assert_eq!(broker.pending_orders.len(), 1);

        broker.fill_pending(&bars(&[("A", 8.5)])); // below the limit
        assert_eq!(shares(&broker, "A"), 117); // floor(1000 / 8.5)
        assert_abs_diff_eq!(broker.current_cash, 1000.0 - 117.0 * 8.5, epsilon = 1e-9);
        assert!(broker.pending_orders.is_empty());
    }

    #[test]
    fn limit_sell_waits_until_open_at_or_above_limit() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.5)])); // 95 shares, 2.5 cash

        broker.submit_order("A".to_string(), Some(12.0), 1.0, Side::Sell, 2);
        broker.fill_pending(&bars(&[("A", 11.0)])); // below the limit
        assert_eq!(shares(&broker, "A"), 95);

        broker.fill_pending(&bars(&[("A", 12.5)])); // above the limit
        assert_eq!(shares(&broker, "A"), 0);
        assert_abs_diff_eq!(broker.current_cash, 2.5 + 95.0 * 12.5, epsilon = 1e-9);
    }

    #[test]
    fn unfilled_limit_order_expires() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), Some(9.0), 1.0, Side::Buy, 1);
        broker.fill_pending(&bars(&[("A", 10.0)]));

        assert!(broker.pending_orders.is_empty());
        assert_eq!(shares(&broker, "A"), 0);
    }

    // ---- valuation ----

    #[test]
    fn balance_uses_latest_close() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);

        let day1 = BTreeMap::from([("A".to_string(), bar(10.5, 11.0))]);
        broker.fill_pending(&day1); // buys 95 at the open, 10.5
        broker.update_prices(&day1); // values at the close, 11.0
        assert_abs_diff_eq!(broker.check_balance(), 2.5 + 95.0 * 11.0, epsilon = 1e-9);
        assert_eq!(broker.check_position("A"), (95, 95.0 * 11.0));
    }

    #[test]
    fn balance_keeps_last_price_when_bar_missing() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        let day1 = bars(&[("A", 10.0)]);
        broker.fill_pending(&day1);
        broker.update_prices(&day1);

        // Day 2: only B trades. A keeps its last close, 10.0.
        broker.update_prices(&bars(&[("B", 50.0)]));
        assert_abs_diff_eq!(broker.check_balance(), 1000.0, epsilon = 1e-9);
    }

    #[test]
    fn position_of_unheld_ticker_is_zero() {
        let broker = broker(1000.0);
        assert_eq!(broker.check_position("NEVER_SEEN"), (0, 0.0));
    }

    // ---- invalid inputs ----

    #[test]
    #[should_panic]
    fn order_amount_above_one_panics() {
        Order::new("A".to_string(), None, 1.5, Side::Buy, 1);
    }

    #[test]
    #[should_panic]
    fn order_zero_max_age_panics() {
        Order::new("A".to_string(), None, 1.0, Side::Buy, 0);
    }

    #[test]
    #[should_panic]
    fn negative_limit_price_panics() {
        Order::new("A".to_string(), Some(-1.0), 1.0, Side::Buy, 1);
    }

    #[test]
    #[should_panic]
    fn commission_of_100_percent_panics() {
        broker_with(1000.0, 1.0, 0.0);
    }

    // ---- trade log ----

    /// One bar per ticker at timestamp `secs`, with open == close.
    fn bars_at(secs: i64, prices: &[(&str, f64)]) -> BTreeMap<String, Bar> {
        let ts = DateTime::from_timestamp(secs, 0).unwrap();
        prices
            .iter()
            .map(|&(ticker, price)| {
                (
                    ticker.to_string(),
                    Bar {
                        ts,
                        ..bar(price, price)
                    },
                )
            })
            .collect()
    }

    #[test]
    fn no_trades_before_any_fill() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        assert!(broker.into_trades().is_empty());
    }

    #[test]
    fn round_trip_records_buy_and_sell() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars_at(100, &[("A", 10.5)]));
        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars_at(200, &[("A", 8.5)]));

        let trades = broker.into_trades();
        assert_eq!(trades.len(), 2);

        let buy = &trades[0];
        assert_eq!(buy.ts.timestamp(), 100);
        assert_eq!(buy.ticker, "A");
        assert_eq!(buy.side, Side::Buy);
        assert_eq!(buy.shares, 95);
        assert_abs_diff_eq!(buy.price_per_share, 10.5, epsilon = 1e-9);
        assert_abs_diff_eq!(buy.commission, 0.0, epsilon = 1e-9);

        let sell = &trades[1];
        assert_eq!(sell.ts.timestamp(), 200);
        assert_eq!(sell.side, Side::Sell);
        assert_eq!(sell.shares, 95);
        assert_abs_diff_eq!(sell.price_per_share, 8.5, epsilon = 1e-9);
    }

    #[test]
    fn trade_price_includes_slippage_and_commission_is_in_dollars() {
        let mut broker = broker_with(1000.0, 0.01, 0.01);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars_at(100, &[("A", 10.0)]));
        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars_at(200, &[("A", 10.0)]));

        let trades = broker.into_trades();
        assert_eq!(trades[0].shares, 98);
        assert_abs_diff_eq!(trades[0].price_per_share, 10.1, epsilon = 1e-9);
        assert_abs_diff_eq!(trades[0].commission, 9.898, epsilon = 1e-9);
        assert_abs_diff_eq!(trades[1].price_per_share, 9.9, epsilon = 1e-9);
        assert_abs_diff_eq!(trades[1].commission, 98.0 * 9.9 * 0.01, epsilon = 1e-9);
    }

    #[test]
    fn trades_explain_the_cash_change() {
        // Replaying the log must reproduce the broker's cash exactly.
        let mut broker = broker_with(1000.0, 0.001, 0.0005);
        broker.submit_order("A".to_string(), None, 0.6, Side::Buy, 1);
        broker.submit_order("B".to_string(), None, 0.4, Side::Buy, 1);
        broker.fill_pending(&bars_at(100, &[("A", 10.0), ("B", 20.0)]));
        broker.submit_order("A".to_string(), None, 0.5, Side::Sell, 1);
        broker.fill_pending(&bars_at(200, &[("A", 12.0), ("B", 19.0)]));
        let cash = broker.current_cash;

        let replayed = broker.into_trades().iter().fold(1000.0, |cash, t| {
            let value = f64::from(t.shares) * t.price_per_share;
            match t.side {
                Side::Buy => cash - value - t.commission,
                Side::Sell => cash + value - t.commission,
            }
        });
        assert_abs_diff_eq!(replayed, cash, epsilon = 1e-9);
    }

    #[test]
    fn skipped_orders_leave_no_trade() {
        let mut broker = broker(5.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1); // can't afford 1 share
        broker.submit_order("B".to_string(), None, 1.0, Side::Sell, 1); // nothing held
        broker.submit_order("C".to_string(), None, 1.0, Side::Buy, 1); // no bar: waits
        broker.fill_pending(&bars_at(100, &[("A", 10.0), ("B", 10.0)]));
        assert!(broker.into_trades().is_empty());
    }

    #[test]
    fn partial_sell_rounding_to_zero_shares_leaves_no_trade() {
        let mut broker = broker(10.0);
        broker.submit_order("A".to_string(), None, 1.0, Side::Buy, 1);
        broker.fill_pending(&bars_at(100, &[("A", 10.0)]));
        broker.submit_order("A".to_string(), None, 0.5, Side::Sell, 1); // 0.5 of 1 share -> 0
        broker.fill_pending(&bars_at(200, &[("A", 10.0)]));

        let trades = broker.into_trades();
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].side, Side::Buy);
    }

    #[test]
    fn sell_is_logged_before_buy_on_the_same_bar() {
        let mut broker = broker(1000.0);
        broker.submit_order("A".to_string(), None, 0.5, Side::Buy, 1);
        broker.fill_pending(&bars_at(100, &[("A", 10.0)]));
        broker.submit_order("B".to_string(), None, 0.5, Side::Buy, 1);
        broker.submit_order("A".to_string(), None, 1.0, Side::Sell, 1);
        broker.fill_pending(&bars_at(200, &[("A", 10.0), ("B", 10.0)]));

        let trades = broker.into_trades();
        let order: Vec<(&str, Side)> = trades.iter().map(|t| (t.ticker.as_str(), t.side)).collect();
        assert_eq!(
            order,
            [("A", Side::Buy), ("A", Side::Sell), ("B", Side::Buy)]
        );
    }

    // ---- config ----

    fn config(text: &str) -> Result<BrokerConfig, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn config_reads_every_field() {
        let c = config("starting_cash = 5000\ncommission_rate = 0.001\nslippage_rate = 0.0005")
            .unwrap();
        assert_eq!(c.starting_cash, 5000.0);
        assert_eq!(c.commission_rate, 0.001);
        assert_eq!(c.slippage_rate, 0.0005);
    }

    #[test]
    fn config_missing_fields_use_defaults() {
        let c = config("commission_rate = 0.001").unwrap();
        assert_eq!(c.starting_cash, 10000.0);
        assert_eq!(c.commission_rate, 0.001);
        assert_eq!(c.slippage_rate, 0.0);
    }

    #[test]
    fn config_empty_is_the_default() {
        let c = config("").unwrap();
        let d = BrokerConfig::default();
        assert_eq!(
            (c.starting_cash, c.commission_rate, c.slippage_rate),
            (d.starting_cash, d.commission_rate, d.slippage_rate)
        );
    }

    #[test]
    fn config_unknown_field_is_an_error() {
        let e = config("comission_rate = 0.001").unwrap_err();
        assert!(
            e.to_string().contains("unknown field `comission_rate`"),
            "{e}"
        );
    }
}
