/**
 * Event-driven live market-making runner.
 *
 * - Syncs clock & loads live market cards (tick size + fee terms).
 * - Arms exchange heartbeat window so dead processes auto-cancel all orders.
 * - Coalesces WS book & user events per market with `minRequoteMs`.
 * - Cancels stale/drifted orders and places risk-checked `post_only` quotes.
 * - Trips kill switch on repeated errors, cancelling all open orders.
 */

import { type FeeTerms, type MarketCard, type MarketStream, type OpenOrder, type OrderInput, type TinyClient, type UserStream } from "tinyxyz";
import type { EngineConfig } from "./config.ts";
import { computeQuotes, diffQuotes } from "./quoter.ts";
import { RiskGuard } from "./risk.ts";

export interface MarketMeta {
  marketId: string;
  tickSize: number;
  feeTerms: FeeTerms;
  open: boolean;
  postOnlyAllowed: boolean;
  lastBookMs: number;
}

export interface RunnerDeps {
  client: TinyClient;
  marketStream: MarketStream;
  userStream: UserStream;
  config: EngineConfig;
  now?: () => number;
  log?: (event: string, data?: Record<string, unknown>) => void;
}

export class MarketMakerRunner {
  readonly risk: RiskGuard;
  readonly #client: TinyClient;
  readonly #marketStream: MarketStream;
  readonly #userStream: UserStream;
  readonly #config: EngineConfig;
  readonly #now: () => number;
  readonly #log: (event: string, data?: Record<string, unknown>) => void;
  readonly #meta = new Map<string, MarketMeta>();
  readonly #lastRequote = new Map<string, number>();
  readonly #inFlight = new Set<string>();
  readonly #dirty = new Set<string>();
  readonly #pendingTimers = new Map<string, ReturnType<typeof setTimeout>>();
  readonly #unsubs: (() => void)[] = [];
  #heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  #running = false;
  #stopping = false;

  constructor(deps: RunnerDeps) {
    this.#client = deps.client;
    this.#marketStream = deps.marketStream;
    this.#userStream = deps.userStream;
    this.#config = deps.config;
    this.#now = deps.now ?? (() => Date.now());
    this.#log = deps.log ?? ((event, data) => console.log(JSON.stringify({ ts: this.#now(), event, ...data })));
    this.risk = new RiskGuard(deps.config.risk);
  }

  get running(): boolean {
    return this.#running;
  }

  async start(): Promise<void> {
    if (this.#running) return;
    if (!this.#client.canSign) {
      throw new Error("MarketMakerRunner requires signing credentials (TINY_ADDRESS, TINY_API_KEY, TINY_SECRET, TINY_SIGNER_KEY, TINY_WALLET)");
    }
    this.#running = true;
    this.#stopping = false;

    const { offsetMs, rttMs } = await this.#client.syncClock();
    this.#log("clock_synced", { offsetMs, rttMs });

    // Load market metadata (tick size, fee schedule, trading mode).
    const cards = await this.#client.marketCards(this.#config.markets);
    for (const card of cards.data) this.#updateMeta(card);
    for (const id of this.#config.markets) {
      if (!this.#meta.has(id)) {
        throw new Error(`Market card unavailable or unproven for ${id}`);
      }
    }

    // Arm dead-man switch heartbeat before placing any orders.
    await this.#client.setHeartbeatWindow(this.#config.heartbeatWindowMs);
    this.#log("heartbeat_armed", { windowMs: this.#config.heartbeatWindowMs });
    this.#heartbeatTimer = setInterval(() => {
      if (!this.#running || this.risk.killed) return;
      void this.#client.heartbeat().catch((err: Error) => {
        this.#handleError("heartbeat", err);
      });
    }, this.#config.heartbeatIntervalMs);
    this.#heartbeatTimer.unref?.();

