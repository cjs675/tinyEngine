//! Event-driven live market-making runner with heartbeat, coalesced requotes, and kill switch.

use crate::client::{OrderInput, TinyClient};
use crate::config::EngineConfig;
use crate::fees::FeeTerms;
use crate::quoter::{OpenOrder, diff_quotes};
use crate::risk::RiskGuard;
use crate::strategy::{MarketContext, Strategy};
use crate::streams::{SharedAccount, SharedBooks, run_market_stream, run_user_stream};
use crate::units::OrderKind;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock, mpsc, watch};

#[derive(Debug, Clone)]
struct MarketMeta {
    tick_size: u32,
    fee_terms: FeeTerms,
    open: bool,
    post_only_allowed: bool,
}

pub async fn run_live(
    client: Arc<TinyClient>,
    config: EngineConfig,
    mut strategy: Box<dyn Strategy>,
) -> Result<(), String> {
    if !config.dry_run && !client.can_sign() {
        return Err("missing signing credentials (TINY_ADDRESS, TINY_API_KEY, TINY_SECRET, TINY_SIGNER_KEY, TINY_WALLET)".into());
    }

    let (offset_ms, rtt_ms) = client.sync_clock().await.map_err(|e| e.to_string())?;
    println!(
        r#"{{"event":"clock_synced","offset_ms":{offset_ms},"rtt_ms":{rtt_ms},"strategy":{:?},"dry_run":{}}}"#,
        strategy.name(),
        config.dry_run
    );

    let cards = client.market_cards(&config.markets).await.map_err(|e| e.to_string())?;
    let mut metas = HashMap::new();
    for c in cards.data {
        let mode = c.trading_mode.as_deref().unwrap_or("normal");
        metas.insert(
            c.market_id.to_lowercase(),
            MarketMeta {
                tick_size: c.tick_size.unwrap_or(10_000),
                fee_terms: FeeTerms {
                    fee_rate_bps: c.fee_rate_bps.unwrap_or(0),
                    fee_exponent: c.fee_exponent.unwrap_or(1),
                },
                open: c.state == "open",
                post_only_allowed: mode == "normal" || mode == "post_only",
            },
        );
    }
    for m in &config.markets {
        if !metas.contains_key(m) {
            return Err(format!("market card unavailable for {m}"));
        }
    }

    // Arm dead-man switch before quoting (skipped in dry-run).
    if !config.dry_run {
        client.set_heartbeat_window(config.heartbeat_window_ms).await.map_err(|e| e.to_string())?;
        println!(r#"{{"event":"heartbeat_armed","window_ms":{}}}"#, config.heartbeat_window_ms);
    }

    let books = Arc::new(RwLock::new(SharedBooks::default()));
    let account = Arc::new(RwLock::new(SharedAccount {
        synced: config.dry_run,
        ..SharedAccount::default()
    }));
    let risk = Arc::new(Mutex::new(RiskGuard::new(config.risk)));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (notify_tx, mut notify_rx) = mpsc::channel::<String>(256);

    let market_task = tokio::spawn(run_market_stream(
        config.markets.clone(),
        Arc::clone(&books),
        notify_tx.clone(),
        shutdown_rx.clone(),
    ));
    let user_task = if config.dry_run {
        None
    } else {
        Some(tokio::spawn(run_user_stream(
            Arc::clone(&client),
            Arc::clone(&account),
            config.markets.clone(),
            notify_tx,
            shutdown_rx.clone(),
        )))
    };

    let hb_task = if config.dry_run {
        None
    } else {
        let hb_client = Arc::clone(&client);
        let hb_risk = Arc::clone(&risk);
        let hb_shutdown_tx = shutdown_tx.clone();
        let mut hb_shutdown_rx = shutdown_rx.clone();
        let hb_interval = Duration::from_millis(config.heartbeat_interval_ms);
        Some(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(hb_interval);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = hb_shutdown_rx.changed() => { if *hb_shutdown_rx.borrow() { break; } }
                    _ = ticker.tick() => {
                        if let Err(e) = hb_client.heartbeat().await {
                            println!(r#"{{"event":"heartbeat_error","message":{:?}}}"#, e.to_string());
                            if hb_risk.lock().await.record_error(format!("heartbeat: {e}")) {
                                let _ = hb_shutdown_tx.send(true);
                                break;
                            }
                        }
                    }
                }
            }
        }))
    };

    let mut next_paper_id: u64 = 1;
    let mut last_requote: HashMap<String, u64> = HashMap::new();
    println!(
        r#"{{"event":"engine_started","strategy":{:?},"dry_run":{},"markets":{:?}}}"#,
        strategy.name(),
        config.dry_run,
        config.markets
    );

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!(r#"{{"event":"shutdown_signal"}}"#);
                let _ = shutdown_tx.send(true);
                break;
            }
            Some(market_id) = notify_rx.recv() => {
                if risk.lock().await.is_killed() {
                    let _ = shutdown_tx.send(true);
                    break;
                }
                let now = client.now_ms();
                if let Some(&prev) = last_requote.get(&market_id)
                    && now.saturating_sub(prev) < config.min_requote_ms
                {
                    continue;
                }
                last_requote.insert(market_id.clone(), now);

                let Some(meta) = metas.get(&market_id) else { continue };
                let (open_orders, net_pos, synced): (Vec<OpenOrder>, i64, bool) = {
                    let acc = account.read().await;
                    let orders = acc.orders.values().filter(|o| o.market_id == market_id).cloned().collect();
                    let pos = acc.positions.get(&market_id).copied().unwrap_or(0);
                    (orders, pos, acc.synced)
                };
                if !synced { continue; }

                let (fresh_ok, ready, desired) = {
                    let b = books.read().await;
                    let last_ms = b.last_update_ms.get(&market_id).copied().unwrap_or(0);
                    let fresh = risk.lock().await.check_book_fresh(last_ms, now).is_ok();
                    let is_ready = b.ready.contains(&market_id);
                    let q = b.books.get(&market_id).map(|book| {
                        strategy.quote(&MarketContext {
                            market_id: &market_id,
                            book,
                            net_position_micro: net_pos,
                            open_orders: &open_orders,
                            tick_size: meta.tick_size,
                            fee_terms: meta.fee_terms,
                            now_ms: now,
                        })
                    });
                    (fresh, is_ready, q)
                };

                let res = if !fresh_ok || !ready || !meta.open || !meta.post_only_allowed {
                    let ids: Vec<u64> = open_orders.iter().map(|o| o.order_id).collect();
                    if config.dry_run {
                        paper_cancel(&account, &market_id, &ids).await;
                        Ok(())
                    } else {
                        cancel_ids(&client, &market_id, &ids).await
                    }
                } else if let Some(desired) = desired {
                    let diff = diff_quotes(&desired, &open_orders, meta.tick_size, config.requote_threshold_ticks);
                    let mut op_res = if config.dry_run {
                        paper_cancel(&account, &market_id, &diff.cancel_order_ids).await;
                        Ok(())
                    } else {
                        cancel_ids(&client, &market_id, &diff.cancel_order_ids).await
                    };
                    if op_res.is_ok() {
                        let mut projected = open_orders.len().saturating_sub(diff.cancel_order_ids.len());
                        let mut to_place = Vec::new();
                        for quote in diff.place_orders {
                            let check = risk.lock().await.validate_order(
                                quote,
                                meta.tick_size,
                                meta.fee_terms,
                                net_pos,
                                projected,
                            );
                            if !check.is_ok() {
                                println!(r#"{{"event":"order_blocked","market":{market_id:?},"reason":{check:?}}}"#);
                                continue;
                            }
                            to_place.push(OrderInput {
                                market_id: market_id.clone(),
                                side: quote.side,
                                price: quote.price,
                                amount: quote.amount,
                                kind: OrderKind::PostOnly,
                                reduce_only: false,
                                deadline: None,
                            });
                            projected += 1;
                        }
                        if config.dry_run {
                            if !to_place.is_empty() {
                                let mut acc = account.write().await;
                                for o in &to_place {
                                    let id = next_paper_id;
                                    next_paper_id += 1;
                                    acc.orders.insert(
                                        id,
                                        OpenOrder {
                                            order_id: id,
                                            market_id: o.market_id.clone(),
                                            side: o.side,
                                            price: o.price,
                                            amount: o.amount,
                                            remaining: o.amount,
                                        },
                                    );
                                    println!(
                                        r#"{{"event":"paper_place","market":{:?},"id":{},"side":{:?},"price":{},"amount":{}}}"#,
                                        o.market_id,
                                        id,
                                        o.side.as_str(),
                                        o.price,
                                        o.amount
                                    );
                                }
                            }
                        } else if to_place.len() == 1 {
                            op_res = client.place_order(&to_place[0]).await.map(|id| {
                                println!(r#"{{"event":"order_placed","market":{market_id:?},"order_id":{id:?}}}"#);
                            });
                        } else if to_place.len() > 1 {
                            op_res = client.place_batch(&to_place).await.map(|_| {
                                println!(r#"{{"event":"batch_placed","market":{market_id:?},"count":{}}}"#, to_place.len());
                            });
                        }
                    }
                    op_res
                } else {
                    Ok(())
                };

                match res {
                    Ok(()) => risk.lock().await.record_success(),
                    Err(e) => {
                        println!(r#"{{"event":"requote_error","market":{market_id:?},"message":{:?}}}"#, e.to_string());
                        if risk.lock().await.record_error(format!("requote:{market_id}: {e}")) {
                            println!(r#"{{"event":"kill_switch_tripped"}}"#);
                            let _ = shutdown_tx.send(true);
                            break;
                        }
                    }
                }
            }
        }
    }

    market_task.abort();
    if let Some(t) = user_task {
        t.abort();
    }
    if let Some(t) = hb_task {
        t.abort();
    }

    if !config.dry_run {
        if let Err(e) = client.cancel_all(None).await {
            println!(r#"{{"event":"cancel_all_failed","message":{:?}}}"#, e.to_string());
        } else {
            println!(r#"{{"event":"cancel_all_sent"}}"#);
        }
        if let Err(e) = client.set_heartbeat_window(0).await {
            println!(r#"{{"event":"heartbeat_disarm_failed","message":{:?}}}"#, e.to_string());
        } else {
            println!(r#"{{"event":"heartbeat_disarmed"}}"#);
        }
    }

    Ok(())
}

async fn paper_cancel(account: &Arc<RwLock<SharedAccount>>, market_id: &str, ids: &[u64]) {
    if ids.is_empty() {
        return;
    }
    let mut acc = account.write().await;
    for id in ids {
        acc.orders.remove(id);
    }
    println!(r#"{{"event":"paper_cancel","market":{market_id:?},"count":{}}}"#, ids.len());
}

async fn cancel_ids(client: &TinyClient, market_id: &str, ids: &[u64]) -> Result<(), crate::client::ClientError> {
    if ids.is_empty() {
        return Ok(());
    }
    if ids.len() == 1 {
        client.cancel_order(market_id, ids[0]).await?;
    } else {
        client.cancel_orders(market_id, &ids[..ids.len().min(16)]).await?;
    }
    println!(r#"{{"event":"orders_canceled","market":{market_id:?},"count":{}}}"#, ids.len());
    Ok(())
}
