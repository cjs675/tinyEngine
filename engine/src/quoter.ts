/**
 * Pure two-sided quoting math for YES/NO prediction markets.
 *
 * Uses integer ppm prices (1,000..999,000) and micro-shares (1 share = 1,000,000).
 * Always emits non-crossing `post_only` quotes snapped to the market tick grid.
 */

import { MAX_PRICE, MICRO, MIN_PRICE, type OpenOrder, type OrderBook, type Side } from "tinyxyz";

export interface QuoteParams {
  /** Base order size in micro-shares (must be >= 5 shares for post_only). */
  orderSize: bigint;
  /** Half-spread from reservation price, in ppm (e.g. 20_000 = 2 cents). */
  halfSpreadPpm: number;
  /** Price shift per 1 full share of net YES inventory, in ppm. */
  skewPerSharePpm: number;
  /** Absolute net YES inventory limit in micro-shares. */
  maxInventory: bigint;
  /** Market tick size in ppm (multiple of 1,000). */
  tickSize: number;
  /** Minimum move (in ticks) before cancelling and replacing an existing quote. */
  requoteThresholdTicks: number;
  /** Optional minimum spread in ppm required to stay quoted (skip dead/ultra-tight books). */
  minBookSpreadPpm?: number;
}

export interface DesiredQuote {
  side: Side;
  price: number;
  amount: bigint;
}

export interface DesiredQuotes {
  bid: DesiredQuote | null;
  ask: DesiredQuote | null;
  mid: number | null;
  reservation: number | null;
}

export interface QuoteDiff {
  cancelOrderIds: string[];
  placeOrders: DesiredQuote[];
}

function floorToTick(price: number, tickSize: number): number {
  return Math.floor(price / tickSize) * tickSize;
}

function ceilToTick(price: number, tickSize: number): number {
  return Math.ceil(price / tickSize) * tickSize;
}

/**
 * Computes desired bid/ask YES quotes given the current local book and net YES position.
 * Returns null quotes when the book is empty, crossed, or at an inventory limit.
 */
export function computeQuotes(book: OrderBook, netPositionMicro: bigint, params: QuoteParams): DesiredQuotes {
  const bestBid = book.bestBid();
  const bestAsk = book.bestAsk();
  if (bestBid === null || bestAsk === null || bestBid >= bestAsk) {
    return { bid: null, ask: null, mid: null, reservation: null };
  }
  if (params.minBookSpreadPpm !== undefined && bestAsk - bestBid < params.minBookSpreadPpm) {
    return { bid: null, ask: null, mid: null, reservation: null };
  }

  const tick = Math.max(1_000, params.tickSize);
  const mid = Math.round((bestBid + bestAsk) / 2);

  // Positive netPosition = long YES -> shift reservation price down to attract sellers of our inventory.
  const netShares = Number(netPositionMicro) / Number(MICRO);
  const skew = Math.round(netShares * params.skewPerSharePpm);
  const reservation = mid - skew;

  let bidPrice: number | null = floorToTick(reservation - params.halfSpreadPpm, tick);
  let askPrice: number | null = ceilToTick(reservation + params.halfSpreadPpm, tick);

  // Keep quotes passive (post_only): never cross or lock the opposite top of book.
  if (bidPrice >= bestAsk) bidPrice = floorToTick(bestAsk - tick, tick);
  if (askPrice <= bestBid) askPrice = ceilToTick(bestBid + tick, tick);

  // Clamp to valid exchange price bounds.
  const minValid = ceilToTick(MIN_PRICE, tick);
  const maxValid = floorToTick(MAX_PRICE, tick);
  if (bidPrice < minValid || bidPrice > maxValid) bidPrice = null;
  if (askPrice < minValid || askPrice > maxValid) askPrice = null;

  // Never self-cross.
  if (bidPrice !== null && askPrice !== null && bidPrice >= askPrice) {
    bidPrice = null;
    askPrice = null;
  }

  // Respect inventory limits: stop quoting the side that would increase risk further.
  if (netPositionMicro >= params.maxInventory) bidPrice = null;
  if (netPositionMicro <= -params.maxInventory) askPrice = null;

  return {
    bid: bidPrice !== null ? { side: "buy", price: bidPrice, amount: params.orderSize } : null,
    ask: askPrice !== null ? { side: "sell", price: askPrice, amount: params.orderSize } : null,
    mid,
    reservation,
  };
}

/**
 * Diffs desired quotes against currently open orders on the market.
 * Preserves resting orders within `requoteThresholdTicks * tickSize` to save rate limits and queue priority.
 */
export function diffQuotes(
  desired: DesiredQuotes,
  openOrders: readonly OpenOrder[],
  tickSize: number,
  requoteThresholdTicks: number,
): QuoteDiff {
  const threshold = Math.max(0, requoteThresholdTicks) * Math.max(1_000, tickSize);
  const cancelOrderIds: string[] = [];
  const placeOrders: DesiredQuote[] = [];

  for (const side of ["buy", "sell"] as const) {
    const target = side === "buy" ? desired.bid : desired.ask;
    const live = openOrders.filter((o) => o.side === side);

    if (!target) {
      for (const o of live) cancelOrderIds.push(o.order_id);
      continue;
    }

    // Keep at most one matching order on this side; cancel duplicates.
    let kept = false;
    for (const o of live) {
      const priceDiff = Math.abs(o.price - target.price);
      const sizeMatches = BigInt(o.remaining) === target.amount;
      if (!kept && priceDiff <= threshold && sizeMatches) {
        kept = true;
      } else {
        cancelOrderIds.push(o.order_id);
      }
    }

    if (!kept) placeOrders.push(target);
  }

  return { cancelOrderIds, placeOrders };
}
