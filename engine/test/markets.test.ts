import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import type { TinyClient } from "tinyxyz";
import { MarketStore } from "../src/markets.ts";

const M1 = "0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065";
const M2 = "0x2dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065";

function makeClient() {
  return {
    async *iterateMarkets() {
      yield { id: 1, slug: "btc-up-100k", title: "BTC above 100k?", status: "MARKET_STATUS_TRADING", tags: ["crypto"], onchainMarketId: M1.toUpperCase().replace("0X", "0x") };
      yield { id: 2, slug: "eth-up-5k", title: "ETH above 5k?", status: "MARKET_STATUS_TRADING", tags: ["crypto"], onchainMarketId: M2 };
      yield { id: 3, slug: "unopened-market", title: "No onchain id", status: "MARKET_STATUS_TRADING", tags: [] };
    },
    tops: async () => ({
      data: [
        { market_id: M1, best_bid: 450_000, best_ask: 470_000, mid: 460_000, last_trade_price: 460_000 },
        { market_id: M2, best_bid: null, best_ask: null, mid: null, last_trade_price: null },
      ],
      unproven: [],
    }),
    marketCards: async () => ({
      data: [
        { market_id: M1, state: "open", trading_mode: "normal", tick_size: 10_000, fee_rate_bps: 200, fee_exponent: 1 },
        { market_id: M2, state: "open", trading_mode: "normal", tick_size: 10_000, fee_rate_bps: 200, fee_exponent: 1 },
      ],
      unproven: [],
    }),
  } as unknown as TinyClient;
}

test("MarketStore syncs, persists, reloads, searches, and sorts quoted markets first", async () => {
  const dir = mkdtempSync(join(tmpdir(), "tiny-markets-"));
  const filePath = join(dir, "markets.json");
  try {
    const store = new MarketStore(filePath);
    const result = await store.sync(makeClient());
    assert.deepEqual(result, { synced: 2, liveUpdated: 2 });
    assert.equal(store.size, 2);

    // Reload from disk in a fresh instance.
    const reloaded = new MarketStore(filePath);
    assert.equal(reloaded.load(), true);
    assert.equal(reloaded.size, 2);

    // Lookup by id or slug.
    const bySlug = reloaded.get("btc-up-100k");
    assert.ok(bySlug);
    assert.equal(bySlug.marketId, M1);
    assert.equal(bySlug.spreadPpm, 20_000);
    assert.equal(reloaded.get(M1)?.slug, "btc-up-100k");

    // Search & quoted filtering.
    assert.equal(reloaded.search("eth").length, 1);
    assert.equal(reloaded.search("crypto").length, 2);
    assert.equal(reloaded.list({ quotedOnly: true }).length, 1);
    assert.equal(reloaded.list()[0]?.marketId, M1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
