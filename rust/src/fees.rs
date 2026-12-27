//! Exact integer fee arithmetic matching Tiny's fee docs.

use crate::units::{MIN_IMMEDIATE_STAKE, MIN_RESTING_AMOUNT, OrderKind, Side, stake};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeTerms {
    pub fee_rate_bps: u32,
    pub fee_exponent: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderCostEstimate {
    pub stake: u64,
    pub fee_reserve: u64,
    pub taker_fee_at_limit: u64,
    pub max_total: u64,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum FeeError {
    #[error("fee_rate_bps must be 0..=10000, got {0}")]
    BadRate(u32),
    #[error("fee_exponent must be 0, 1, or 2, got {0}")]
    BadExponent(u32),
    #[error("price must be 1000..=999000 ppm, got {0}")]
    BadPrice(u32),
}

fn check_terms(terms: FeeTerms) -> Result<(), FeeError> {
    if terms.fee_rate_bps > 10_000 {
        return Err(FeeError::BadRate(terms.fee_rate_bps));
    }
    if terms.fee_exponent > 2 {
        return Err(FeeError::BadExponent(terms.fee_exponent));
    }
    Ok(())
}

fn factor_at(price_ppm: u32) -> Result<u128, FeeError> {
    if !(1_000..=999_000).contains(&price_ppm) {
        return Err(FeeError::BadPrice(price_ppm));
    }
    let steps = u128::from(price_ppm / 1_000);
    Ok(steps * (1_000 - steps))
}

fn pow_u128(base: u128, exp: u32) -> u128 {
    match exp {
        0 => 1,
        1 => base,
        2 => base * base,
        _ => base.pow(exp),
    }
}

/// Taker fee in micro-dollars, floored to a multiple of 10.
pub fn taker_fee(terms: FeeTerms, amount: u64, price_ppm: u32) -> Result<u64, FeeError> {
    check_terms(terms)?;
    let factor = pow_u128(factor_at(price_ppm)?, terms.fee_exponent);
    let raw = u128::from(amount) * u128::from(terms.fee_rate_bps) * factor;
    let divisor = 10u128 * 10u128.pow(4 + 6 * terms.fee_exponent);
    Ok(((raw / divisor) * 10) as u64)
}

pub fn worst_fee_price(side: Side, limit_price: u32) -> u32 {
    match side {
        Side::Buy => limit_price.min(500_000),
        Side::Sell => limit_price.max(500_000),
    }
}

/// One share's fee reserve in micro-dollars (rounded up to a multiple of 1,000).
pub fn fee_reserve_per_share(terms: FeeTerms, side: Side, limit_price: u32) -> Result<u64, FeeError> {
    check_terms(terms)?;
    let worst = worst_fee_price(side, limit_price);
    let factor = pow_u128(factor_at(worst)?, terms.fee_exponent);
    let numerator = 1_000_000u128 * u128::from(terms.fee_rate_bps) * factor;
    let denominator = 10u128.pow(4 + 6 * terms.fee_exponent) * 1_000u128;
    let ceiled = numerator.div_ceil(denominator);
    Ok((ceiled * 1_000) as u64)
}

pub fn fee_reserve(terms: FeeTerms, side: Side, limit_price: u32, amount: u64) -> Result<u64, FeeError> {
    let per_share = u128::from(fee_reserve_per_share(terms, side, limit_price)?);
    Ok(((per_share * u128::from(amount)) / 1_000_000) as u64)
}

pub fn estimate_order_cost(
    terms: FeeTerms,
    side: Side,
    price_ppm: u32,
    amount: u64,
) -> Result<OrderCostEstimate, FeeError> {
    let s = stake(side, amount, price_ppm);
    let reserve = fee_reserve(terms, side, price_ppm, amount)?;
    let fee = taker_fee(terms, amount, price_ppm)?;
    Ok(OrderCostEstimate {
        stake: s,
        fee_reserve: reserve,
        taker_fee_at_limit: fee,
        max_total: s + reserve,
    })
}

pub fn minimum_size_problem(kind: OrderKind, side: Side, amount: u64, price_ppm: u32) -> Option<&'static str> {
    match kind {
        OrderKind::Gtc | OrderKind::Gtd | OrderKind::PostOnly => {
            if amount < MIN_RESTING_AMOUNT {
                Some("below_min_amount: resting orders need at least 5 shares")
            } else {
                None
            }
        }
        OrderKind::Ioc | OrderKind::Fok | OrderKind::Market => {
            if stake(side, amount, price_ppm) < MIN_IMMEDIATE_STAKE {
                Some("below_min_value: ioc, fok and market orders need at least $1 of your own stake")
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_fee_doc_examples() {
        let t1 = FeeTerms { fee_rate_bps: 400, fee_exponent: 1 };
        assert_eq!(taker_fee(t1, 100_000_000, 600_000).unwrap(), 960_000);
        assert_eq!(fee_reserve_per_share(t1, Side::Buy, 600_000).unwrap(), 10_000);
        assert_eq!(fee_reserve(t1, Side::Buy, 600_000, 100_000_000).unwrap(), 1_000_000);

        let t2 = FeeTerms { fee_rate_bps: 250, fee_exponent: 1 };
        assert_eq!(taker_fee(t2, 12_345_000, 333_000).unwrap(), 68_540);
        assert_eq!(fee_reserve_per_share(t2, Side::Buy, 333_000).unwrap(), 6_000);
        assert_eq!(fee_reserve(t2, Side::Buy, 333_000, 12_345_000).unwrap(), 74_070);
        assert_eq!(taker_fee(t2, 100_000_000, 500_000).unwrap(), 625_000);
        assert_eq!(taker_fee(t2, 100_000_000, 900_000).unwrap(), 225_000);

        let t3 = FeeTerms { fee_rate_bps: 200, fee_exponent: 1 };
        assert_eq!(taker_fee(t3, 5_000_000, 410_000).unwrap(), 24_190);
        let est = estimate_order_cost(t3, Side::Buy, 410_000, 10_000_000).unwrap();
        assert_eq!((est.stake, est.fee_reserve, est.max_total), (4_100_000, 50_000, 4_150_000));
    }

    #[test]
    fn sell_reserve_and_exponents() {
        let t = FeeTerms { fee_rate_bps: 400, fee_exponent: 1 };
        assert_eq!(worst_fee_price(Side::Sell, 300_000), 500_000);
        assert_eq!(fee_reserve_per_share(t, Side::Sell, 700_000).unwrap(), 9_000);
        assert_eq!(taker_fee(FeeTerms { fee_rate_bps: 100, fee_exponent: 0 }, 10_000_000, 900_000).unwrap(), 100_000);
        assert_eq!(taker_fee(FeeTerms { fee_rate_bps: 400, fee_exponent: 2 }, 10_000_000, 500_000).unwrap(), 25_000);
        assert!(taker_fee(FeeTerms { fee_rate_bps: 10_001, fee_exponent: 1 }, 1, 500_000).is_err());
        assert!(taker_fee(FeeTerms { fee_rate_bps: 1, fee_exponent: 3 }, 1, 500_000).is_err());
    }
}
