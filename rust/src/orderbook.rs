//! Local aggregated order book with O(1) cached `best_bid` and `best_ask`.

use crate::units::Side;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BookLevel {
    pub price: u32,
    pub size: u64,
    pub orders: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceChange {
    pub side: Side,
    pub price: u32,
    pub size: u64,
    pub orders: u32,
}

#[derive(Debug, Clone)]
pub struct OrderBook {
    pub market_id: String,
    pub bids: HashMap<u32, BookLevel>,
    pub asks: HashMap<u32, BookLevel>,
    pub last_trade_price: Option<u32>,
    pub epoch: Option<String>,
    pub update_seq: Option<String>,
    best_bid: Option<u32>,
    best_ask: Option<u32>,
}

impl OrderBook {
    pub fn new(market_id: impl Into<String>) -> Self {
        Self {
            market_id: market_id.into(),
            bids: HashMap::new(),
            asks: HashMap::new(),
            last_trade_price: None,
            epoch: None,
            update_seq: None,
            best_bid: None,
            best_ask: None,
        }
    }

    pub fn replace(
        &mut self,
        bids: impl IntoIterator<Item = BookLevel>,
        asks: impl IntoIterator<Item = BookLevel>,
        last_trade_price: Option<u32>,
        epoch: Option<String>,
        update_seq: Option<String>,
    ) {
        self.bids.clear();
        self.asks.clear();
        let mut best_bid: Option<u32> = None;
        for level in bids {
            self.bids.insert(level.price, level);
            best_bid = Some(best_bid.map_or(level.price, |b| b.max(level.price)));
        }
        let mut best_ask: Option<u32> = None;
        for level in asks {
            self.asks.insert(level.price, level);
            best_ask = Some(best_ask.map_or(level.price, |a| a.min(level.price)));
        }
        self.best_bid = best_bid;
        self.best_ask = best_ask;
        if last_trade_price.is_some() {
            self.last_trade_price = last_trade_price;
        }
        self.epoch = epoch;
        self.update_seq = update_seq;
    }

    pub fn apply(
        &mut self,
        changes: &[PriceChange],
        epoch: Option<String>,
        update_seq: Option<String>,
    ) {
        let mut bid_dirty = false;
        let mut ask_dirty = false;
        for c in changes {
            match c.side {
                Side::Buy => {
                    if c.size == 0 {
                        if self.bids.remove(&c.price).is_some() && self.best_bid == Some(c.price) {
                            bid_dirty = true;
                        }
                    } else {
                        self.bids.insert(
                            c.price,
                            BookLevel { price: c.price, size: c.size, orders: c.orders },
                        );
                        if self.best_bid.is_none_or(|b| c.price > b) {
                            self.best_bid = Some(c.price);
                            bid_dirty = false;
                        }
                    }
                }
                Side::Sell => {
                    if c.size == 0 {
                        if self.asks.remove(&c.price).is_some() && self.best_ask == Some(c.price) {
                            ask_dirty = true;
                        }
                    } else {
                        self.asks.insert(
                            c.price,
                            BookLevel { price: c.price, size: c.size, orders: c.orders },
                        );
                        if self.best_ask.is_none_or(|a| c.price < a) {
                            self.best_ask = Some(c.price);
                            ask_dirty = false;
                        }
                    }
                }
            }
        }
        if bid_dirty {
            self.best_bid = self.bids.keys().copied().max();
        }
        if ask_dirty {
            self.best_ask = self.asks.keys().copied().min();
        }
        if epoch.is_some() {
            self.epoch = epoch;
        }
        if update_seq.is_some() {
            self.update_seq = update_seq;
        }
    }

    pub fn best_bid(&self) -> Option<u32> {
        self.best_bid
    }

    pub fn best_ask(&self) -> Option<u32> {
        self.best_ask
    }

    pub fn is_crossed(&self) -> bool {
        matches!((self.best_bid, self.best_ask), (Some(b), Some(a)) if b >= a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_best_prices_across_batch_updates() {
        let mut book = OrderBook::new("0xabc");
        book.replace(
            [
                BookLevel { price: 410_000, size: 1_800, orders: 3 },
                BookLevel { price: 400_000, size: 2_500, orders: 5 },
            ],
            [
                BookLevel { price: 420_000, size: 1_200, orders: 2 },
                BookLevel { price: 430_000, size: 3_000, orders: 4 },
            ],
            Some(410_000),
            Some("1".into()),
            Some("1".into()),
        );
        assert_eq!((book.best_bid(), book.best_ask()), (Some(410_000), Some(420_000)));

        // Remove bestBid and add only worse bid; remove bestAsk and add better ask.
        book.apply(
            &[
                PriceChange { side: Side::Buy, price: 410_000, size: 0, orders: 0 },
                PriceChange { side: Side::Buy, price: 405_000, size: 500, orders: 1 },
                PriceChange { side: Side::Sell, price: 420_000, size: 0, orders: 0 },
                PriceChange { side: Side::Sell, price: 418_000, size: 500, orders: 1 },
            ],
            None,
            Some("2".into()),
        );
        assert_eq!((book.best_bid(), book.best_ask()), (Some(405_000), Some(418_000)));

        // Remove 405k, add 412k, remove 412k in same batch -> must fall back to 400k.
        book.apply(
            &[
                PriceChange { side: Side::Buy, price: 405_000, size: 0, orders: 0 },
                PriceChange { side: Side::Buy, price: 412_000, size: 500, orders: 1 },
                PriceChange { side: Side::Buy, price: 412_000, size: 0, orders: 0 },
            ],
            None,
            None,
        );
        assert_eq!(book.best_bid(), Some(400_000));
        assert!(!book.is_crossed());
    }
}
