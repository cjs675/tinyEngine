//! Pure two-sided passive `post_only` quote calculator and order differ.

use crate::orderbook::OrderBook;
use crate::units::{MAX_PRICE, MICRO, MIN_PRICE, Side};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenOrder {
    pub order_id: u64,
    pub market_id: String,
    pub side: Side,
    pub price: u32,
    pub amount: u64,
    pub remaining: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct QuoteParams {
    pub order_size: u64,
    pub half_spread_ppm: i64,
    pub skew_per_share_ppm: i64,
    pub max_inventory: i64,
    pub tick_size: u32,
    pub requote_threshold_ticks: u32,
    pub min_book_spread_ppm: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesiredQuote {
    pub side: Side,
    pub price: u32,
    pub amount: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesiredQuotes {
    pub bid: Option<DesiredQuote>,
    pub ask: Option<DesiredQuote>,
    pub mid: Option<i64>,
    pub reservation: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteDiff {
    pub cancel_order_ids: Vec<u64>,
    pub place_orders: Vec<DesiredQuote>,
}

fn floor_to_tick(price: i64, tick: i64) -> i64 {
    price.div_euclid(tick) * tick
}

fn ceil_to_tick(price: i64, tick: i64) -> i64 {
    (price + tick - 1).div_euclid(tick) * tick
}

pub fn compute_quotes(book: &OrderBook, net_position_micro: i64, params: &QuoteParams) -> DesiredQuotes {
    let (Some(best_bid), Some(best_ask)) = (book.best_bid(), book.best_ask()) else {
        return DesiredQuotes { bid: None, ask: None, mid: None, reservation: None };
    };
    if best_bid >= best_ask {
        return DesiredQuotes { bid: None, ask: None, mid: None, reservation: None };
    }
    if let Some(min_spread) = params.min_book_spread_ppm
        && best_ask - best_bid < min_spread
    {
        return DesiredQuotes { bid: None, ask: None, mid: None, reservation: None };
    }

    let tick = i64::from(params.tick_size.max(1_000));
    let mid = (i64::from(best_bid) + i64::from(best_ask) + 1) / 2;
    let skew = ((i128::from(net_position_micro) * i128::from(params.skew_per_share_ppm))
        / i128::from(MICRO)) as i64;
    let reservation = mid - skew;

    let mut bid = floor_to_tick(reservation - params.half_spread_ppm, tick);
    let mut ask = ceil_to_tick(reservation + params.half_spread_ppm, tick);

    // Keep quotes passive (never cross opposite top of book).
    if bid >= i64::from(best_ask) {
        bid = floor_to_tick(i64::from(best_ask) - tick, tick);
    }
    if ask <= i64::from(best_bid) {
        ask = ceil_to_tick(i64::from(best_bid) + tick, tick);
    }

    let min_valid = ceil_to_tick(i64::from(MIN_PRICE), tick);
    let max_valid = floor_to_tick(i64::from(MAX_PRICE), tick);

    let mut bid_opt = if bid >= min_valid && bid <= max_valid { Some(bid) } else { None };
    let mut ask_opt = if ask >= min_valid && ask <= max_valid { Some(ask) } else { None };

    if let (Some(b), Some(a)) = (bid_opt, ask_opt)
        && b >= a
    {
        bid_opt = None;
        ask_opt = None;
    }

    if net_position_micro >= params.max_inventory {
        bid_opt = None;
    }
    if net_position_micro <= -params.max_inventory {
        ask_opt = None;
    }

    DesiredQuotes {
        bid: bid_opt.map(|p| DesiredQuote { side: Side::Buy, price: p as u32, amount: params.order_size }),
        ask: ask_opt.map(|p| DesiredQuote { side: Side::Sell, price: p as u32, amount: params.order_size }),
        mid: Some(mid),
        reservation: Some(reservation),
    }
}

pub fn diff_quotes(
    desired: &DesiredQuotes,
    open_orders: &[OpenOrder],
    tick_size: u32,
    requote_threshold_ticks: u32,
) -> QuoteDiff {
    let threshold = i64::from(requote_threshold_ticks) * i64::from(tick_size.max(1_000));
    let mut cancel_order_ids = Vec::new();
    let mut place_orders = Vec::new();

    for side in [Side::Buy, Side::Sell] {
        let target = match side {
            Side::Buy => desired.bid,
            Side::Sell => desired.ask,
        };
        let live: Vec<&OpenOrder> = open_orders.iter().filter(|o| o.side == side).collect();
        let Some(target) = target else {
            for o in live {
                cancel_order_ids.push(o.order_id);
            }
            continue;
        };

        let mut kept = false;
        for o in live {
            let price_diff = (i64::from(o.price) - i64::from(target.price)).abs();
            if !kept && price_diff <= threshold && o.remaining == target.amount {
                kept = true;
            } else {
                cancel_order_ids.push(o.order_id);
            }
        }
        if !kept {
            place_orders.push(target);
        }
    }

    QuoteDiff { cancel_order_ids, place_orders }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orderbook::BookLevel;

    const BASE: QuoteParams = QuoteParams {
        order_size: 5_000_000,
        half_spread_ppm: 20_000,
        skew_per_share_ppm: 2_000,
        max_inventory: 20_000_000,
        tick_size: 10_000,
        requote_threshold_ticks: 1,
        min_book_spread_ppm: None,
    };

    fn book(bid: u32, ask: u32) -> OrderBook {
        let mut b = OrderBook::new("0x1");
        b.replace(
            [BookLevel { price: bid, size: 10_000_000, orders: 1 }],
            [BookLevel { price: ask, size: 10_000_000, orders: 1 }],
            Some(bid),
            None,
            None,
        );
        b
    }

    #[test]
    fn symmetric_skewed_and_diffed_quotes() {
        let q = compute_quotes(&book(450_000, 550_000), 0, &BASE);
        assert_eq!(q.bid.unwrap().price, 480_000);
        assert_eq!(q.ask.unwrap().price, 520_000);

        let skewed = compute_quotes(&book(450_000, 550_000), 10_000_000, &BASE);
        assert_eq!(skewed.reservation, Some(480_000));
        assert_eq!(skewed.bid.unwrap().price, 460_000);
        assert_eq!(skewed.ask.unwrap().price, 500_000);

        assert!(compute_quotes(&book(450_000, 550_000), 20_000_000, &BASE).bid.is_none());
        assert!(compute_quotes(&book(450_000, 550_000), -20_000_000, &BASE).ask.is_none());

        let diff = diff_quotes(
            &q,
            &[
                OpenOrder { order_id: 1, market_id: "0x1".into(), side: Side::Buy, price: 470_000, amount: 5_000_000, remaining: 5_000_000 },
                OpenOrder { order_id: 2, market_id: "0x1".into(), side: Side::Buy, price: 480_000, amount: 5_000_000, remaining: 5_000_000 },
                OpenOrder { order_id: 3, market_id: "0x1".into(), side: Side::Sell, price: 550_000, amount: 5_000_000, remaining: 5_000_000 },
            ],
            10_000,
            1,
        );
        assert_eq!(diff.cancel_order_ids, vec![2, 3]);
        assert_eq!(diff.place_orders, vec![DesiredQuote { side: Side::Sell, price: 520_000, amount: 5_000_000 }]);
    }
}
