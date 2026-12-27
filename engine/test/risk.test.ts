import assert from "node:assert/strict";
import { test } from "node:test";
import { RiskGuard, type RiskLimits } from "../src/risk.ts";

const LIMITS: RiskLimits = {
  maxOrderShares: 10_000_000n,
  maxOrderUsd: 5_000_000n,
  maxInventoryShares: 15_000_000n,
  maxOpenOrdersPerMarket: 2,
  maxConsecutiveErrors: 3,
  maxStaleBookMs: 5_000,
};

const FEE_TERMS = { feeRateBps: 200, feeExponent: 1 };

test("RiskGuard allows valid post_only quote within limits", () => {
  const guard = new RiskGuard(LIMITS);
  const res = guard.validateOrder(
    { side: "buy", price: 400_000, amount: 5_000_000n },
    { tickSize: 10_000, feeTerms: FEE_TERMS, netPositionMicro: 0n, openOrdersCount: 0 },
  );
  assert.deepEqual(res, { ok: true });
});

test("RiskGuard blocks orders exceeding USD cap, inventory cap, or open-order limit", () => {
  const guard = new RiskGuard(LIMITS);

  // 10 shares at 60c = $6 + fee > $5 cap.
  const overUsd = guard.validateOrder(
    { side: "buy", price: 600_000, amount: 10_000_000n },
    { tickSize: 10_000, feeTerms: FEE_TERMS, netPositionMicro: 0n, openOrdersCount: 0 },
  );
  assert.equal(overUsd.ok, false);

  // Already long 12 shares + buy 5 = 17 > 15 cap.
  const overInv = guard.validateOrder(
    { side: "buy", price: 400_000, amount: 5_000_000n },
    { tickSize: 10_000, feeTerms: FEE_TERMS, netPositionMicro: 12_000_000n, openOrdersCount: 0 },
  );
  assert.equal(overInv.ok, false);

  // Open orders at limit (2).
  const overOrders = guard.validateOrder(
    { side: "buy", price: 400_000, amount: 5_000_000n },
    { tickSize: 10_000, feeTerms: FEE_TERMS, netPositionMicro: 0n, openOrdersCount: 2 },
  );
  assert.equal(overOrders.ok, false);
});

test("RiskGuard checks book staleness", () => {
  const guard = new RiskGuard(LIMITS);
  assert.equal(guard.checkBookFresh(0, 10_000).ok, false);
  assert.equal(guard.checkBookFresh(6_000, 10_000).ok, true);
  assert.equal(guard.checkBookFresh(4_000, 10_000).ok, false);
});

test("RiskGuard kill switch trips after consecutive errors and resets on success", () => {
  const guard = new RiskGuard(LIMITS);
  assert.equal(guard.recordError("e1"), false);
  assert.equal(guard.recordError("e2"), false);
  guard.recordSuccess();
  assert.equal(guard.consecutiveErrors, 0);
  assert.equal(guard.recordError("e3"), false);
  assert.equal(guard.recordError("e4"), false);
  assert.equal(guard.recordError("e5"), true);
  assert.equal(guard.killed, true);
  assert.equal(guard.checkBookFresh(10_000, 10_000).ok, false);
});
