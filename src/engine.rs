//! The bar loop. For each bar:
//! 1. broker fills pending orders at this bar's open
//! 2. strategy updates its indicators and decides (on_bar)
//! 3. broker queues the resulting order for the next bar
//! 4. record equity
