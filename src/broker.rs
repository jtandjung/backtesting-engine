//! Cash, position, sizing, commissions/slippage, and next-bar fills.
//!
//! The "decide on bar t, fill at bar t+1's open" rule lives here and in
//! engine.rs only.
use std::collections::{BTreeMap, VecDeque};

use crate::data::Bar;

pub enum Side {
    Buy,
    Sell,
}

pub struct BrokerConfig {
    pub starting_cash: f64,
    pub commission_rate: f64,
    pub slippage_rate: f64,
}

pub struct Order {
    ticker: String,
    limit_price: Option<f64>, // None = market order
    amount: f64,              // fraction of either current cash or current shares held
    side: Side,
    age: u32,
    max_age: u32,
}

impl Order {
    pub fn new(
        ticker: String,
        limit_price: Option<f64>,
        amount: f64,
        side: Side,
        max_age: u32,
    ) -> Self {
        assert!(limit_price.is_none_or(|price| price > 0.0));
        assert!(max_age > 0);
        assert!(amount > 0.0 && amount <= 1.0);
        Self {
            ticker,
            limit_price,
            amount,
            side,
            age: 0,
            max_age,
        }
    }
}

pub struct Broker {
    current_cash: f64,
    commission_rate: f64,
    slippage_rate: f64,
    pending_orders: VecDeque<Order>,
    positions: BTreeMap<String, u32>,
    last_prices: BTreeMap<String, f64>,
}

impl Broker {
    pub fn new(config: BrokerConfig) -> Self {
        assert!(config.starting_cash > 0.0);
        assert!(config.commission_rate >= 0.0 && config.commission_rate < 1.0);
        assert!(config.slippage_rate >= 0.0 && config.slippage_rate < 1.0);
        Self {
            current_cash: config.starting_cash,
            commission_rate: config.commission_rate,
            slippage_rate: config.slippage_rate,
            pending_orders: VecDeque::new(),
            positions: BTreeMap::new(),
            last_prices: BTreeMap::new(),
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
        let Some(shares) = self.positions.get(ticker).copied() else {
            return (0, 0.0);
        };
        let price = self
            .last_prices
            .get(ticker)
            .expect("Held ticker has no previous known price");
        (shares, f64::from(shares) * price)
    }

    pub fn check_balance(&self) -> f64 {
        let mut total = self.current_cash;
        for (ticker, position) in &self.positions {
            total += f64::from(*position)
                * self
                    .last_prices
                    .get(ticker)
                    .expect("Held ticker has no previous known price");
        }
        total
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

    pub fn fill_pending(&mut self, bars: &BTreeMap<String, Bar>) {
        self.pending_orders
            .make_contiguous()
            .sort_by_key(|order| matches!(order.side, Side::Buy));

        let mut cash = self.current_cash;
        let mut waiting: VecDeque<Order> = VecDeque::new();

        while let Some(mut current_order) = self.pending_orders.pop_front() {
            let Some(bar) = bars.get(&current_order.ticker) else {
                current_order.age += 1;
                if current_order.age < current_order.max_age {
                    waiting.push_back(current_order);
                }
                continue; // go to the next order
            };

            let open_price = bar.open;

            match current_order.side {
                Side::Buy => {
                    let budget = (current_order.amount * cash).min(self.current_cash);
                    if let Some(limit_price) = current_order.limit_price {
                        if open_price <= limit_price {
                            let (bought_shares, total_cost) = size_buy(
                                open_price,
                                budget,
                                self.commission_rate,
                                self.slippage_rate,
                            );

                            *self.positions.entry(current_order.ticker).or_insert(0) +=
                                bought_shares;

                            self.current_cash -= total_cost;
                        } else {
                            current_order.age += 1;
                            if current_order.age < current_order.max_age {
                                waiting.push_back(current_order);
                            }
                        }
                    } else {
                        let (bought_shares, total_cost) =
                            size_buy(open_price, budget, self.commission_rate, self.slippage_rate);

                        *self.positions.entry(current_order.ticker).or_insert(0) += bought_shares;

                        self.current_cash -= total_cost;
                    }
                }

                Side::Sell => {
                    let Some(held) = self.positions.get(&current_order.ticker).copied() else {
                        continue;
                    };

                    if let Some(limit_price) = current_order.limit_price {
                        if open_price >= limit_price {
                            let shares = (current_order.amount * f64::from(held)).floor() as u32;

                            let total_gain = size_sell(
                                open_price,
                                shares,
                                self.commission_rate,
                                self.slippage_rate,
                            );

                            *self.positions.entry(current_order.ticker).or_insert(0) -= shares;
                            self.current_cash += total_gain;
                            cash += total_gain;
                        } else {
                            current_order.age += 1;
                            if current_order.age < current_order.max_age {
                                waiting.push_back(current_order);
                            }
                        }
                    } else {
                        let shares = (current_order.amount * f64::from(held)).floor() as u32;

                        let total_gain =
                            size_sell(open_price, shares, self.commission_rate, self.slippage_rate);

                        *self.positions.entry(current_order.ticker).or_insert(0) -= shares;
                        self.current_cash += total_gain;
                        cash += total_gain;
                    }
                }
            }
        }
        self.pending_orders = waiting;
    }
}

fn size_buy(price: f64, cash: f64, commission_rate: f64, slippage_rate: f64) -> (u32, f64) {
    let adj_price = price * (1.0 + slippage_rate) * (1.0 + commission_rate);
    let whole_shares = (cash / adj_price).floor() as u32;
    let total_cost = f64::from(whole_shares) * adj_price;
    (whole_shares, total_cost)
}

fn size_sell(price: f64, shares: u32, commission_rate: f64, slippage_rate: f64) -> f64 {
    let adj_price = price * (1.0 - slippage_rate) * (1.0 - commission_rate);
    f64::from(shares) * adj_price
}
