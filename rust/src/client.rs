//! Async REST client for Tiny's four hosts (`trade`, `account`, `feed`, `catalog`).

use crate::bodies::{
    OrderBodyParams, cancel_all_body, cancel_market_body, cancel_order_body, cancel_orders_body,
    heartbeat_body, new_order_body, order_batch_body, set_heartbeat_window_body,
};
use crate::cred::ApiCredentials;
use crate::salt::SaltCounter;
use crate::signing::{CancelTerms, OrderSigner, OrderTerms};
use crate::units::{OrderKind, Side};
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde_json::Value;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const TRADE_URL: &str = "https://trade.tiny.xyz";
pub const ACCOUNT_URL: &str = "https://account.tiny.xyz";
pub const FEED_URL: &str = "https://feed.tiny.xyz";
pub const CATALOG_URL: &str = "https://api.tiny.xyz";

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("missing credentials or signer: {0}")]
    Config(String),
    #[error("http error: {0}")]
    Http(String),
    #[error("{method} {path}: {status} {reason}")]
    Api { method: String, path: String, status: u16, reason: String },
    #[error("{method} {path}: 401 {reason}")]
    Auth { method: String, path: String, reason: String },
    #[error("outcome unknown for {method} {path}: {detail}")]
    OutcomeUnknown { method: String, path: String, sent_body: String, detail: String },
    #[error("order rejected: {reason}")]
    Rejected { reason: String, mark: Option<u64>, uncertain: bool },
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("signing error: {0}")]
    Sign(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct CatalogMarket {
    pub id: u64,
    pub slug: Option<String>,
    pub title: Option<String>,
    pub status: Option<String>,
    pub tags: Option<Vec<String>>,
    #[serde(rename = "onchainMarketId")]
    pub onchain_market_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListMarketsPage {
    pub markets: Option<Vec<CatalogMarket>>,
    #[serde(rename = "nextCursor")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TopRow {
    pub market_id: String,
    pub best_bid: Option<u32>,
    pub best_ask: Option<u32>,
    pub mid: Option<u32>,
    pub last_trade_price: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TopPage {
    pub data: Vec<TopRow>,
    #[serde(default)]
    pub unproven: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MarketCard {
    pub market_id: String,
    pub state: String,
    pub trading_mode: Option<String>,
    pub tick_size: Option<u32>,
    pub fee_rate_bps: Option<u32>,
    pub fee_exponent: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MarketCardsPage {
    pub data: Vec<MarketCard>,
    #[serde(default)]
    pub unproven: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct OrderInput {
    pub market_id: String,
    pub side: Side,
    pub price: u32,
    pub amount: u64,
    pub kind: OrderKind,
    pub reduce_only: bool,
    pub deadline: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct AccountSnapshot {
    pub account: String,
    pub incarnation: String,
    pub event_seq: u64,
    pub orders: Vec<SnapshotOrder>,
    pub positions: std::collections::HashMap<String, i64>,
}

#[derive(Debug, Clone)]
pub struct SnapshotOrder {
    pub order_id: u64,
    pub market_id: String,
    pub side: Side,
    pub price: u32,
    pub amount: u64,
    pub remaining: u64,
}

pub struct TinyClient {
    http: Client,
    creds: Option<ApiCredentials>,
    signer: Option<OrderSigner>,
    wallet: Option<String>,
    salts: SaltCounter,
    offset_ms: AtomicI64,
    max_retries: usize,
}

impl TinyClient {
    pub fn new(
        creds: Option<ApiCredentials>,
        signer: Option<OrderSigner>,
        wallet: Option<String>,
    ) -> Result<Self, ClientError> {
        if let (Some(c), Some(s)) = (&creds, &signer)
            && c.address != s.address_hex()
        {
            return Err(ClientError::Config("TINY_SIGNER_KEY does not match TINY_ADDRESS".into()));
        }
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("tiny-engine-rs/0.1.0")
            .build()
            .map_err(|e| ClientError::Http(e.to_string()))?;
        Ok(Self {
            http,
            creds,
            signer,
            wallet: wallet.map(|w| w.to_lowercase()),
            salts: SaltCounter::new(None),
            offset_ms: AtomicI64::new(0),
            max_retries: 4,
        })
    }

    pub fn from_env() -> Result<Self, ClientError> {
        let addr = std::env::var("TINY_ADDRESS").ok().filter(|s| !s.is_empty());
        let key = std::env::var("TINY_API_KEY").ok().filter(|s| !s.is_empty());
        let sec = std::env::var("TINY_SECRET").ok().filter(|s| !s.is_empty());
        let creds = match (addr, key, sec) {
            (Some(a), Some(k), Some(s)) => {
                Some(ApiCredentials::new(&a, &k, &s).map_err(|e| ClientError::Config(e.to_string()))?)
            }
            _ => None,
        };
        let signer = match std::env::var("TINY_SIGNER_KEY").ok().filter(|s| !s.is_empty()) {
            Some(pk) => Some(OrderSigner::from_hex(&pk).map_err(|e| ClientError::Config(e.to_string()))?),
            None => None,
        };
        let wallet = std::env::var("TINY_WALLET").ok().filter(|s| !s.is_empty());
        Self::new(creds, signer, wallet)
    }

    pub fn can_sign(&self) -> bool {
        self.creds.is_some() && self.signer.is_some() && self.wallet.is_some()
    }

    pub fn credentials(&self) -> Option<&ApiCredentials> {
        self.creds.as_ref()
    }

    pub fn now_ms(&self) -> u64 {
        let local = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        (local + self.offset_ms.load(Ordering::Relaxed)).max(0) as u64
    }

    pub fn now_secs(&self) -> u64 {
        self.now_ms() / 1_000
    }

    pub async fn sync_clock(&self) -> Result<(i64, u64), ClientError> {
        let before = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        let text = self.get_text(TRADE_URL, "/v1/time", false).await?;
        let after = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        let v: Value = serde_json::from_str(&text).map_err(|e| ClientError::Protocol(e.to_string()))?;
        let venue = v["body"]["unix_ms"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(|| ClientError::Protocol("missing unix_ms in /v1/time".into()))?;
        let offset = venue - (before + after) / 2;
        self.offset_ms.store(offset, Ordering::Relaxed);
        Ok((offset, (after - before).max(0) as u64))
    }

    async fn get_text(&self, base: &str, path: &str, signed: bool) -> Result<String, ClientError> {
        let url = format!("{base}{path}");
        for attempt in 0..=self.max_retries {
            let mut req = self.http.request(Method::GET, &url).header("Accept", "application/json");
            if signed {
                let creds = self.creds.as_ref().ok_or_else(|| ClientError::Config("missing credentials".into()))?;
                req = req.header("X-Tiny-Cred", creds.cred_header(self.now_secs(), "GET", path, ""));
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.map_err(|e| ClientError::Http(e.to_string()))?;
                    if status.is_success() {
                        return Ok(text);
                    }
                    if (status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE)
                        && attempt < self.max_retries
                    {
                        tokio::time::sleep(Duration::from_millis(500 * (1 << attempt.min(4)))).await;
                        continue;
                    }
                    return Err(ClientError::Api {
                        method: "GET".into(),
                        path: path.into(),
                        status: status.as_u16(),
                        reason: extract_reason(&text, status.as_u16()),
                    });
                }
                Err(e) => {
                    if attempt == self.max_retries {
                        return Err(ClientError::Http(e.to_string()));
                    }
                    tokio::time::sleep(Duration::from_millis(500 * (1 << attempt.min(4)))).await;
                }
            }
        }
        Err(ClientError::Http("GET retries exhausted".into()))
    }

    async fn post_trade(&self, path: &str, body: String, is_batch: bool) -> Result<(u16, Value, bool), ClientError> {
        let creds = self.creds.as_ref().ok_or_else(|| ClientError::Config("missing credentials".into()))?;
        let url = format!("{TRADE_URL}{path}");
        let mut uncertain = false;
        let mut resynced = false;
        let mut attempt: usize = 0;

        loop {
            let header = creds.cred_header(self.now_secs(), "POST", path, &body);
            let resp = self
                .http
                .post(&url)
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .header("X-Tiny-Cred", header)
                .body(body.clone())
                .send()
                .await;

            match resp {
                Err(e) => {
                    uncertain = true;
                    if attempt >= self.max_retries {
                        return Err(ClientError::OutcomeUnknown {
                            method: "POST".into(),
                            path: path.into(),
                            sent_body: body,
                            detail: e.to_string(),
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(500 * (1 << attempt.min(4)))).await;
                    attempt += 1;
                }
                Ok(r) => {
                    let status = r.status().as_u16();
                    let text = r.text().await.map_err(|e| ClientError::Http(e.to_string()))?;
                    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    if status == 200 || status == 202 || (status == 422 && json["type"] == "order_batch_result") {
                        return Ok((status, json, uncertain));
                    }
                    let reason = extract_reason(&text, status);
                    if status == 401 && reason == "stale_timestamp" && !resynced {
                        resynced = true;
                        if self.sync_clock().await.is_err() {
                            return Err(ClientError::Auth { method: "POST".into(), path: path.into(), reason });
                        }
                        continue; // does not burn retry slot
                    }
                    if status == 401 {
                        return Err(ClientError::Auth { method: "POST".into(), path: path.into(), reason });
                    }
                    if status == 422 {
                        let mark = json["body"]["mark"].as_str().and_then(|s| s.parse::<u64>().ok());
                        return Err(ClientError::Rejected { reason, mark, uncertain });
                    }
                    if status == 429 || status >= 500 {
                        if status >= 500 && (status != 503 || is_batch) {
                            uncertain = true;
                        }
                        if attempt >= self.max_retries {
                            return if uncertain {
                                Err(ClientError::OutcomeUnknown {
                                    method: "POST".into(),
                                    path: path.into(),
                                    sent_body: body,
                                    detail: format!("HTTP {status}"),
                                })
                            } else {
                                Err(ClientError::Api { method: "POST".into(), path: path.into(), status, reason })
                            };
                        }
                        tokio::time::sleep(Duration::from_millis(500 * (1 << attempt.min(4)))).await;
                        attempt += 1;
                        continue;
                    }
                    return Err(ClientError::Api { method: "POST".into(), path: path.into(), status, reason });
                }
            }
        }
    }

    pub async fn list_all_markets(&self, status: &str, max_pages: usize) -> Result<Vec<CatalogMarket>, ClientError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..max_pages {
            let path = match &cursor {
                Some(c) => format!("/v1/silkroad/markets?status={status}&pageSize=100&cursor={c}"),
                None => format!("/v1/silkroad/markets?status={status}&pageSize=100"),
            };
            let text = self.get_text(CATALOG_URL, &path, false).await?;
            let page: ListMarketsPage = serde_json::from_str(&text).map_err(|e| ClientError::Protocol(e.to_string()))?;
            if let Some(markets) = page.markets {
                all.extend(markets);
            }
            match page.next_cursor {
                Some(c) if !c.is_empty() => cursor = Some(c),
                _ => break,
            }
        }
        Ok(all)
    }

    pub async fn tops(&self, market_ids: &[String]) -> Result<TopPage, ClientError> {
        let path = format!("/v1/top?market_id={}", market_ids.join(","));
        let text = self.get_text(FEED_URL, &path, false).await?;
        serde_json::from_str(&text).map_err(|e| ClientError::Protocol(e.to_string()))
    }

    pub async fn market_cards(&self, market_ids: &[String]) -> Result<MarketCardsPage, ClientError> {
        let path = format!("/v1/markets?market_id={}", market_ids.join(","));
        let text = self.get_text(FEED_URL, &path, false).await?;
        serde_json::from_str(&text).map_err(|e| ClientError::Protocol(e.to_string()))
    }

    pub async fn snapshot(&self) -> Result<AccountSnapshot, ClientError> {
        let text = self.get_text(ACCOUNT_URL, "/v1/snapshot", true).await?;
        parse_snapshot(&text)
    }

    fn require_signing(&self) -> Result<(&OrderSigner, &str, &str), ClientError> {
        let signer = self.signer.as_ref().ok_or_else(|| ClientError::Config("missing TINY_SIGNER_KEY".into()))?;
        let wallet = self.wallet.as_deref().ok_or_else(|| ClientError::Config("missing TINY_WALLET".into()))?;
        Ok((signer, wallet, signer.address_hex()))
    }

    fn build_order_frame(&self, input: &OrderInput) -> Result<(u64, String), ClientError> {
        let (signer, wallet, account) = self.require_signing()?;
        let salt = self.salts.next(self.now_ms());
        let deadline = input.deadline.unwrap_or(match input.kind {
            OrderKind::Gtc | OrderKind::PostOnly => 0,
            OrderKind::Gtd => self.now_secs() + 600,
            _ => self.now_secs() + 300,
        });
        let market_id = input.market_id.to_lowercase();
        let terms = OrderTerms {
            market_id: market_id.clone(),
            side: input.side,
            reduce_only: input.reduce_only,
            price: input.price,
            amount: input.amount,
            kind: input.kind,
            salt,
            deadline,
        };
        let sig = signer.sign_order(wallet, &terms).map_err(|e| ClientError::Sign(e.to_string()))?;
        let body = new_order_body(&OrderBodyParams {
            account,
            market_id: &market_id,
            side: input.side,
            reduce_only: input.reduce_only,
            price: input.price,
            amount: input.amount,
            kind: input.kind,
            salt,
            deadline,
            sig: &sig,
        })
        .map_err(|e| ClientError::Config(e.to_string()))?;
        Ok((salt, body))
    }

    pub async fn place_order(&self, input: &OrderInput) -> Result<String, ClientError> {
        let (_, body) = self.build_order_frame(input)?;
        match self.post_trade("/v1/orders", body, false).await {
            Ok((_, json, _)) => Ok(json["body"]["order_id"].as_str().unwrap_or_default().to_string()),
            Err(ClientError::Rejected { reason, uncertain: true, .. }) if reason == "salt_reused" => {
                Ok("accepted_earlier".into())
            }
            Err(ClientError::Rejected { reason, mark: Some(m), uncertain: false }) if reason == "salt_too_old" => {
                self.salts.raise(m);
                let (_, retry_body) = self.build_order_frame(input)?;
                let (_, json, _) = self.post_trade("/v1/orders", retry_body, false).await?;
                Ok(json["body"]["order_id"].as_str().unwrap_or_default().to_string())
            }
            Err(e) => Err(e),
        }
    }

    pub async fn place_batch(&self, inputs: &[OrderInput]) -> Result<Value, ClientError> {
        let mut frames = Vec::with_capacity(inputs.len());
        for input in inputs {
            let (_, frame) = self.build_order_frame(input)?;
            frames.push(frame);
        }
        let body = order_batch_body(&frames).map_err(|e| ClientError::Config(e.to_string()))?;
        let (_, json, _) = self.post_trade("/v1/orders/batch", body, true).await?;
        Ok(json)
    }

    pub async fn cancel_order(&self, market_id: &str, order_id: u64) -> Result<(), ClientError> {
        let (signer, wallet, account) = self.require_signing()?;
        let market_id = market_id.to_lowercase();
        let salt = self.salts.next(self.now_ms());
        let deadline = self.now_secs() + 120;
        let sig = signer
            .sign_cancel(wallet, &CancelTerms::CancelOrder { market_id: market_id.clone(), order_id, salt, deadline })
            .map_err(|e| ClientError::Sign(e.to_string()))?;
        let body = cancel_order_body(account, &market_id, order_id, salt, deadline, &sig)
            .map_err(|e| ClientError::Config(e.to_string()))?;
        self.post_trade("/v1/orders/cancel", body, false).await.map(|_| ())
    }

    pub async fn cancel_orders(&self, market_id: &str, order_ids: &[u64]) -> Result<(), ClientError> {
        let (signer, wallet, account) = self.require_signing()?;
        let market_id = market_id.to_lowercase();
        let salt = self.salts.next(self.now_ms());
        let deadline = self.now_secs() + 120;
        let sig = signer
            .sign_cancel(wallet, &CancelTerms::CancelOrders { market_id: market_id.clone(), order_ids: order_ids.to_vec(), salt, deadline })
            .map_err(|e| ClientError::Sign(e.to_string()))?;
        let body = cancel_orders_body(account, &market_id, order_ids, salt, deadline, &sig)
            .map_err(|e| ClientError::Config(e.to_string()))?;
        self.post_trade("/v1/orders/cancel-batch", body, false).await.map(|_| ())
    }

    pub async fn cancel_market(&self, market_id: &str, side: Option<Side>) -> Result<(), ClientError> {
        let (signer, wallet, account) = self.require_signing()?;
        let market_id = market_id.to_lowercase();
        let salt = self.salts.next(self.now_ms());
        let deadline = self.now_secs() + 120;
        let sig = signer
            .sign_cancel(wallet, &CancelTerms::CancelMarket { market_id: market_id.clone(), side, salt, deadline })
            .map_err(|e| ClientError::Sign(e.to_string()))?;
        let body = cancel_market_body(account, &market_id, side, salt, deadline, &sig)
            .map_err(|e| ClientError::Config(e.to_string()))?;
        self.post_trade("/v1/orders/cancel-market", body, false).await.map(|_| ())
    }

    pub async fn cancel_all(&self, side: Option<Side>) -> Result<(), ClientError> {
        let (signer, wallet, account) = self.require_signing()?;
        let salt = self.salts.next(self.now_ms());
        let deadline = self.now_secs() + 120;
        let sig = signer
            .sign_cancel(wallet, &CancelTerms::CancelAll { side, salt, deadline })
            .map_err(|e| ClientError::Sign(e.to_string()))?;
        let body = cancel_all_body(account, side, salt, deadline, &sig)
            .map_err(|e| ClientError::Config(e.to_string()))?;
        self.post_trade("/v1/orders/cancel-all", body, false).await.map(|_| ())
    }

    pub async fn set_heartbeat_window(&self, window_ms: u32) -> Result<(), ClientError> {
        let (signer, wallet, account) = self.require_signing()?;
        let salt = self.salts.next(self.now_ms());
        let consent_sig: Option<(u64, String)> = if window_ms == 0 {
            None
        } else {
            let deadline = self.now_secs() + 120;
            let sig = signer
                .sign_cancel(wallet, &CancelTerms::HeartbeatWindow { window_ms, salt, deadline })
                .map_err(|e| ClientError::Sign(e.to_string()))?;
            Some((deadline, sig))
        };
        let body = set_heartbeat_window_body(
            account,
            salt,
            window_ms,
            consent_sig.as_ref().map(|(d, s)| (*d, s.as_str())),
        )
        .map_err(|e| ClientError::Config(e.to_string()))?;
        self.post_trade("/v1/heartbeat/window", body, false).await.map(|_| ())
    }

    pub async fn heartbeat(&self) -> Result<(), ClientError> {
        let creds = self.creds.as_ref().ok_or_else(|| ClientError::Config("missing credentials".into()))?;
        let salt = self.salts.next(self.now_ms());
        let body = heartbeat_body(&creds.address, salt).map_err(|e| ClientError::Config(e.to_string()))?;
        self.post_trade("/v1/heartbeat", body, false).await.map(|_| ())
    }
}

fn extract_reason(text: &str, status: u16) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| {
            v["error"]
                .as_str()
                .or_else(|| v["body"]["reason"].as_str())
                .or_else(|| v["type"].as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("http_{status}"))
}

fn parse_snapshot(ndjson: &str) -> Result<AccountSnapshot, ClientError> {
    let mut orders = Vec::new();
    let mut account = String::new();
    let mut incarnation = "0".to_string();
    let mut event_seq = 0u64;
    let mut saw_begin = false;
    let mut saw_end = false;

    for raw in ndjson.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).map_err(|e| ClientError::Protocol(e.to_string()))?;
        match v["type"].as_str() {
            Some("snapshot_begin") => saw_begin = true,
            Some("snapshot_order") => {
                let b = &v["body"];
                let side = if b["side"] == "sell" { Side::Sell } else { Side::Buy };
                orders.push(SnapshotOrder {
                    order_id: b["order_id"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
                    market_id: b["market_id"].as_str().unwrap_or_default().to_lowercase(),
                    side,
                    price: b["price"].as_u64().unwrap_or(0) as u32,
                    amount: b["amount"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
                    remaining: b["remaining"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
                });
            }
            Some("snapshot_end") => {
                saw_end = true;
                let b = &v["body"];
                account = b["account"].as_str().unwrap_or_default().to_lowercase();
                incarnation = b["incarnation"].as_str().unwrap_or("0").to_string();
                event_seq = b["event_seq"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            _ => {}
        }
    }

    if !saw_begin || !saw_end {
        return Err(ClientError::Protocol("incomplete snapshot".into()));
    }

    Ok(AccountSnapshot {
        account,
        incarnation,
        event_seq,
        orders,
        positions: std::collections::HashMap::new(),
    })
}
