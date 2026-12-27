import assert from "node:assert/strict";
import { test } from "node:test";
import { AccountState, MarketStream, OrderBook, type TinyClient, UserStream } from "tinyxyz";
import { loadEngineConfig } from "../src/config.ts";
import { MarketMakerRunner } from "../src/runner.ts";

const M = "0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065";
const ME = "0x7377d554604e4d1cbe2f096fd7c2c6fa80033557";

function makeConfig() {
  return loadEngineConfig({
    TINY_MM_MARKETS: M,
    TINY_MM_ORDER_SHARES: "5",
    TINY_MM_HALF_SPREAD_CENTS: "2",
    TINY_MM_SKEW_CENTS_PER_SHARE: "0.2",
    TINY_MM_MAX_ORDER_USD: "5",
    TINY_MM_MAX_INVENTORY_SHARES: "20",
    TINY_MM_MIN_REQUOTE_MS: "0",
    TINY_MM_HEARTBEAT_WINDOW_MS: "30000",
    TINY_MM_HEARTBEAT_INTERVAL_MS: "10000",
    TINY_MM_MAX_ERRORS: "2",
  });
}

function makeFakeDeps(overrides: { placeBatch?: () => Promise<any> } = {}) {
  const calls: string[] = [];
  const state = AccountState.fromSnapshot({
    account: ME,
    parent: null,
    incarnation: "1",
    eventSeq: "1",
    orders: [],
    locks: [],
    uncleared: [],
    balance: null,
    subWallets: [],
    lines: [],
  });
  const book = new OrderBook(M);
  book.replace({
    bids: [{ price: 450_000, size: "10000000", orders: 1 }],
    asks: [{ price: 550_000, size: "10000000", orders: 1 }],
    last_trade_price: 500_000,
  });

  const client = {
    canSign: true,
    syncClock: async () => {
      calls.push("syncClock");
      return { offsetMs: 0, rttMs: 10 };
    },
    marketCards: async () => ({
      data: [{ market_id: M, state: "open", trading_mode: "normal", tick_size: 10_000, fee_rate_bps: 200, fee_exponent: 1 }],
      unproven: [],
    }),
    setHeartbeatWindow: async (ms: number) => {
      calls.push(`heartbeatWindow:${ms}`);
      return { type: "heartbeat_ok", ts_ms: "1", body: { window_ms: ms } };
    },
    heartbeat: async () => {
      calls.push("heartbeat");
      return { type: "heartbeat_ok", ts_ms: "1", body: { window_ms: 30_000 } };
    },
    placeOrder: async (o: any) => {
      calls.push(`placeOrder:${o.side}:${o.price}`);
      return { status: "submitted", orderId: "1", balanceSeq: "1", salt: "1", body: "", attempts: 1 };
    },
    placeBatch: async (orders: any[]) => {
      calls.push(`placeBatch:${orders.map((o) => `${o.side}:${o.price}`).join(",")}`);
      if (overrides.placeBatch) return overrides.placeBatch();
      return { httpStatus: 202, results: orders.map((_, i) => ({ salt: String(i), orderId: String(i), body: "" })), attempts: 1 };
    },
    cancelOrder: async (c: any) => {
      calls.push(`cancelOrder:${c.orderId}`);
      return { type: "cancel_accepted", ts_ms: "1", body: { account: ME, swept: 1 } };
    },
    cancelOrders: async (c: any) => {
      calls.push(`cancelOrders:${c.orderIds.join(",")}`);
      return { type: "cancel_accepted", ts_ms: "1", body: { account: ME, swept: c.orderIds.length } };
    },
    cancelAll: async () => {
      calls.push("cancelAll");
      return { type: "cancel_accepted", ts_ms: "1", body: { account: ME, swept: 0 } };
    },
  } as unknown as TinyClient;

  const marketStream = new MarketStream({ reconnect: false, webSocket: () => ({ readyState: 1, onopen: null, onmessage: null, onclose: null, onerror: null, send() {}, close() {} }) });
  marketStream.books.set(M, book);
  (marketStream as any).isReady = () => true;

  const userStream = new UserStream({
    credentials: { address: ME, apiKey: "00000000-0000-0000-0000-000000000000", secret: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=" },
    readSnapshot: async () => {
      throw new Error("unused");
    },
    reconnect: false,
    webSocket: () => ({ readyState: 1, onopen: null, onmessage: null, onclose: null, onerror: null, send() {}, close() {} }),
  });
  (userStream as any).state = () => state;

  const logs: string[] = [];
  const now = 10_000;
  const runner = new MarketMakerRunner({
    client,
    marketStream,
    userStream,
    config: makeConfig(),
    now: () => now,
    log: (event) => logs.push(event),
  });

  return { runner, client, marketStream, userStream, state, calls, logs };
}

test("MarketMakerRunner arms heartbeat, quotes both sides on book update, and cancels/disarms on stop", async () => {
  const { runner, marketStream, calls } = makeFakeDeps();
  await runner.start();
  assert.ok(calls.includes("syncClock"));
  assert.ok(calls.includes("heartbeatWindow:30000"));

  // Emit a book event to record lastBookMs and trigger a requote.
  (marketStream as any).emit("book", M, marketStream.books.get(M)!);
  await runner.requoteMarket(M);
  assert.ok(calls.includes("placeBatch:buy:480000,sell:520000"));

  await runner.stop("test");
  assert.ok(calls.includes("cancelAll"));
  assert.ok(calls.includes("heartbeatWindow:0"));
});

test("MarketMakerRunner trips kill switch after max consecutive errors", async () => {
  const { runner, marketStream, calls, logs } = makeFakeDeps({
    placeBatch: async () => {
      throw new Error("exchange down");
    },
  });
  await runner.start();
  (marketStream as any).emit("book", M, marketStream.books.get(M)!);

  await runner.requoteMarket(M);
  assert.equal(runner.risk.killed, false);
  await runner.requoteMarket(M);
  assert.equal(runner.risk.killed, true);
  assert.ok(logs.includes("kill_switch_tripped"));
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(calls.includes("cancelAll"));
});
