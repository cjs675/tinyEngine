//! Integer units used by the Tiny exchange API (zero floating point).
//!
//! - Prices: parts per million (ppm) of $1, range 1,000..=999,000, grid 1,000.
//! - Sizes: micro-shares (1 share = 1,000,000), lot 1,000.
//! - Money: micro-dollars ($1 = 1,000,000).

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const PPM: u128 = 1_000_000;
pub const MICRO: u64 = 1_000_000;
pub const LOT: u64 = 1_000;
pub const MIN_PRICE: u32 = 1_000;
pub const MAX_PRICE: u32 = 999_000;
pub const PRICE_GRID: u32 = 1_000;
pub const MIN_RESTING_AMOUNT: u64 = 5_000_000;
pub const MIN_IMMEDIATE_STAKE: u64 = 1_000_000;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum UnitError {
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Buy => "buy",
            Side::Sell => "sell",
        }
    }

    pub fn order_code(self) -> u8 {
        match self {
            Side::Buy => 0,
            Side::Sell => 1,
        }
    }

    pub fn cancel_code(side: Option<Side>) -> u8 {
        match side {
            None => 0,
            Some(Side::Buy) => 1,
            Some(Side::Sell) => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderKind {
    Gtc,
    Gtd,
    PostOnly,
    Ioc,
    Fok,
    Market,
}

impl OrderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OrderKind::Gtc => "gtc",
            OrderKind::Gtd => "gtd",
            OrderKind::PostOnly => "post_only",
            OrderKind::Ioc => "ioc",
            OrderKind::Fok => "fok",
            OrderKind::Market => "market",
        }
    }
}

/// Parses an exact decimal string (e.g. "41", "40.1", "0.005") scaled by 10^decimals.
/// Rejects inputs with more fractional digits than `decimals` allows.
pub fn parse_decimal_u64(input: &str, decimals: u32, what: &str) -> Result<u64, UnitError> {
    let text = input.trim();
    if text.is_empty() || text.starts_with('-') {
        return Err(UnitError::Invalid(format!(
            "{what} must be a non-negative decimal, got {input:?}"
        )));
    }
    let text = text.strip_prefix('+').unwrap_or(text);
    let (whole, frac_raw) = match text.split_once('.') {
        Some((w, f)) => (w, f),
        None => (text, ""),
    };
    if (whole.is_empty() && frac_raw.is_empty())
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !frac_raw.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(UnitError::Invalid(format!(
            "{what} is not a decimal number: {input:?}"
        )));
    }
    let frac = frac_raw.trim_end_matches('0');
    if frac.len() > decimals as usize {
        return Err(UnitError::Invalid(format!(
            "{what} has more precision than allowed ({decimals} decimal places): {input:?}"
        )));
    }
    let scale = 10u128.pow(decimals);
    let whole_val: u128 = if whole.is_empty() {
        0
    } else {
        whole
            .parse()
            .map_err(|_| UnitError::Invalid(format!("{what} overflow: {input:?}")))?
    };
    let frac_val: u128 = if frac.is_empty() {
        0
    } else {
        let mut padded = frac.to_string();
        while padded.len() < decimals as usize {
            padded.push('0');
        }
        padded
            .parse()
            .map_err(|_| UnitError::Invalid(format!("{what} overflow: {input:?}")))?
    };
    let total = whole_val
        .checked_mul(scale)
        .and_then(|v| v.checked_add(frac_val))
        .ok_or_else(|| UnitError::Invalid(format!("{what} overflow: {input:?}")))?;
    u64::try_from(total).map_err(|_| UnitError::Invalid(format!("{what} exceeds u64: {input:?}")))
}

pub fn format_scaled(value: u64, decimals: u32, min_fraction: usize) -> String {
    let base = 10u64.pow(decimals);
    let whole = value / base;
    if decimals == 0 {
        return whole.to_string();
    }
    let mut frac = format!("{:0width$}", value % base, width = decimals as usize);
    while frac.ends_with('0') {
        frac.pop();
    }
    while frac.len() < min_fraction {
        frac.push('0');
    }
    if frac.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{frac}")
    }
}

pub fn cents_to_ppm(cents: &str) -> Result<u32, UnitError> {
    let v = parse_decimal_u64(cents, 4, "price in cents")?;
    u32::try_from(v).map_err(|_| UnitError::Invalid("price out of u32 range".into()))
}

pub fn ppm_to_cents(ppm: u32) -> String {
    format_scaled(u64::from(ppm), 4, 0)
}

pub fn shares_to_micro(shares: &str) -> Result<u64, UnitError> {
    parse_decimal_u64(shares, 6, "shares")
}

pub fn micro_to_shares(micro: u64) -> String {
    format_scaled(micro, 6, 0)
}

pub fn dollars_to_micro(dollars: &str) -> Result<u64, UnitError> {
    parse_decimal_u64(dollars, 6, "dollars")
}

pub fn micro_to_dollars(micro: u64) -> String {
    format_scaled(micro, 6, 2)
}

pub fn price_problem(ppm: u32, tick_size: Option<u32>) -> Option<String> {
    if !(MIN_PRICE..=MAX_PRICE).contains(&ppm) {
        return Some(format!(
            "price must be between {MIN_PRICE} and {MAX_PRICE} ppm (0.1 to 99.9 cents)"
        ));
    }
    if !ppm.is_multiple_of(PRICE_GRID) {
        return Some("price must be a multiple of 1,000 ppm (0.1 cent)".into());
    }
    if let Some(tick) = tick_size
        && tick > 0
        && !ppm.is_multiple_of(tick)
    {
        return Some(format!("price must sit on the market's tick_size grid of {tick} ppm"));
    }
    None
}

pub fn amount_problem(amount: u64) -> Option<String> {
    if amount == 0 {
        return Some("amount must be positive".into());
    }
    if !amount.is_multiple_of(LOT) {
        return Some("amount must be a multiple of 1,000 micro-shares (0.001 share)".into());
    }
    None
}

pub fn fill_cost(amount: u64, price_ppm: u32) -> u64 {
    ((u128::from(amount) * u128::from(price_ppm)) / PPM) as u64
}

pub fn stake(side: Side, amount: u64, price_ppm: u32) -> u64 {
    match side {
        Side::Buy => fill_cost(amount, price_ppm),
        Side::Sell => fill_cost(amount, 1_000_000 - price_ppm),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_exact_units() {
        assert_eq!(cents_to_ppm("41").unwrap(), 410_000);
        assert_eq!(cents_to_ppm("40.1").unwrap(), 401_000);
        assert_eq!(ppm_to_cents(410_000), "41");
        assert_eq!(ppm_to_cents(401_000), "40.1");
        assert_eq!(shares_to_micro("2.062").unwrap(), 2_062_000);
        assert_eq!(micro_to_shares(2_062_000), "2.062");
        assert_eq!(dollars_to_micro("2.05").unwrap(), 2_050_000);
        assert_eq!(micro_to_dollars(2_050_000), "2.05");
        assert_eq!(fill_cost(5_000_000, 410_000), 2_050_000);
        assert_eq!(stake(Side::Sell, 2_000_000, 400_000), 1_200_000);
    }

    #[test]
    fn refuses_extra_precision() {
        assert!(cents_to_ppm("40.12345").is_err());
        assert!(shares_to_micro("1.0000001").is_err());
        assert!(dollars_to_micro("1.0000001").is_err());
    }
}
