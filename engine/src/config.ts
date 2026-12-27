/**
 * Environment-driven config loader for the live market-making engine.
 * Conservative defaults: small size, capped USD exposure, heartbeat armed.
 */

import { centsToPpm, dollarsToMicro, sharesToMicro } from "tinyxyz";
import type { RiskLimits } from "./risk.ts";

const MARKET_ID = /^0x[0-9a-f]{64}$/;

export interface EngineConfig {
  markets: string[];
  orderSize: bigint;
  halfSpreadPpm: number;
  skewPerSharePpm: number;
  requoteThresholdTicks: number;
  minRequoteMs: number;
  heartbeatWindowMs: number;
  heartbeatIntervalMs: number;
  risk: RiskLimits;
}

function intEnv(env: Record<string, string | undefined>, name: string, fallback: number, min: number, max: number): number {
  const raw = env[name]?.trim();
  if (!raw) return fallback;
  const n = Number(raw);
  if (!Number.isInteger(n) || n < min || n > max) {
    throw new Error(`${name} must be an integer from ${min} to ${max}, got ${JSON.stringify(raw)}`);
  }
  return n;
}

export function loadEngineConfig(env: Record<string, string | undefined> = process.env): EngineConfig {
  const rawMarkets = env.TINY_MM_MARKETS?.trim() ?? "";
  const markets = rawMarkets
    .split(",")
    .map((m) => m.trim().toLowerCase())
    .filter(Boolean);
  if (!markets.length) {
    throw new Error("TINY_MM_MARKETS must list at least one 0x market_id");
  }
  for (const id of markets) {
    if (!MARKET_ID.test(id)) throw new Error(`Invalid market_id in TINY_MM_MARKETS: ${id}`);
  }
  if (markets.length > 24) {
    throw new Error("TINY_MM_MARKETS supports at most 24 markets per MarketStream");
  }
  if (new Set(markets).size !== markets.length) {
    throw new Error("TINY_MM_MARKETS must not contain duplicates");
  }

  const orderSize = sharesToMicro(env.TINY_MM_ORDER_SHARES?.trim() || "5");
  if (orderSize < 5_000_000n) {
    throw new Error("TINY_MM_ORDER_SHARES must be at least 5 shares for post_only orders");
  }

  const halfSpreadPpm = centsToPpm(env.TINY_MM_HALF_SPREAD_CENTS?.trim() || "2");
  const skewPerSharePpm = centsToPpm(env.TINY_MM_SKEW_CENTS_PER_SHARE?.trim() || "0.2");
  const maxOrderShares = sharesToMicro(env.TINY_MM_MAX_ORDER_SHARES?.trim() || "10");
  const maxOrderUsd = dollarsToMicro(env.TINY_MM_MAX_ORDER_USD?.trim() || "5");
  const maxInventoryShares = sharesToMicro(env.TINY_MM_MAX_INVENTORY_SHARES?.trim() || "20");
  const requoteThresholdTicks = intEnv(env, "TINY_MM_REQUOTE_TICKS", 1, 0, 100);
  const minRequoteMs = intEnv(env, "TINY_MM_MIN_REQUOTE_MS", 150, 0, 60_000);
  const heartbeatWindowMs = intEnv(env, "TINY_MM_HEARTBEAT_WINDOW_MS", 30_000, 3_000, 600_000);
  const heartbeatIntervalMs = intEnv(env, "TINY_MM_HEARTBEAT_INTERVAL_MS", Math.floor(heartbeatWindowMs / 3), 1_000, heartbeatWindowMs - 1_000);
  const maxOpenOrdersPerMarket = intEnv(env, "TINY_MM_MAX_OPEN_ORDERS", 4, 1, 20);
  const maxConsecutiveErrors = intEnv(env, "TINY_MM_MAX_ERRORS", 5, 1, 100);
  const maxStaleBookMs = intEnv(env, "TINY_MM_MAX_STALE_BOOK_MS", 15_000, 1_000, 300_000);

  if (maxOrderShares < orderSize) {
    throw new Error("TINY_MM_MAX_ORDER_SHARES must be >= TINY_MM_ORDER_SHARES");
  }

  return {
    markets,
    orderSize,
    halfSpreadPpm,
    skewPerSharePpm,
    requoteThresholdTicks,
    minRequoteMs,
    heartbeatWindowMs,
    heartbeatIntervalMs,
    risk: {
      maxOrderShares,
      maxOrderUsd,
      maxInventoryShares,
      maxOpenOrdersPerMarket,
      maxConsecutiveErrors,
      maxStaleBookMs,
    },
  };
}
