//! WebSocket market & user stream tasks with automatic reconnect and seq-gap resync.

use crate::client::TinyClient;
use crate::orderbook::{BookLevel, OrderBook, PriceChange};
use crate::quoter::OpenOrder;
use crate::units::Side;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{RwLock, mpsc};
use tokio_tungstenite::{connect_async, tungstenite::Message};

pub const MARKET_WS_URL: &str = "wss://feed.tiny.xyz/v1/ws/market";
pub const USER_WS_URL: &str = "wss://account.tiny.xyz/v1/ws/user";

#[derive(Debug, Default)]
pub struct SharedBooks {
    pub books: HashMap<String, OrderBook>,
    pub ready: HashSet<String>,
    pub last_update_ms: HashMap<String, u64>,
}

#[derive(Debug, Default)]
pub struct SharedAccount {
    pub synced: bool,
    pub incarnation: String,
    pub last_seq: u64,
    pub orders: HashMap<u64, OpenOrder>,
    pub positions: HashMap<String, i64>,
}

pub async fn run_market_stream(
    markets: Vec<String>,
    books: Arc<RwLock<SharedBooks>>,
    notify: mpsc::Sender<String>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let sub_msg = format!(
        r#"{{"type":"market","market_ids":[{}]}}"#,
        markets.iter().map(|m| format!(r#""{m}""#)).collect::<Vec<_>>().join(",")
    );

    let mut attempt = 0u32;
    while !*shutdown.borrow() {
        let Ok((ws, _)) = connect_async(MARKET_WS_URL).await else {
            attempt = attempt.saturating_add(1);
            tokio::time::sleep(Duration::from_millis((500u64 << attempt.min(5)).min(15_000))).await;
            continue;
        };
        attempt = 0;
        let (mut write, mut read) = ws.split();
        if write.send(Message::Text(sub_msg.clone().into())).await.is_err() {
            continue;
        }
        let mut last_seq = 0u64;

        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() { return; }
                }
                msg = read.next() => {
                    let Some(Ok(Message::Text(text))) = msg else { break; };
                    if text.as_str() == "PONG" { continue; }
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue; };

                    if let Some(seq) = v["seq"].as_str().and_then(|s| s.parse::<u64>().ok()) {
                        if last_seq != 0 && seq != last_seq + 1 {
                            let mut guard = books.write().await;
                            guard.ready.clear();
                            let _ = write.send(Message::Text(sub_msg.clone().into())).await;
                        }
                        last_seq = seq;
                    }

                    let Some(market_id) = v["market_id"].as_str().map(str::to_lowercase) else { continue; };
                    match v["event_type"].as_str() {
                        Some("book") => {
                            let bids = parse_levels(&v["bids"]);
                            let asks = parse_levels(&v["asks"]);
                            let last = v["last_trade_price"].as_u64().map(|p| p as u32);
                            let mut guard = books.write().await;
                            let book = guard.books.entry(market_id.clone()).or_insert_with(|| OrderBook::new(&market_id));
                            book.replace(bids, asks, last, v["epoch"].as_str().map(str::to_string), v["update_seq"].as_str().map(str::to_string));
                            guard.ready.insert(market_id.clone());
                            guard.last_update_ms.insert(market_id.clone(), now_ms());
                            drop(guard);
                            let _ = notify.try_send(market_id);
                        }
                        Some("price_change") => {
                            let changes = parse_changes(&v["price_changes"]);
                            let mut guard = books.write().await;
                            if !guard.ready.contains(&market_id) { continue; }
                            let Some(book) = guard.books.get_mut(&market_id) else { continue; };
                            book.apply(&changes, v["epoch"].as_str().map(str::to_string), v["update_seq"].as_str().map(str::to_string));
                            let expected_bid = v["best_bid"].as_u64().map(|p| p as u32);
                            let expected_ask = v["best_ask"].as_u64().map(|p| p as u32);
                            if book.best_bid() != expected_bid || book.best_ask() != expected_ask {
                                guard.ready.remove(&market_id);
                                let resub = format!(r#"{{"operation":"subscribe","market_ids":["{market_id}"]}}"#);
                                let _ = write.send(Message::Text(resub.into())).await;
                                continue;
                            }
                            guard.last_update_ms.insert(market_id.clone(), now_ms());
                            drop(guard);
                            let _ = notify.try_send(market_id);
                        }
                        _ => {}
                    }
                }
            }
        }
        {
            let mut guard = books.write().await;
            guard.ready.clear();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

pub async fn run_user_stream(
    client: Arc<TinyClient>,
    account: Arc<RwLock<SharedAccount>>,
    markets: Vec<String>,
    notify: mpsc::Sender<String>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let Some(creds) = client.credentials().cloned() else { return };
    while !*shutdown.borrow() {
        let Ok((ws, _)) = connect_async(USER_WS_URL).await else {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        };
        let (mut write, mut read) = ws.split();
        let auth = creds.user_auth_message(client.now_secs());
        if write.send(Message::Text(auth.into())).await.is_err() { continue; }
        if write.send(Message::Text("PING".into())).await.is_err() { continue; }

        let mut live = false;
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() { return; }
                }
                msg = read.next() => {
                    let Some(Ok(Message::Text(text))) = msg else { break; };
                    if text.as_str() == "PONG" {
                        if !live {
                            live = true;
                            if resync_account(&client, &account).await {
                                for m in &markets {
                                    let _ = notify.try_send(m.clone());
                                }
                            }
                        }
                        continue;
                    }
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue; };
                    if v["event_type"].as_str().is_none() { continue; }

                    let inc = v["incarnation"].as_str().unwrap_or_default();
                    let seq = v["event_seq"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                    let mut need_resync = false;
                    let mut touched_market: Option<String> = None;

                    {
                        let mut guard = account.write().await;
                        if !guard.synced || inc != guard.incarnation || seq > guard.last_seq + 1 {
                            need_resync = true;
                        } else if seq >= guard.last_seq {
                            guard.last_seq = seq;
                            touched_market = apply_user_event(&mut guard, &v);
                        }
                    }

                    if need_resync {
                        if resync_account(&client, &account).await {
                            for m in &markets {
                                let _ = notify.try_send(m.clone());
                            }
                        }
                    } else if let Some(m) = touched_market {
                        let _ = notify.try_send(m);
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn resync_account(client: &TinyClient, account: &Arc<RwLock<SharedAccount>>) -> bool {
    let Ok(snap) = client.snapshot().await else { return false };
    let mut guard = account.write().await;
    guard.synced = true;
    guard.incarnation = snap.incarnation;
    guard.last_seq = snap.event_seq;
    guard.orders.clear();
    for o in snap.orders {
        guard.orders.insert(
            o.order_id,
            OpenOrder {
                order_id: o.order_id,
                market_id: o.market_id,
                side: o.side,
                price: o.price,
                amount: o.amount,
                remaining: o.remaining,
            },
        );
    }
    true
}

fn apply_user_event(acc: &mut SharedAccount, v: &Value) -> Option<String> {
    let market_id = v["market_id"].as_str().map(str::to_lowercase);
    match v["event_type"].as_str() {
        Some("order") => {
            let status = v["status"].as_str()?;
            if status == "cancel_rejected" { return None; }
            let order_id = v["order_id"].as_str()?.parse::<u64>().ok()?;
            if status == "placed" || status == "reduced" {
                let side = if v["side"] == "sell" { Side::Sell } else { Side::Buy };
                let amount = v["original_size"].as_str().or_else(|| v["remaining"].as_str()).and_then(|s| s.parse().ok()).unwrap_or(0);
                let remaining = v["remaining"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                acc.orders.insert(
                    order_id,
                    OpenOrder {
                        order_id,
                        market_id: market_id.clone().unwrap_or_default(),
                        side,
                        price: v["price"].as_u64().unwrap_or(0) as u32,
                        amount,
                        remaining,
                    },
                );
            } else if status == "canceled" || status == "rejected" {
                acc.orders.remove(&order_id);
            }
            market_id
        }
        Some("trade") => {
            let status = v["status"].as_str()?;
            let order_id = v["order_id"].as_str().and_then(|s| s.parse::<u64>().ok());
            if status == "matched"
                && let (Some(oid), Some(rem)) = (order_id, v["remaining"].as_str().and_then(|s| s.parse::<u64>().ok()))
            {
                if rem == 0 {
                    acc.orders.remove(&oid);
                } else if let Some(o) = acc.orders.get_mut(&oid) {
                    o.remaining = rem;
                }
            }
            if status == "cleared"
                && let (Some(m), Some(pos)) = (&market_id, v["position"].as_str().and_then(|s| s.parse::<i64>().ok()))
            {
                acc.positions.insert(m.clone(), pos);
            }
            market_id
        }
        _ => None,
    }
}

fn parse_levels(val: &Value) -> Vec<BookLevel> {
    let Some(arr) = val.as_array() else { return Vec::new() };
    arr.iter()
        .filter_map(|l| {
            Some(BookLevel {
                price: l["price"].as_u64()? as u32,
                size: l["size"].as_str()?.parse().ok()?,
                orders: l["orders"].as_u64().unwrap_or(0) as u32,
            })
        })
        .collect()
}

fn parse_changes(val: &Value) -> Vec<PriceChange> {
    let Some(arr) = val.as_array() else { return Vec::new() };
    arr.iter()
        .filter_map(|c| {
            Some(PriceChange {
                side: if c["side"] == "sell" { Side::Sell } else { Side::Buy },
                price: c["price"].as_u64()? as u32,
                size: c["size"].as_str()?.parse().ok()?,
                orders: c["orders"].as_u64().unwrap_or(0) as u32,
            })
        })
        .collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
