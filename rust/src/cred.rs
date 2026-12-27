//! `X-Tiny-Cred` HMAC-SHA256 request signing and user WS auth frame.
//! Decodes the 32-byte API secret once at construction for zero-allocation hot-path signing.

use base64::{Engine as _, engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD}};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use thiserror::Error;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Error)]
pub enum CredError {
    #[error("TINY_ADDRESS must be 0x and 40 hex digits")]
    BadAddress,
    #[error("TINY_API_KEY must be a lowercase UUID")]
    BadApiKey,
    #[error("TINY_SECRET must be base64url encoding 32 bytes")]
    BadSecret,
}

#[derive(Clone)]
pub struct ApiCredentials {
    pub address: String,
    pub api_key: String,
    secret_bytes: [u8; 32],
}

impl ApiCredentials {
    pub fn new(address: &str, api_key: &str, secret_b64url: &str) -> Result<Self, CredError> {
        let addr_ok = address.len() == 42
            && address.starts_with("0x")
            && address[2..].bytes().all(|b| b.is_ascii_hexdigit());
        if !addr_ok {
            return Err(CredError::BadAddress);
        }
        let uuid_ok = api_key.len() == 36
            && api_key
                .bytes()
                .enumerate()
                .all(|(i, b)| match i {
                    8 | 13 | 18 | 23 => b == b'-',
                    _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
                });
        if !uuid_ok {
            return Err(CredError::BadApiKey);
        }
        let secret_bytes = decode_secret(secret_b64url)?;
        Ok(Self {
            address: address.to_lowercase(),
            api_key: api_key.to_string(),
            secret_bytes,
        })
    }

    pub fn sign_request(&self, timestamp_secs: u64, method: &str, path: &str, body: &str) -> String {
        let clean_path = path.split('?').next().unwrap_or(path);
        let mut mac = HmacSha256::new_from_slice(&self.secret_bytes).expect("32-byte key is valid");
        mac.update(timestamp_secs.to_string().as_bytes());
        mac.update(b"\n");
        mac.update(method.to_ascii_uppercase().as_bytes());
        mac.update(b"\n");
        mac.update(clean_path.as_bytes());
        mac.update(b"\n");
        mac.update(body.as_bytes());
        URL_SAFE.encode(mac.finalize().into_bytes())
    }

    pub fn cred_header(&self, timestamp_secs: u64, method: &str, path: &str, body: &str) -> String {
        let sig = self.sign_request(timestamp_secs, method, path, body);
        format!("key {} {} {} {}", self.address, self.api_key, timestamp_secs, sig)
    }

    pub fn user_auth_message(&self, timestamp_secs: u64) -> String {
        let sig = self.sign_request(timestamp_secs, "GET", "/v1/ws/user", "");
        format!(
            r#"{{"auth":{{"address":"{}","apiKey":"{}","signature":"{}","timestamp":{}}},"type":"user"}}"#,
            self.address, self.api_key, sig, timestamp_secs
        )
    }
}

pub fn decode_secret(secret: &str) -> Result<[u8; 32], CredError> {
    let trimmed = secret.trim();
    let decoded = URL_SAFE
        .decode(trimmed)
        .or_else(|_| URL_SAFE_NO_PAD.decode(trimmed))
        .map_err(|_| CredError::BadSecret)?;
    decoded.try_into().map_err(|_| CredError::BadSecret)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=";
    const ADDR: &str = "0x7377d554604e4d1cbe2f096fd7c2c6fa80033557";
    const KEY: &str = "7d2e4f10-3b9a-4c6e-8f21-5a7b9c0d1e2f";

    #[test]
    fn reproduces_hmac_vectors_and_header() {
        let creds = ApiCredentials::new(ADDR, KEY, SECRET).unwrap();
        assert_eq!(
            creds.sign_request(1_700_000_000, "GET", "/v1/orders", ""),
            "9aRvmdO4vVpJ1tigYsea45VnDxnjlk3ZvtM6XvkfpwY="
        );
        assert_eq!(
            creds.sign_request(1_700_000_000, "GET", "/v1/orders?limit=5&after=9", ""),
            "9aRvmdO4vVpJ1tigYsea45VnDxnjlk3ZvtM6XvkfpwY="
        );
        assert_eq!(
            creds.sign_request(1_700_000_000, "POST", "/v1/orders", r#"{"type":"new_order","body":{"account":"0x11"}}"#),
            "K3_HCZ78TtQWc37M_5kVxAGyOpHyJK5p2Y4pGNi7uqk="
        );
        assert_eq!(
            creds.cred_header(1_700_000_000, "GET", "/v1/orders", ""),
            "key 0x7377d554604e4d1cbe2f096fd7c2c6fa80033557 7d2e4f10-3b9a-4c6e-8f21-5a7b9c0d1e2f 1700000000 9aRvmdO4vVpJ1tigYsea45VnDxnjlk3ZvtM6XvkfpwY="
        );
    }

    #[test]
    fn rejects_bad_credentials() {
        assert!(ApiCredentials::new("0x123", KEY, SECRET).is_err());
        assert!(ApiCredentials::new(ADDR, "BAD-UUID", SECRET).is_err());
        assert!(ApiCredentials::new(ADDR, KEY, "c2hvcnQ=").is_err());
    }
}
