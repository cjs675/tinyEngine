/**
 * Fail-closed risk guardrails and kill-switch state for live market making.
 */

import { type FeeTerms, estimateOrderCost, minimumSizeProblem, priceProblem } from "tinyxyz";
import type { DesiredQuote } from "./quoter.ts";

export interface RiskLimits {
  /** Max single order size in micro-shares. */
  maxOrderShares: bigint;
  /** Max stake + fee reserve per order in micro-dollars. */
  maxOrderUsd: bigint;
  /** Absolute net YES inventory cap in micro-shares. */
  maxInventoryShares: bigint;
  /** Max resting orders allowed per market (across both sides). */
  maxOpenOrdersPerMarket: number;
  /** Consecutive trade/loop errors before tripping the kill switch. */
  maxConsecutiveErrors: number;
  /** Max age of a market's local book update before pausing quotes (ms). */
  maxStaleBookMs: number;
}

export type RiskCheck = { ok: true } | { ok: false; reason: string };

export class RiskGuard {
  readonly limits: RiskLimits;
  #consecutiveErrors = 0;
  #killed = false;
  #killReason: string | null = null;

  constructor(limits: RiskLimits) {
    this.limits = limits;
  }

  get killed(): boolean {
    return this.#killed;
  }

  get killReason(): string | null {
    return this.#killReason;
  }

  get consecutiveErrors(): number {
    return this.#consecutiveErrors;
  }

  recordSuccess(): void {
    this.#consecutiveErrors = 0;
  }

  recordError(reason: string): boolean {
    this.#consecutiveErrors += 1;
    if (!this.#killed && this.#consecutiveErrors >= this.limits.maxConsecutiveErrors) {
      this.trip(reason);
      return true;
    }
    return false;
  }

  trip(reason: string): void {
    if (this.#killed) return;
    this.#killed = true;
    this.#killReason = reason;
  }

  checkBookFresh(lastUpdateMs: number, nowMs: number): RiskCheck {
    if (this.#killed) return { ok: false, reason: `killed: ${this.#killReason}` };
    if (lastUpdateMs <= 0) return { ok: false, reason: "book not yet received" };
    if (nowMs - lastUpdateMs > this.limits.maxStaleBookMs) {
      return { ok: false, reason: `stale book (${nowMs - lastUpdateMs} ms > ${this.limits.maxStaleBookMs} ms)` };
    }
    return { ok: true };
  }

  validateOrder(
    quote: DesiredQuote,
    opts: {
      tickSize: number;
      feeTerms: FeeTerms;
      netPositionMicro: bigint;
      openOrdersCount: number;
    },
  ): RiskCheck {
    if (this.#killed) return { ok: false, reason: `killed: ${this.#killReason}` };

    const badPrice = priceProblem(quote.price, opts.tickSize);
    if (badPrice) return { ok: false, reason: badPrice };

    const badSize = minimumSizeProblem("post_only", quote.side, quote.amount, quote.price);
    if (badSize) return { ok: false, reason: badSize };

    if (quote.amount > this.limits.maxOrderShares) {
      return { ok: false, reason: `order size ${quote.amount} exceeds maxOrderShares ${this.limits.maxOrderShares}` };
    }

    if (opts.openOrdersCount >= this.limits.maxOpenOrdersPerMarket) {
      return { ok: false, reason: `open orders ${opts.openOrdersCount} at limit ${this.limits.maxOpenOrdersPerMarket}` };
    }

    const projected = quote.side === "buy" ? opts.netPositionMicro + quote.amount : opts.netPositionMicro - quote.amount;
    if (projected > this.limits.maxInventoryShares || projected < -this.limits.maxInventoryShares) {
      return { ok: false, reason: `projected position ${projected} exceeds maxInventoryShares ${this.limits.maxInventoryShares}` };
    }

    const cost = estimateOrderCost({
      ...opts.feeTerms,
      side: quote.side,
      price: quote.price,
      amount: quote.amount,
    });
    if (cost.maxTotal > this.limits.maxOrderUsd) {
      return { ok: false, reason: `order maxTotal ${cost.maxTotal} exceeds maxOrderUsd ${this.limits.maxOrderUsd}` };
    }

    return { ok: true };
  }
}
