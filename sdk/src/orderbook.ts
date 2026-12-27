/** A local aggregated order book for one market (`websocket-market-data.md#keep-a-local-order-book`). */

import type { BookLevel } from "./types.ts";

export interface Level {
  price: number;
  size: bigint;
  orders: number;
}

export interface PriceChange {
  side: "buy" | "sell";
  price: number;
  size: string;
  orders: number;
}

export class OrderBook {
  readonly marketId: string;
  readonly bids = new Map<number, Level>();
  readonly asks = new Map<number, Level>();
  lastTradePrice: number | null = null;
  epoch: string | null = null;
  updateSeq: string | null = null;
  #bestBid: number | null = null;
  #bestAsk: number | null = null;

  constructor(marketId: string) {
    this.marketId = marketId;
  }

  /** Replaces the whole book with a `book` message (or a REST book page). */
  replace(book: { bids: BookLevel[]; asks: BookLevel[]; last_trade_price: number | null; epoch?: string | null; update_seq?: string | null }): void {
    this.bids.clear();
    this.asks.clear();
    let bestBid: number | null = null;
    for (const level of book.bids) {
      this.bids.set(level.price, { price: level.price, size: BigInt(level.size), orders: level.orders });
      if (bestBid === null || level.price > bestBid) bestBid = level.price;
    }
    let bestAsk: number | null = null;
    for (const level of book.asks) {
      this.asks.set(level.price, { price: level.price, size: BigInt(level.size), orders: level.orders });
      if (bestAsk === null || level.price < bestAsk) bestAsk = level.price;
    }
    this.#bestBid = bestBid;
    this.#bestAsk = bestAsk;
    // null means "not known": keep a price you already have.
    if (book.last_trade_price !== null) this.lastTradePrice = book.last_trade_price;
    this.epoch = book.epoch ?? null;
    this.updateSeq = book.update_seq ?? null;
  }

  /**
   * Applies one `price_change`. An entry carries the whole new size of its level,
   * so a repeated message changes nothing. Size "0" removes the level.
   */
  apply(changes: readonly PriceChange[], coords?: { epoch?: string | null; update_seq?: string | null }): void {
    let bidDirty = false;
    let askDirty = false;
    for (const change of changes) {
      const isBuy = change.side === "buy";
      const side = isBuy ? this.bids : this.asks;
      const size = BigInt(change.size);
      if (size === 0n) {
        if (side.delete(change.price)) {
          if (isBuy && change.price === this.#bestBid) bidDirty = true;
          else if (!isBuy && change.price === this.#bestAsk) askDirty = true;
        }
      } else {
        side.set(change.price, { price: change.price, size, orders: change.orders });
        if (isBuy) {
          if (this.#bestBid === null || change.price > this.#bestBid) {
            this.#bestBid = change.price;
            bidDirty = false;
          }
        } else if (this.#bestAsk === null || change.price < this.#bestAsk) {
          this.#bestAsk = change.price;
          askDirty = false;
        }
      }
    }
    if (bidDirty) this.#bestBid = this.#recomputeBestBid();
    if (askDirty) this.#bestAsk = this.#recomputeBestAsk();
    if (coords?.epoch !== undefined) this.epoch = coords.epoch;
    if (coords?.update_seq !== undefined) this.updateSeq = coords.update_seq;
  }

  #recomputeBestBid(): number | null {
    let best: number | null = null;
    for (const price of this.bids.keys()) if (best === null || price > best) best = price;
    return best;
  }

  #recomputeBestAsk(): number | null {
    let best: number | null = null;
    for (const price of this.asks.keys()) if (best === null || price < best) best = price;
    return best;
  }

  bestBid(): number | null {
    return this.#bestBid;
  }

  bestAsk(): number | null {
    return this.#bestAsk;
  }

  /** True while the best bid sits at or above the best ask (a mid-update moment: do not trade on it). */
  isCrossed(): boolean {
    const bid = this.bestBid();
    const ask = this.bestAsk();
    return bid !== null && ask !== null && bid >= ask;
  }

  /** Levels best first. */
  levels(side: "bids" | "asks", depth = Infinity): Level[] {
    const list = [...(side === "bids" ? this.bids : this.asks).values()];
    list.sort((a, b) => (side === "bids" ? b.price - a.price : a.price - b.price));
    return list.slice(0, depth);
  }

  /** Total micro-shares available at or better than `limit` on the side a taker would hit. */
  depthTo(takerSide: "buy" | "sell", limit: number): bigint {
    let total = 0n;
    if (takerSide === "buy") {
      for (const level of this.asks.values()) if (level.price <= limit) total += level.size;
    } else {
      for (const level of this.bids.values()) if (level.price >= limit) total += level.size;
    }
    return total;
  }

  toJSON() {
    const out = (levels: Level[]) => levels.map((l) => ({ price: l.price, size: l.size.toString(), orders: l.orders }));
    return {
      market_id: this.marketId,
      bids: out(this.levels("bids")),
      asks: out(this.levels("asks")),
      last_trade_price: this.lastTradePrice,
      epoch: this.epoch,
      update_seq: this.updateSeq,
    };
  }
}
