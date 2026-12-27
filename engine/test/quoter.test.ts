import assert from "node:assert/strict";
import { test } from "node:test";
import { OrderBook, type OpenOrder } from "tinyxyz";
import { type QuoteParams, computeQuotes, diffQuotes } from "../src/quoter.ts";

const M = "0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065";

const BASE_PARAMS: QuoteParams = {
  orderSize: 5_000_000n,
  halfSpreadPpm: 20_000,
  skewPerSharePpm: 2_000,
  maxInventory: 20_000_000n,
  tickSize: 10_000,
  requoteThresholdTicks: 1,
};

function makeBook(bid: number | null, ask: number | null): OrderBook {
  const book = new OrderBook(M);
  book.replace({
    bids: bid === null ? [] : [{ price: bid, size: "10000000", orders: 1 }],
    asks: ask === null ? [] : [{ price: ask, size: "10000000", orders: 1 }],
    last_trade_price: bid,
  });
  return book;
}

function liveOrder(order_id: string, side: "buy" | "sell", price: number, remaining = "5000000"): OpenOrder {
  return { order_id, market_id: M, side, kind: "post_only", price, amount: remaining, remaining };
}

test("computeQuotes produces symmetric tick-snapped passive quotes around mid", () => {
  const quotes = computeQuotes(makeBook(450_000, 550_000), 0n, BASE_PARAMS);
  assert.equal(quotes.mid, 500_000);
  assert.equal(quotes.reservation, 500_000);
  assert.deepEqual(quotes.bid, { side: "buy", price: 480_000, amount: 5_000_000n });
  assert.deepEqual(quotes.ask, { side: "sell", price: 520_000, amount: 5_000_000n });
});

test("computeQuotes returns null on empty, crossed, or too-tight book", () => {
  assert.equal(computeQuotes(makeBook(null, 500_000), 0n, BASE_PARAMS).bid, null);
  assert.equal(computeQuotes(makeBook(500_000, 500_000), 0n, BASE_PARAMS).ask, null);
  assert.equal(computeQuotes(makeBook(520_000, 500_000), 0n, BASE_PARAMS).bid, null);
  assert.equal(
    computeQuotes(makeBook(490_000, 500_000), 0n, { ...BASE_PARAMS, minBookSpreadPpm: 20_000 }).bid,
    null,
  );
});

test("computeQuotes skews reservation price down when long and respects maxInventory", () => {
  // Long 10 shares -> skew = 10 * 2_000 = 20_000 ppm -> reservation = 480_000
  const skewed = computeQuotes(makeBook(450_000, 550_000), 10_000_000n, BASE_PARAMS);
  assert.equal(skewed.reservation, 480_000);
  assert.equal(skewed.bid?.price, 460_000);
  assert.equal(skewed.ask?.price, 500_000);

  // At max long -> stop quoting bid.
  const maxLong = computeQuotes(makeBook(450_000, 550_000), 20_000_000n, BASE_PARAMS);
  assert.equal(maxLong.bid, null);
  assert.ok(maxLong.ask !== null);

  // At max short -> stop quoting ask.
  const maxShort = computeQuotes(makeBook(450_000, 550_000), -20_000_000n, BASE_PARAMS);
  assert.ok(maxShort.bid !== null);
  assert.equal(maxShort.ask, null);
});

test("computeQuotes keeps quotes passive against top of book", () => {
  // Tight book (490k / 500k) with 0 halfSpread must not cross opposite side.
  const quotes = computeQuotes(makeBook(490_000, 500_000), 0n, { ...BASE_PARAMS, halfSpreadPpm: 0 });
  assert.equal(quotes.bid?.price, 490_000);
  assert.equal(quotes.ask?.price, 500_000);
});

test("diffQuotes preserves resting orders within threshold and cancels duplicates", () => {
  const desired = computeQuotes(makeBook(450_000, 550_000), 0n, BASE_PARAMS);
  const diff = diffQuotes(
    desired,
    [
      liveOrder("1", "buy", 470_000), // within 1 tick (10k) of 480k -> keep
      liveOrder("2", "buy", 480_000), // duplicate on buy side -> cancel
      liveOrder("3", "sell", 550_000), // 3 ticks off 520k -> cancel & replace
    ],
    10_000,
    1,
  );
  assert.deepEqual(diff.cancelOrderIds.sort(), ["2", "3"]);
  assert.deepEqual(diff.placeOrders, [{ side: "sell", price: 520_000, amount: 5_000_000n }]);
});
