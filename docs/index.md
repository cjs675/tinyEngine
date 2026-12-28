# tinyEngine

[![CI](https://github.com/cjs675/tinyEngine/actions/workflows/ci.yml/badge.svg)](https://github.com/cjs675/tinyEngine/actions/workflows/ci.yml)

Rust SDK and live two-sided `post_only` market-making engine for [tiny.xyz](https://tiny.xyz) (Monad prediction markets). Pure Rust (`rustls`, `k256`, `tiny-keccak`) — no OpenSSL, no npm.

Source: [github.com/cjs675/tinyEngine](https://github.com/cjs675/tinyEngine) · License: MIT

## Quick Start

```bash
cd rust
make check                        # clippy (-D warnings) + cargo test
make release                      # build stripped release binaries
make markets                      # sync trading markets + live tops -> data/markets.json
make markets ARGS="--search btc"  # search cached markets
make markets ARGS="--quoted"      # show markets with live bid & ask
make run                          # run live market maker (reads ../.env or env)
```

## Binaries

| Binary | Purpose |
| --- | --- |
| `tiny-engine` | Event-driven live market-making runner with heartbeat, coalesced requotes, and kill switch |
| `markets` | Local market catalog sync, search, and live top-of-book inspector (`data/markets.json`) |

## Configuration

Credentials live in `.env` at the repo root (git-ignored):

```env
TINY_ADDRESS=0x...
TINY_API_KEY=...
TINY_SECRET=...
TINY_SIGNER_KEY=0x...
TINY_WALLET=0x...
TINY_MM_MARKETS=0x<market_id>
```

Engine and risk overrides (conservative defaults):

| Variable | Default | Bounds | Description |
| --- | --- | --- | --- |
| `TINY_MM_STRATEGY` | `basic_mm` | — | Strategy implementation |
| `TINY_MM_DRY_RUN` | `0` | `0` / `1` | Dry-run mode (no live orders) |
| `TINY_MM_MARKETS` | *(required)* | 1..24 | Comma-separated `0x` market IDs (66 chars) |
| `TINY_MM_ORDER_SHARES` | `5` | >= 5 | Base order size in shares |
| `TINY_MM_HALF_SPREAD_CENTS` | `2` | — | Half-spread from mid in cents |
| `TINY_MM_SKEW_CENTS_PER_SHARE` | `0.2` | — | Linear inventory skew per share |
| `TINY_MM_MAX_ORDER_SHARES` | `10` | >= order size | Hard per-order share cap |
| `TINY_MM_MAX_ORDER_USD` | `5` | — | Hard per-order notional cap |
| `TINY_MM_MAX_INVENTORY_SHARES` | `20` | — | Symmetric net inventory cap |
| `TINY_MM_REQUOTE_TICKS` | `1` | 0..100 | Minimum tick move before requoting |
| `TINY_MM_MIN_REQUOTE_MS` | `150` | 0..60000 | Cooldown between requotes |
| `TINY_MM_HEARTBEAT_WINDOW_MS` | `30000` | 3000..600000 | Exchange dead-man heartbeat window |
| `TINY_MM_HEARTBEAT_INTERVAL_MS` | `window / 3` | 1000..(window-1000) | Heartbeat send interval |
| `TINY_MM_MAX_OPEN_ORDERS` | `4` | 1..20 | Open order cap per market |
| `TINY_MM_MAX_ERRORS` | `5` | 1..100 | Consecutive errors before kill switch trips |
| `TINY_MM_MAX_STALE_BOOK_MS` | `15000` | 1000..300000 | Max book age before blocking orders |

## SDK Modules (`tiny_engine`)

| Module | Summary |
| --- | --- |
| `client` | Async REST client for Tiny's four hosts (`trade`, `account`, `feed`, `catalog`) |
| `streams` | WebSocket market and user streams with reconnect and sequence-gap resync |
| `signing` | Pure Rust EIP-712 signer for orders and all five cancel verbs |
| `cred` | `X-Tiny-Cred` HMAC-SHA256 request signing and user WS auth frame |
| `bodies` | Exact-bytes JSON request builders matching Tiny's strict trading-host parser |
| `units` | Fixed-point integer units (zero floating point) |
| `fees` | Exact integer fee arithmetic matching Tiny's fee schedule |
| `salt` | Monotonic 64-bit salt counter seeded from the venue clock (ns) |
| `orderbook` | Aggregated local order book with O(1) cached `best_bid` and `best_ask` |
| `quoter` | Pure two-sided passive `post_only` quote calculator and order differ |
| `strategy` | Pluggable `Strategy` trait and built-in `BasicMarketMaker` |
| `risk` | Fail-closed `RiskGuard` limits and consecutive-error kill switch |
| `runner` | Event-driven live runner tying streams, heartbeat, strategy, and risk together |
| `config` | Typed environment configuration loader |
| `markets` | Local JSON market store (`data/markets.json`) |

## Custom Strategies

Implement `tiny_engine::strategy::Strategy`:

```rust
pub trait Strategy: Send {
    fn name(&self) -> &'static str;
    fn quote(&mut self, ctx: &MarketContext<'_>) -> DesiredQuotes;
    fn on_fill(&mut self, _market_id: &str, _side: Side, _price: u32, _amount: u64) {}
}
```

Register it in `strategy::build_strategy` and select it with `TINY_MM_STRATEGY`.

## Exchange Hosts

| Host | URL |
| --- | --- |
| Trade | `https://trade.tiny.xyz` |
| Account | `https://account.tiny.xyz` |
| Feed | `https://feed.tiny.xyz` |
| Catalog | `https://api.tiny.xyz` |
