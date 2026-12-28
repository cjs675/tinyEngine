<p align="center">
  <img src="./social-preview.png" alt="tinyEngine" width="640" />
</p>

# tinyEngine

[![CI](https://github.com/cjs675/tinyEngine/actions/workflows/ci.yml/badge.svg)](https://github.com/cjs675/tinyEngine/actions/workflows/ci.yml)

Rust SDK and live two-sided `post_only` market-making engine for the [Tiny](https://tiny.xyz) exchange (Monad prediction markets). Pure Rust (`rustls`, `k256`, `tiny-keccak`) — no OpenSSL, no npm.

## Commands

```bash
cd rust
make check                        # clippy (-D warnings) + cargo test
make release                      # build stripped release binaries
make markets                      # sync trading markets + live tops -> data/markets.json
make markets ARGS="--search btc"  # search cached markets
make markets ARGS="--quoted"      # show markets with live bid & ask
make run                          # run live market maker (reads ../.env or env)
```

## Configuration

Credentials go in `.env` at the repo root (git-ignored):

```env
TINY_ADDRESS=0x...
TINY_API_KEY=...
TINY_SECRET=...
TINY_SIGNER_KEY=0x...
TINY_WALLET=0x...
TINY_MM_MARKETS=0x<market_id>
```

Optional overrides: `TINY_MM_ORDER_SHARES` (default `5`), `TINY_MM_HALF_SPREAD_CENTS` (`2`), `TINY_MM_SKEW_CENTS_PER_SHARE` (`0.2`), `TINY_MM_MAX_ORDER_SHARES` (`10`), `TINY_MM_MAX_ORDER_USD` (`5`), `TINY_MM_MAX_INVENTORY_SHARES` (`20`), `TINY_MM_REQUOTE_TICKS` (`1`), `TINY_MM_MIN_REQUOTE_MS` (`150`), `TINY_MM_HEARTBEAT_WINDOW_MS` (`30000`), `TINY_MM_MAX_OPEN_ORDERS` (`4`), `TINY_MM_MAX_ERRORS` (`5`), `TINY_MM_MAX_STALE_BOOK_MS` (`15000`).

## License

MIT
