//! Local JSON market store (`data/markets.json`) for fast lookup, search, and sync.

use crate::client::TinyClient;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_MARKETS_FILE: &str = "data/markets.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketRecord {
    pub market_id: String,
    pub catalog_id: Option<u64>,
    pub slug: Option<String>,
    pub title: Option<String>,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub state: Option<String>,
    pub trading_mode: Option<String>,
    pub tick_size: Option<u32>,
    pub fee_rate_bps: Option<u32>,
    pub fee_exponent: Option<u32>,
    pub best_bid: Option<u32>,
    pub best_ask: Option<u32>,
    pub spread_ppm: Option<u32>,
    pub last_trade_price: Option<u32>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoreFile {
    updated_at_ms: u64,
    count: usize,
    markets: Vec<MarketRecord>,
}

pub struct MarketStore {
    pub path: PathBuf,
    by_id: HashMap<String, MarketRecord>,
    by_slug: HashMap<String, String>,
}

impl MarketStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            by_id: HashMap::new(),
            by_slug: HashMap::new(),
        }
    }

    pub fn load(&mut self) -> Result<bool, String> {
        if !self.path.exists() {
            return Ok(false);
        }
        let text = fs::read_to_string(&self.path).map_err(|e| e.to_string())?;
        let parsed: StoreFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        self.by_id.clear();
        self.by_slug.clear();
        for m in parsed.markets {
            self.upsert(m);
        }
        Ok(true)
    }

    pub fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let payload = StoreFile {
            updated_at_ms: now_ms,
            count: self.by_id.len(),
            markets: self.list(false, None),
        };
        let tmp = format!("{}.tmp", self.path.display());
        let json = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        fs::write(&tmp, format!("{json}\n")).map_err(|e| e.to_string())?;
        fs::rename(&tmp, Path::new(&self.path)).map_err(|e| e.to_string())
    }

    pub fn upsert(&mut self, mut rec: MarketRecord) {
        rec.market_id = rec.market_id.to_lowercase();
        if let Some(slug) = &rec.slug {
            self.by_slug.insert(slug.to_lowercase(), rec.market_id.clone());
        }
        self.by_id.insert(rec.market_id.clone(), rec);
    }

    pub fn get(&self, id_or_slug: &str) -> Option<&MarketRecord> {
        let key = id_or_slug.trim().to_lowercase();
        self.by_id.get(&key).or_else(|| self.by_slug.get(&key).and_then(|id| self.by_id.get(id)))
    }

    pub fn list(&self, quoted_only: bool, limit: Option<usize>) -> Vec<MarketRecord> {
        let mut rows: Vec<MarketRecord> = self
            .by_id
            .values()
            .filter(|m| !quoted_only || (m.best_bid.is_some() && m.best_ask.is_some()))
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            let aq = a.best_bid.is_some() && a.best_ask.is_some();
            let bq = b.best_bid.is_some() && b.best_ask.is_some();
            bq.cmp(&aq)
                .then_with(|| a.spread_ppm.unwrap_or(u32::MAX).cmp(&b.spread_ppm.unwrap_or(u32::MAX)))
                .then_with(|| a.slug.as_deref().unwrap_or(&a.market_id).cmp(b.slug.as_deref().unwrap_or(&b.market_id)))
        });
        if let Some(n) = limit {
            rows.truncate(n);
        }
        rows
    }

    pub fn search(&self, query: &str, limit: Option<usize>) -> Vec<MarketRecord> {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
        if words.is_empty() {
            return self.list(false, limit);
        }
        let mut rows: Vec<MarketRecord> = self
            .list(false, None)
            .into_iter()
            .filter(|m| {
                let hay = format!(
                    "{} {} {} {}",
                    m.market_id,
                    m.slug.as_deref().unwrap_or(""),
                    m.title.as_deref().unwrap_or(""),
                    m.tags.join(" ")
                )
                .to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .collect();
        if let Some(n) = limit {
            rows.truncate(n);
        }
        rows
    }

    pub async fn sync(&mut self, client: &TinyClient, status: &str, include_live: bool) -> Result<(usize, usize), String> {
        let catalog = client.list_all_markets(status, 50).await.map_err(|e| e.to_string())?;
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let ids: Vec<String> = catalog
            .iter()
            .filter_map(|m| m.onchain_market_id.as_deref().map(str::to_lowercase))
            .collect();

        let mut tops = HashMap::new();
        let mut cards = HashMap::new();
        if include_live {
            for batch in ids.chunks(64) {
                if let Ok(page) = client.tops(batch).await {
                    for t in page.data {
                        tops.insert(t.market_id.to_lowercase(), t);
                    }
                }
                if let Ok(page) = client.market_cards(batch).await {
                    for c in page.data {
                        cards.insert(c.market_id.to_lowercase(), c);
                    }
                }
            }
        }

        let mut synced = 0;
        for m in catalog {
            let Some(raw_id) = m.onchain_market_id else { continue };
            let id = raw_id.to_lowercase();
            let prev = self.by_id.get(&id);
            let top = tops.get(&id);
            let card = cards.get(&id);
            let best_bid = top.map_or(prev.and_then(|p| p.best_bid), |t| t.best_bid);
            let best_ask = top.map_or(prev.and_then(|p| p.best_ask), |t| t.best_ask);
            let spread_ppm = match (best_bid, best_ask) {
                (Some(b), Some(a)) if a >= b => Some(a - b),
                _ => None,
            };
            self.upsert(MarketRecord {
                market_id: id,
                catalog_id: Some(m.id),
                slug: m.slug.or_else(|| prev.and_then(|p| p.slug.clone())),
                title: m.title.or_else(|| prev.and_then(|p| p.title.clone())),
                status: m.status.or_else(|| prev.and_then(|p| p.status.clone())),
                tags: m.tags.unwrap_or_default(),
                state: card.map(|c| c.state.clone()).or_else(|| prev.and_then(|p| p.state.clone())),
                trading_mode: card.and_then(|c| c.trading_mode.clone()).or_else(|| prev.and_then(|p| p.trading_mode.clone())),
                tick_size: card.and_then(|c| c.tick_size).or_else(|| prev.and_then(|p| p.tick_size)),
                fee_rate_bps: card.and_then(|c| c.fee_rate_bps).or_else(|| prev.and_then(|p| p.fee_rate_bps)),
                fee_exponent: card.and_then(|c| c.fee_exponent).or_else(|| prev.and_then(|p| p.fee_exponent)),
                best_bid,
                best_ask,
                spread_ppm,
                last_trade_price: top.map_or(prev.and_then(|p| p.last_trade_price), |t| t.last_trade_price),
                updated_at_ms: now_ms,
            });
            synced += 1;
        }
        self.save()?;
        Ok((synced, tops.len().max(cards.len())))
    }
}