    this.#unsubs.push(
      this.#marketStream.on("book", (marketId) => {
        const meta = this.#meta.get(marketId);
        if (!meta) return;
        meta.lastBookMs = this.#now();
        this.#scheduleRequote(marketId);
      }),
      this.#marketStream.on("card", (card) => {
        if (!this.#meta.has(card.market_id)) return;
        this.#updateMeta(card);
        this.#scheduleRequote(card.market_id);
      }),
      this.#marketStream.on("error", (err) => this.#log("market_stream_error", { message: err.message })),
      this.#userStream.on("resync", () => {
        for (const id of this.#config.markets) this.#scheduleRequote(id);
      }),
      this.#userStream.on("event", (event) => {
        const marketId = (event as { market_id?: string }).market_id;
        if (marketId && this.#meta.has(marketId)) this.#scheduleRequote(marketId);
      }),
      this.#userStream.on("error", (err) => this.#log("user_stream_error", { message: err.message })),
    );

    this.#marketStream.subscribe(this.#config.markets);
    this.#marketStream.start();
    this.#userStream.start();
    this.#log("engine_started", { markets: this.#config.markets });
  }

  /** Stops quoting, cancels all open orders, disarms heartbeat, and closes streams. */
  async stop(reason = "shutdown"): Promise<void> {
    if (this.#stopping) return;
    this.#stopping = true;
    this.#running = false;
    this.#log("engine_stopping", { reason });

    if (this.#heartbeatTimer) {
      clearInterval(this.#heartbeatTimer);
      this.#heartbeatTimer = null;
    }
    for (const timer of this.#pendingTimers.values()) clearTimeout(timer);
    this.#pendingTimers.clear();
    for (const unsub of this.#unsubs) unsub();
    this.#unsubs.length = 0;

    this.#marketStream.stop();
    this.#userStream.stop();

    try {
      await this.#client.cancelAll();
      this.#log("cancel_all_sent", { reason });
    } catch (err) {
      this.#log("cancel_all_failed", { message: (err as Error).message });
    }

    try {
      await this.#client.setHeartbeatWindow(0);
      this.#log("heartbeat_disarmed");
    } catch (err) {
      this.#log("heartbeat_disarm_failed", { message: (err as Error).message });
    }
  }

  /** Triggers one requote cycle for a market (public for deterministic unit tests). */
  async requoteMarket(marketId: string): Promise<void> {
    if (!this.#running || this.risk.killed) return;
    const meta = this.#meta.get(marketId);
    if (!meta) return;

    if (this.#inFlight.has(marketId)) {
      this.#dirty.add(marketId);
      return;
    }

    this.#inFlight.add(marketId);
    this.#lastRequote.set(marketId, this.#now());

    try {
      const state = this.#userStream.state();
      if (!state) return; // wait for initial user snapshot

      const openOrders = state.openOrders(marketId);
      const fresh = this.risk.checkBookFresh(meta.lastBookMs, this.#now());
      const canQuote = fresh.ok && meta.open && meta.postOnlyAllowed && this.#marketStream.isReady(marketId);

      if (!canQuote) {
        if (openOrders.length) {
          await this.#cancelIds(marketId, openOrders.map((o) => o.order_id));
        }
        return;
      }

      const book = this.#marketStream.books.get(marketId);
      if (!book) return;

      const posInfo = state.positions.get(marketId);
      const netPos = posInfo ? BigInt(posInfo.position) : 0n;

      const desired = computeQuotes(book, netPos, {
        orderSize: this.#config.orderSize,
        halfSpreadPpm: this.#config.halfSpreadPpm,
        skewPerSharePpm: this.#config.skewPerSharePpm,
        maxInventory: this.#config.risk.maxInventoryShares,
        tickSize: meta.tickSize,
        requoteThresholdTicks: this.#config.requoteThresholdTicks,
      });

      const diff = diffQuotes(desired, openOrders, meta.tickSize, this.#config.requoteThresholdTicks);

      if (diff.cancelOrderIds.length) {
        await this.#cancelIds(marketId, diff.cancelOrderIds);
      }

      const remainingSlots = openOrders.length - diff.cancelOrderIds.length;
      const toPlace: OrderInput[] = [];
      let projectedCount = Math.max(0, remainingSlots);

      for (const quote of diff.placeOrders) {
        const check = this.risk.validateOrder(quote, {
          tickSize: meta.tickSize,
          feeTerms: meta.feeTerms,
          netPositionMicro: netPos,
          openOrdersCount: projectedCount,
        });
        if (!check.ok) {
          this.#log("order_blocked", { marketId, side: quote.side, price: quote.price, reason: check.reason });
          continue;
        }
        toPlace.push({
          marketId,
          side: quote.side,
          price: quote.price,
          amount: quote.amount,
          kind: "post_only",
          tickSize: meta.tickSize,
        });
        projectedCount++;
      }

      if (toPlace.length === 1) {
        const res = await this.#client.placeOrder(toPlace[0]!);
        this.#log("order_placed", { marketId, status: res.status, salt: res.salt });
      } else if (toPlace.length > 1) {
        const res = await this.#client.placeBatch(toPlace);
        this.#log("batch_placed", { marketId, httpStatus: res.httpStatus, count: res.results.length });
      }

      this.risk.recordSuccess();
    } catch (err) {
      this.#handleError(`requote:${marketId}`, err as Error);
    } finally {
      this.#inFlight.delete(marketId);
      if (this.#dirty.delete(marketId) && this.#running && !this.risk.killed) {
        this.#scheduleRequote(marketId);
      }
    }
  }

  async #cancelIds(marketId: string, orderIds: string[]): Promise<void> {
    if (orderIds.length === 1) {
      await this.#client.cancelOrder({ marketId, orderId: orderIds[0]! });
    } else {
      await this.#client.cancelOrders({ marketId, orderIds: orderIds.slice(0, 16) });
    }
    this.#log("orders_canceled", { marketId, count: orderIds.length });
  }

  #scheduleRequote(marketId: string): void {
    if (!this.#running || this.risk.killed || this.#pendingTimers.has(marketId)) return;
    const elapsed = this.#now() - (this.#lastRequote.get(marketId) ?? -Infinity);
    const wait = Math.max(0, this.#config.minRequoteMs - elapsed);
    const timer = setTimeout(() => {
      this.#pendingTimers.delete(marketId);
      void this.requoteMarket(marketId);
    }, wait);
    timer.unref?.();
    this.#pendingTimers.set(marketId, timer);
  }

  #updateMeta(card: MarketCard): void {
    const existing = this.#meta.get(card.market_id);
    const tickSize = card.tick_size ?? existing?.tickSize ?? 10_000;
    const feeTerms: FeeTerms = {
      feeRateBps: card.fee_rate_bps ?? existing?.feeTerms.feeRateBps ?? 0,
      feeExponent: card.fee_exponent ?? existing?.feeTerms.feeExponent ?? 1,
    };
    const mode = card.trading_mode ?? "normal";
    this.#meta.set(card.market_id, {
      marketId: card.market_id,
      tickSize,
      feeTerms,
      open: card.state === "open",
      postOnlyAllowed: mode === "normal" || mode === "post_only",
      lastBookMs: existing?.lastBookMs ?? 0,
    });
  }

  #handleError(where: string, error: Error): void {
    this.#log("engine_error", { where, message: error.message });
    if (this.risk.recordError(`${where}: ${error.message}`)) {
      this.#log("kill_switch_tripped", { reason: this.risk.killReason });
      void this.stop(`kill_switch: ${this.risk.killReason}`);
    }
  }

  /** Test/introspection helper for currently tracked open orders. */
  protected openOrders(marketId: string): OpenOrder[] {
    return this.#userStream.state()?.openOrders(marketId) ?? [];
  }
}
