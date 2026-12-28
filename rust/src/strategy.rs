//! Pluggable strategy trait and built-in strategy implementations.

use crate::config::EngineConfig;
use crate::fees::FeeTerms;
use crate::orderbook::OrderBook;
use crate::quoter::{DesiredQuotes, OpenOrder, QuoteParams, compute_quotes};
use crate::units::Side;

pub struct MarketContext<'a> {
    pub market_id: &'a str,
    pub book: &'a OrderBook,
    pub net_position_micro: i64,
    pub open_orders: &'a [OpenOrder],
    pub tick_size: u32,
    pub fee_terms: FeeTerms,
    pub now_ms: u64,
}

pub trait Strategy: Send {
    fn name(&self) -> &'static str;
    fn quote(&mut self, ctx: &MarketContext<'_>) -> DesiredQuotes;
    fn on_fill(&mut self, _market_id: &str, _side: Side, _price: u32, _amount: u64) {}
}

/// Fixed-spread passive two-sided market maker with linear inventory skew.
pub struct BasicMarketMaker {
    order_size: u64,
    half_spread_ppm: i64,
    skew_per_share_ppm: i64,
    max_inventory: i64,
    requote_threshold_ticks: u32,
    min_book_spread_ppm: Option<u32>,
}

impl BasicMarketMaker {
    pub fn from_config(config: &EngineConfig) -> Self {
        Self {
            order_size: config.order_size,
            half_spread_ppm: config.half_spread_ppm,
            skew_per_share_ppm: config.skew_per_share_ppm,
            max_inventory: config.risk.max_inventory_shares,
            requote_threshold_ticks: config.requote_threshold_ticks,
            min_book_spread_ppm: None,
        }
    }
}

impl Strategy for BasicMarketMaker {
    fn name(&self) -> &'static str {
        "basic_mm"
    }

    fn quote(&mut self, ctx: &MarketContext<'_>) -> DesiredQuotes {
        compute_quotes(
            ctx.book,
            ctx.net_position_micro,
            &QuoteParams {
                order_size: self.order_size,
                half_spread_ppm: self.half_spread_ppm,
                skew_per_share_ppm: self.skew_per_share_ppm,
                max_inventory: self.max_inventory,
                tick_size: ctx.tick_size,
                requote_threshold_ticks: self.requote_threshold_ticks,
                min_book_spread_ppm: self.min_book_spread_ppm,
            },
        )
    }
}

pub fn build_strategy(config: &EngineConfig) -> Result<Box<dyn Strategy>, String> {
    match config.strategy.as_str() {
        "basic_mm" => Ok(Box::new(BasicMarketMaker::from_config(config))),
        other => Err(format!("unknown strategy {other:?} (available: basic_mm)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orderbook::BookLevel;
    use crate::risk::RiskLimits;

    fn sample_config(strategy: &str) -> EngineConfig {
        EngineConfig {
            strategy: strategy.into(),
            dry_run: true,
            markets: vec!["0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065".into()],
            order_size: 5_000_000,
            half_spread_ppm: 20_000,
            skew_per_share_ppm: 2_000,
            requote_threshold_ticks: 1,
            min_requote_ms: 150,
            heartbeat_window_ms: 30_000,
            heartbeat_interval_ms: 10_000,
            risk: RiskLimits {
                max_order_shares: 10_000_000,
                max_order_usd: 5_000_000,
                max_inventory_shares: 20_000_000,
                max_open_orders_per_market: 4,
                max_consecutive_errors: 5,
                max_stale_book_ms: 15_000,
            },
        }
    }

    #[test]
    fn builds_basic_mm_and_rejects_unknown() {
        let mut strat = build_strategy(&sample_config("basic_mm")).unwrap();
        assert_eq!(strat.name(), "basic_mm");

        let mut book = OrderBook::new("0x1");
        book.replace(
            [BookLevel { price: 450_000, size: 10_000_000, orders: 1 }],
            [BookLevel { price: 550_000, size: 10_000_000, orders: 1 }],
            Some(500_000),
            None,
            None,
        );
        let q = strat.quote(&MarketContext {
            market_id: "0x1",
            book: &book,
            net_position_micro: 0,
            open_orders: &[],
            tick_size: 10_000,
            fee_terms: FeeTerms { fee_rate_bps: 200, fee_exponent: 1 },
            now_ms: 1_000,
        });
        assert_eq!(q.bid.unwrap().price, 480_000);
        assert_eq!(q.ask.unwrap().price, 520_000);

        assert!(build_strategy(&sample_config("nope")).is_err());
    }
}
