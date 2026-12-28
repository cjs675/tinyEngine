//! Typed environment configuration loader with conservative live defaults.

use crate::risk::RiskLimits;
use crate::units::{cents_to_ppm, dollars_to_micro, shares_to_micro};
use std::collections::HashSet;
use std::env;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub strategy: String,
    pub dry_run: bool,
    pub markets: Vec<String>,
    pub order_size: u64,
    pub half_spread_ppm: i64,
    pub skew_per_share_ppm: i64,
    pub requote_threshold_ticks: u32,
    pub min_requote_ms: u64,
    pub heartbeat_window_ms: u32,
    pub heartbeat_interval_ms: u64,
    pub risk: RiskLimits,
}

fn env_or(name: &str, default: &str) -> String {
    env::var(name).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| default.into())
}

fn int_env(name: &str, default: u64, min: u64, max: u64) -> Result<u64, ConfigError> {
    let raw = env_or(name, &default.to_string());
    let val: u64 = raw.parse().map_err(|_| ConfigError::Invalid(format!("{name} must be an integer, got {raw:?}")))?;
    if val < min || val > max {
        return Err(ConfigError::Invalid(format!("{name} must be {min}..={max}, got {val}")));
    }
    Ok(val)
}

impl EngineConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let raw_markets = env_or("TINY_MM_MARKETS", "");
        let markets: Vec<String> = raw_markets
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if markets.is_empty() {
            return Err(ConfigError::Invalid("TINY_MM_MARKETS must list at least one 0x market_id".into()));
        }
        if markets.len() > 24 {
            return Err(ConfigError::Invalid("TINY_MM_MARKETS supports at most 24 markets".into()));
        }
        let mut seen = HashSet::new();
        for m in &markets {
            if m.len() != 66 || !m.starts_with("0x") || !m[2..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                return Err(ConfigError::Invalid(format!("invalid market_id: {m}")));
            }
            if !seen.insert(m.as_str()) {
                return Err(ConfigError::Invalid(format!("duplicate market_id: {m}")));
            }
        }

        let order_size = shares_to_micro(&env_or("TINY_MM_ORDER_SHARES", "5")).map_err(|e| ConfigError::Invalid(e.to_string()))?;
        if order_size < 5_000_000 {
            return Err(ConfigError::Invalid("TINY_MM_ORDER_SHARES must be >= 5".into()));
        }
        let half_spread_ppm = i64::from(cents_to_ppm(&env_or("TINY_MM_HALF_SPREAD_CENTS", "2")).map_err(|e| ConfigError::Invalid(e.to_string()))?);
        let skew_per_share_ppm = i64::from(cents_to_ppm(&env_or("TINY_MM_SKEW_CENTS_PER_SHARE", "0.2")).map_err(|e| ConfigError::Invalid(e.to_string()))?);
        let max_order_shares = shares_to_micro(&env_or("TINY_MM_MAX_ORDER_SHARES", "10")).map_err(|e| ConfigError::Invalid(e.to_string()))?;
        if max_order_shares < order_size {
            return Err(ConfigError::Invalid("TINY_MM_MAX_ORDER_SHARES must be >= TINY_MM_ORDER_SHARES".into()));
        }
        let max_order_usd = dollars_to_micro(&env_or("TINY_MM_MAX_ORDER_USD", "5")).map_err(|e| ConfigError::Invalid(e.to_string()))?;
        let max_inventory_shares = i64::try_from(
            shares_to_micro(&env_or("TINY_MM_MAX_INVENTORY_SHARES", "20")).map_err(|e| ConfigError::Invalid(e.to_string()))?,
        )
        .map_err(|_| ConfigError::Invalid("TINY_MM_MAX_INVENTORY_SHARES out of range".into()))?;

        let requote_threshold_ticks = int_env("TINY_MM_REQUOTE_TICKS", 1, 0, 100)? as u32;
        let min_requote_ms = int_env("TINY_MM_MIN_REQUOTE_MS", 150, 0, 60_000)?;
        let heartbeat_window_ms = int_env("TINY_MM_HEARTBEAT_WINDOW_MS", 30_000, 3_000, 600_000)? as u32;
        let heartbeat_interval_ms = int_env(
            "TINY_MM_HEARTBEAT_INTERVAL_MS",
            u64::from(heartbeat_window_ms / 3),
            1_000,
            u64::from(heartbeat_window_ms - 1_000),
        )?;
        let max_open_orders_per_market = int_env("TINY_MM_MAX_OPEN_ORDERS", 4, 1, 20)? as usize;
        let max_consecutive_errors = int_env("TINY_MM_MAX_ERRORS", 5, 1, 100)? as u32;
        let max_stale_book_ms = int_env("TINY_MM_MAX_STALE_BOOK_MS", 15_000, 1_000, 300_000)?;

        let strategy = env_or("TINY_MM_STRATEGY", "basic_mm");
        let dry_run = matches!(env_or("TINY_MM_DRY_RUN", "0").to_ascii_lowercase().as_str(), "1" | "true" | "yes");

        Ok(Self {
            strategy,
            dry_run,
            markets,
            order_size,
            half_spread_ppm,
            skew_per_share_ppm,
            requote_threshold_ticks,
            min_requote_ms,
            heartbeat_window_ms,
            heartbeat_interval_ms,
            risk: RiskLimits {
                max_order_shares,
                max_order_usd,
                max_inventory_shares,
                max_open_orders_per_market,
                max_consecutive_errors,
                max_stale_book_ms,
            },
        })
    }
}
