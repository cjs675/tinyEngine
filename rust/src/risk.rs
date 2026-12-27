//! Fail-closed risk guardrails and consecutive-error kill switch.

use crate::fees::{FeeTerms, estimate_order_cost, minimum_size_problem};
use crate::quoter::DesiredQuote;
use crate::units::{OrderKind, Side, price_problem};

#[derive(Debug, Clone, Copy)]
pub struct RiskLimits {
    pub max_order_shares: u64,
    pub max_order_usd: u64,
    pub max_inventory_shares: i64,
    pub max_open_orders_per_market: usize,
    pub max_consecutive_errors: u32,
    pub max_stale_book_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RiskCheck {
    Ok,
    Blocked(String),
}

impl RiskCheck {
    pub fn is_ok(&self) -> bool {
        matches!(self, RiskCheck::Ok)
    }
}

pub struct RiskGuard {
    pub limits: RiskLimits,
    consecutive_errors: u32,
    killed: bool,
    kill_reason: Option<String>,
}

impl RiskGuard {
    pub fn new(limits: RiskLimits) -> Self {
        Self {
            limits,
            consecutive_errors: 0,
            killed: false,
            kill_reason: None,
        }
    }

    pub fn is_killed(&self) -> bool {
        self.killed
    }

    pub fn kill_reason(&self) -> Option<&str> {
        self.kill_reason.as_deref()
    }

    pub fn record_success(&mut self) {
        self.consecutive_errors = 0;
    }

    /// Returns `true` on the transition into killed state.
    pub fn record_error(&mut self, reason: impl Into<String>) -> bool {
        self.consecutive_errors += 1;
        if !self.killed && self.consecutive_errors >= self.limits.max_consecutive_errors {
            self.trip(reason);
            return true;
        }
        false
    }

    pub fn trip(&mut self, reason: impl Into<String>) {
        if !self.killed {
            self.killed = true;
            self.kill_reason = Some(reason.into());
        }
    }

    pub fn check_book_fresh(&self, last_update_ms: u64, now_ms: u64) -> RiskCheck {
        if self.killed {
            return RiskCheck::Blocked(format!("killed: {}", self.kill_reason.as_deref().unwrap_or("")));
        }
        if last_update_ms == 0 {
            return RiskCheck::Blocked("book not yet received".into());
        }
        let age = now_ms.saturating_sub(last_update_ms);
        if age > self.limits.max_stale_book_ms {
            return RiskCheck::Blocked(format!("stale book ({age} ms > {} ms)", self.limits.max_stale_book_ms));
        }
        RiskCheck::Ok
    }

    pub fn validate_order(
        &self,
        quote: DesiredQuote,
        tick_size: u32,
        fee_terms: FeeTerms,
        net_position_micro: i64,
        open_orders_count: usize,
    ) -> RiskCheck {
        if self.killed {
            return RiskCheck::Blocked(format!("killed: {}", self.kill_reason.as_deref().unwrap_or("")));
        }
        if let Some(p) = price_problem(quote.price, Some(tick_size)) {
            return RiskCheck::Blocked(p);
        }
        if let Some(p) = minimum_size_problem(OrderKind::PostOnly, quote.side, quote.amount, quote.price) {
            return RiskCheck::Blocked(p.into());
        }
        if quote.amount > self.limits.max_order_shares {
            return RiskCheck::Blocked(format!("size {} exceeds max {}", quote.amount, self.limits.max_order_shares));
        }
        if open_orders_count >= self.limits.max_open_orders_per_market {
            return RiskCheck::Blocked(format!(
                "open orders {open_orders_count} at limit {}",
                self.limits.max_open_orders_per_market
            ));
        }
        let delta = i64::try_from(quote.amount).unwrap_or(i64::MAX);
        let projected = match quote.side {
            Side::Buy => net_position_micro.saturating_add(delta),
            Side::Sell => net_position_micro.saturating_sub(delta),
        };
        if projected > self.limits.max_inventory_shares || projected < -self.limits.max_inventory_shares {
            return RiskCheck::Blocked(format!(
                "projected position {projected} exceeds max {}",
                self.limits.max_inventory_shares
            ));
        }
        match estimate_order_cost(fee_terms, quote.side, quote.price, quote.amount) {
            Ok(cost) if cost.max_total > self.limits.max_order_usd => RiskCheck::Blocked(format!(
                "max_total {} exceeds max_order_usd {}",
                cost.max_total, self.limits.max_order_usd
            )),
            Err(e) => RiskCheck::Blocked(e.to_string()),
            Ok(_) => RiskCheck::Ok,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: RiskLimits = RiskLimits {
        max_order_shares: 10_000_000,
        max_order_usd: 5_000_000,
        max_inventory_shares: 15_000_000,
        max_open_orders_per_market: 2,
        max_consecutive_errors: 3,
        max_stale_book_ms: 5_000,
    };
    const TERMS: FeeTerms = FeeTerms { fee_rate_bps: 200, fee_exponent: 1 };

    #[test]
    fn enforces_limits_and_kill_switch() {
        let mut g = RiskGuard::new(LIMITS);
        assert!(g.validate_order(DesiredQuote { side: Side::Buy, price: 400_000, amount: 5_000_000 }, 10_000, TERMS, 0, 0).is_ok());
        assert!(!g.validate_order(DesiredQuote { side: Side::Buy, price: 600_000, amount: 10_000_000 }, 10_000, TERMS, 0, 0).is_ok());
        assert!(!g.validate_order(DesiredQuote { side: Side::Buy, price: 400_000, amount: 5_000_000 }, 10_000, TERMS, 12_000_000, 0).is_ok());
        assert!(!g.validate_order(DesiredQuote { side: Side::Buy, price: 400_000, amount: 5_000_000 }, 10_000, TERMS, 0, 2).is_ok());
        assert!(!g.check_book_fresh(0, 10_000).is_ok());
        assert!(g.check_book_fresh(6_000, 10_000).is_ok());
        assert!(!g.check_book_fresh(4_000, 10_000).is_ok());

        assert!(!g.record_error("1"));
        assert!(!g.record_error("2"));
        g.record_success();
        assert!(!g.record_error("3"));
        assert!(!g.record_error("4"));
        assert!(g.record_error("5"));
        assert!(g.is_killed());
    }
}
