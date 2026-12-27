//! Exact-bytes JSON request builders matching Tiny's strict trading-host parser.

use crate::units::{OrderKind, Side};
use std::collections::HashSet;
use thiserror::Error;

pub const MAX_BODY_BYTES: usize = 1082;
pub const MAX_BATCH_BODY_BYTES: usize = 7257;

#[derive(Debug, Error)]
pub enum BodyError {
    #[error("{0}")]
    Invalid(String),
}

fn check_hex(field: &str, value: &str, hex_len: usize) -> Result<(), BodyError> {
    let ok = value.len() == 2 + hex_len
        && value.starts_with("0x")
        && value[2..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !ok {
        return Err(BodyError::Invalid(format!("{field} must be 0x + {hex_len} lowercase hex digits")));
    }
    Ok(())
}

fn check_fit(body: String, limit: usize) -> Result<String, BodyError> {
    if body.len() > limit {
        return Err(BodyError::Invalid(format!("body is {} bytes, over limit {limit}", body.len())));
    }
    Ok(body)
}

fn side_or_null(side: Option<Side>) -> String {
    match side {
        None => "null".into(),
        Some(s) => format!(r#""{}""#, s.as_str()),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OrderBodyParams<'a> {
    pub account: &'a str,
    pub market_id: &'a str,
    pub side: Side,
    pub reduce_only: bool,
    pub price: u32,
    pub amount: u64,
    pub kind: OrderKind,
    pub salt: u64,
    pub deadline: u64,
    pub sig: &'a str,
}

pub fn new_order_body(p: &OrderBodyParams<'_>) -> Result<String, BodyError> {
    check_hex("account", p.account, 40)?;
    check_hex("market_id", p.market_id, 64)?;
    check_hex("sig", p.sig, 130)?;
    if !(1_000..=999_000).contains(&p.price) || !p.price.is_multiple_of(1_000) {
        return Err(BodyError::Invalid(format!("bad price: {}", p.price)));
    }
    if p.amount == 0 || !p.amount.is_multiple_of(1_000) {
        return Err(BodyError::Invalid(format!("bad amount: {}", p.amount)));
    }
    if p.salt == 0 {
        return Err(BodyError::Invalid("salt must be nonzero".into()));
    }
    let body = format!(
        r#"{{"type":"new_order","body":{{"kind":"{}","order":{{"account":"{}","market_id":"{}","side":"{}","reduce_only":{},"price":{},"amount":"{}","salt":"{}","deadline":"{}"}},"sig":"{}"}}}}"#,
        p.kind.as_str(),
        p.account,
        p.market_id,
        p.side.as_str(),
        p.reduce_only,
        p.price,
        p.amount,
        p.salt,
        p.deadline,
        p.sig
    );
    check_fit(body, MAX_BODY_BYTES)
}

pub fn order_batch_body(frames: &[String]) -> Result<String, BodyError> {
    if frames.is_empty() || frames.len() > 15 {
        return Err(BodyError::Invalid("batch takes 1..=15 orders".into()));
    }
    let mut salts = HashSet::with_capacity(frames.len());
    for frame in frames {
        if !frame.starts_with(r#"{"type":"new_order","body":"#) {
            return Err(BodyError::Invalid("batch member must be new_order frame".into()));
        }
        let salt = frame
            .split(r#""salt":""#)
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .ok_or_else(|| BodyError::Invalid("batch member missing salt".into()))?;
        if !salts.insert(salt) {
            return Err(BodyError::Invalid(format!("duplicate salt in batch: {salt}")));
        }
    }
    check_fit(format!(r#"{{"type":"order_batch","body":{{"orders":[{}]}}}}"#, frames.join(",")), MAX_BATCH_BODY_BYTES)
}

pub fn cancel_order_body(
    account: &str,
    market_id: &str,
    order_id: u64,
    salt: u64,
    deadline: u64,
    sig: &str,
) -> Result<String, BodyError> {
    check_hex("account", account, 40)?;
    check_hex("market_id", market_id, 64)?;
    check_hex("sig", sig, 130)?;
    if order_id == 0 || salt == 0 || deadline == 0 {
        return Err(BodyError::Invalid("order_id, salt, and deadline must be nonzero".into()));
    }
    check_fit(
        format!(
            r#"{{"type":"cancel_order","body":{{"account":"{}","market_id":"{}","order_id":"{}","salt":"{}","deadline":"{}","sig":"{}"}}}}"#,
            account, market_id, order_id, salt, deadline, sig
        ),
        MAX_BODY_BYTES,
    )
}

pub fn cancel_orders_body(
    account: &str,
    market_id: &str,
    order_ids: &[u64],
    salt: u64,
    deadline: u64,
    sig: &str,
) -> Result<String, BodyError> {
    check_hex("account", account, 40)?;
    check_hex("market_id", market_id, 64)?;
    check_hex("sig", sig, 130)?;
    if order_ids.is_empty() || order_ids.len() > 16 {
        return Err(BodyError::Invalid("cancel batch takes 1..=16 order ids".into()));
    }
    if salt == 0 || deadline == 0 {
        return Err(BodyError::Invalid("salt and deadline must be nonzero".into()));
    }
    let mut seen = HashSet::with_capacity(order_ids.len());
    let mut quoted = Vec::with_capacity(order_ids.len());
    for &id in order_ids {
        if id == 0 || !seen.insert(id) {
            return Err(BodyError::Invalid("order ids must be nonzero and distinct".into()));
        }
        quoted.push(format!(r#""{id}""#));
    }
    check_fit(
        format!(
            r#"{{"type":"cancel_orders","body":{{"account":"{}","market_id":"{}","order_ids":[{}],"salt":"{}","deadline":"{}","sig":"{}"}}}}"#,
            account,
            market_id,
            quoted.join(","),
            salt,
            deadline,
            sig
        ),
        MAX_BODY_BYTES,
    )
}

pub fn cancel_market_body(
    account: &str,
    market_id: &str,
    side: Option<Side>,
    salt: u64,
    deadline: u64,
    sig: &str,
) -> Result<String, BodyError> {
    check_hex("account", account, 40)?;
    check_hex("market_id", market_id, 64)?;
    check_hex("sig", sig, 130)?;
    if salt == 0 || deadline == 0 {
        return Err(BodyError::Invalid("salt and deadline must be nonzero".into()));
    }
    check_fit(
        format!(
            r#"{{"type":"cancel_market","body":{{"account":"{}","market_id":"{}","side":{},"salt":"{}","deadline":"{}","sig":"{}"}}}}"#,
            account,
            market_id,
            side_or_null(side),
            salt,
            deadline,
            sig
        ),
        MAX_BODY_BYTES,
    )
}

pub fn cancel_all_body(
    account: &str,
    side: Option<Side>,
    salt: u64,
    deadline: u64,
    sig: &str,
) -> Result<String, BodyError> {
    check_hex("account", account, 40)?;
    check_hex("sig", sig, 130)?;
    if salt == 0 || deadline == 0 {
        return Err(BodyError::Invalid("salt and deadline must be nonzero".into()));
    }
    check_fit(
        format!(
            r#"{{"type":"cancel_all","body":{{"account":"{}","side":{},"salt":"{}","deadline":"{}","sig":"{}"}}}}"#,
            account,
            side_or_null(side),
            salt,
            deadline,
            sig
        ),
        MAX_BODY_BYTES,
    )
}

pub fn heartbeat_body(account: &str, salt: u64) -> Result<String, BodyError> {
    check_hex("account", account, 40)?;
    if salt == 0 {
        return Err(BodyError::Invalid("salt must be nonzero".into()));
    }
    check_fit(
        format!(r#"{{"type":"heartbeat","body":{{"salt":"{}","account":"{}"}}}}"#, salt, account),
        MAX_BODY_BYTES,
    )
}

pub fn set_heartbeat_window_body(
    account: &str,
    salt: u64,
    window_ms: u32,
    consent: Option<(u64, &str)>,
) -> Result<String, BodyError> {
    check_hex("account", account, 40)?;
    if salt == 0 {
        return Err(BodyError::Invalid("salt must be nonzero".into()));
    }
    if !(window_ms == 0 || (3_000..=600_000).contains(&window_ms)) {
        return Err(BodyError::Invalid("window_ms must be 0 or 3000..=600000".into()));
    }
    let consent_json = match (window_ms, consent) {
        (0, None) => "null".to_string(),
        (0, Some(_)) => return Err(BodyError::Invalid("disarm carries consent null".into())),
        (_, None) => return Err(BodyError::Invalid("arming window requires consent".into())),
        (_, Some((deadline, sig))) => {
            if deadline == 0 {
                return Err(BodyError::Invalid("consent deadline must be nonzero".into()));
            }
            check_hex("sig", sig, 130)?;
            format!(r#"{{"deadline":"{}","sig":"{}"}}"#, deadline, sig)
        }
    };
    check_fit(
        format!(
            r#"{{"type":"set_heartbeat_window","body":{{"salt":"{}","account":"{}","window_ms":{},"consent":{}}}}}"#,
            salt, account, window_ms, consent_json
        ),
        MAX_BODY_BYTES,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDR: &str = "0x1a642f0e3c3af545e7acbd38b07251b3990914f1";
    const MARKET: &str = "0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065";
    const ORDER_SIG: &str = "0x97fe83afcac2d3ae4bd62ab488baccdad35aa0da0147a236acdd6b68e93836e64af966d66571cdbd8e189e74b11aeadde9c5b536327d862c2752b44aa41d9e9a1b";
    const CANCEL_SIG: &str = "0x4dc663d360241ef25209784b946fe02fd86a29d09c46e78f8cebadb82702b3c037a7d7aee3abcfe945c7710500d5bb341e677b5f0ab5d3b7c437f5358414d6f11b";
    const DOC_ACC: &str = "0x7377d554604e4d1cbe2f096fd7c2c6fa80033557";

    #[test]
    fn reproduces_exact_doc_bodies() {
        assert_eq!(
            new_order_body(&OrderBodyParams {
                account: ADDR,
                market_id: MARKET,
                side: Side::Buy,
                reduce_only: false,
                price: 410_000,
                amount: 5_000_000,
                kind: OrderKind::Gtc,
                salt: 1_797_970_611_185_000_000,
                deadline: 0,
                sig: ORDER_SIG,
            }).unwrap(),
            r#"{"type":"new_order","body":{"kind":"gtc","order":{"account":"0x1a642f0e3c3af545e7acbd38b07251b3990914f1","market_id":"0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065","side":"buy","reduce_only":false,"price":410000,"amount":"5000000","salt":"1797970611185000000","deadline":"0"},"sig":"0x97fe83afcac2d3ae4bd62ab488baccdad35aa0da0147a236acdd6b68e93836e64af966d66571cdbd8e189e74b11aeadde9c5b536327d862c2752b44aa41d9e9a1b"}}"#
        );
        assert_eq!(
            cancel_order_body(ADDR, MARKET, 281_474_976_710_663, 1_797_970_611_185_000_001, 1_797_970_731, CANCEL_SIG).unwrap(),
            r#"{"type":"cancel_order","body":{"account":"0x1a642f0e3c3af545e7acbd38b07251b3990914f1","market_id":"0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065","order_id":"281474976710663","salt":"1797970611185000001","deadline":"1797970731","sig":"0x4dc663d360241ef25209784b946fe02fd86a29d09c46e78f8cebadb82702b3c037a7d7aee3abcfe945c7710500d5bb341e677b5f0ab5d3b7c437f5358414d6f11b"}}"#
        );
        assert_eq!(
            heartbeat_body(DOC_ACC, 8).unwrap(),
            r#"{"type":"heartbeat","body":{"salt":"8","account":"0x7377d554604e4d1cbe2f096fd7c2c6fa80033557"}}"#
        );
        assert_eq!(
            set_heartbeat_window_body(DOC_ACC, 9, 0, None).unwrap(),
            r#"{"type":"set_heartbeat_window","body":{"salt":"9","account":"0x7377d554604e4d1cbe2f096fd7c2c6fa80033557","window_ms":0,"consent":null}}"#
        );
    }
}
