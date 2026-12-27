/**
 * Local JSON store for Tiny markets (catalog metadata + live card/top snapshot).
 * Makes looking up, filtering, and picking market IDs fast without rescanning the catalog.
 */

import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import type { CatalogMarket, CatalogQuery, MarketCard, TinyClient, TopPage } from "tinyxyz";

type TopRow = TopPage["data"][number];

export const DEFAULT_MARKETS_FILE = resolve(process.cwd(), "data/markets.json");

export interface MarketRecord {
  marketId: string;
  catalogId: number | null;
  slug: string | null;
  title: string | null;
  status: string | null;
  tags: string[];
  state: string | null;
  tradingMode: string | null;
  tickSize: number | null;
  feeRateBps: number | null;
  feeExponent: number | null;
  bestBid: number | null;
  bestAsk: number | null;
  spreadPpm: number | null;
  lastTradePrice: number | null;
  updatedAt: string;
}

export interface MarketStoreFile {
  updatedAt: string;
  count: number;
  markets: MarketRecord[];
}

export interface SyncOptions {
  status?: CatalogQuery["status"];
  maxPages?: number;
  includeLive?: boolean;
}

function chunk<T>(items: readonly T[], size: number): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < items.length; i += size) out.push(items.slice(i, i + size));
  return out;
}

export class MarketStore {
  readonly filePath: string;
  readonly #byId = new Map<string, MarketRecord>();
  readonly #bySlug = new Map<string, string>();
  updatedAt: string | null = null;

  constructor(filePath = DEFAULT_MARKETS_FILE) {
    this.filePath = filePath;
  }

  get size(): number {
    return this.#byId.size;
  }

  load(): boolean {
    if (!existsSync(this.filePath)) return false;
    const raw = JSON.parse(readFileSync(this.filePath, "utf8")) as MarketStoreFile;
    this.#byId.clear();
    this.#bySlug.clear();
    for (const m of raw.markets ?? []) this.#put(m);
    this.updatedAt = raw.updatedAt ?? null;
    return true;
  }

  save(): void {
    const dir = dirname(this.filePath);
    if (!existsSync(dir)) mkdirSync(dir, { recursive: true });
    const now = new Date().toISOString();
    this.updatedAt = now;
    const payload: MarketStoreFile = {
      updatedAt: now,
      count: this.#byId.size,
      markets: this.list(),
    };
    const tmp = `${this.filePath}.tmp`;
    writeFileSync(tmp, `${JSON.stringify(payload, null, 2)}\n`, "utf8");
    renameSync(tmp, this.filePath);
  }

  #put(record: MarketRecord): void {
    const id = record.marketId.toLowerCase();
    const normalized = { ...record, marketId: id };
    this.#byId.set(id, normalized);
    if (normalized.slug) this.#bySlug.set(normalized.slug.toLowerCase(), id);
  }

  upsert(record: MarketRecord): void {
    this.#put(record);
  }

  get(idOrSlug: string): MarketRecord | undefined {
    const key = idOrSlug.trim().toLowerCase();
    const direct = this.#byId.get(key);
    if (direct) return direct;
    const mapped = this.#bySlug.get(key);
    return mapped ? this.#byId.get(mapped) : undefined;
  }

  list(options: { quotedOnly?: boolean; limit?: number } = {}): MarketRecord[] {
    let rows = [...this.#byId.values()];
    if (options.quotedOnly) {
      rows = rows.filter((m) => m.bestBid !== null && m.bestAsk !== null);
    }
    rows.sort((a, b) => {
      // Quoted markets first, then tightest spread, then slug.
      const aQuoted = a.bestBid !== null && a.bestAsk !== null;
      const bQuoted = b.bestBid !== null && b.bestAsk !== null;
      if (aQuoted !== bQuoted) return aQuoted ? -1 : 1;
      if (a.spreadPpm !== null && b.spreadPpm !== null && a.spreadPpm !== b.spreadPpm) {
        return a.spreadPpm - b.spreadPpm;
      }
      return (a.slug ?? a.marketId).localeCompare(b.slug ?? b.marketId);
    });
    return options.limit !== undefined ? rows.slice(0, options.limit) : rows;
  }

  search(query: string, limit?: number): MarketRecord[] {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) return this.list({ limit });
    const matches = this.list().filter((m) => {
      const hay = `${m.marketId} ${m.slug ?? ""} ${m.title ?? ""} ${m.tags.join(" ")}`.toLowerCase();
      return words.every((w) => hay.includes(w));
    });
    return limit !== undefined ? matches.slice(0, limit) : matches;
  }

  async sync(client: TinyClient, options: SyncOptions = {}): Promise<{ synced: number; liveUpdated: number }> {
    const status = options.status ?? "MARKET_STATUS_TRADING";
    const maxPages = options.maxPages ?? 50;
    const includeLive = options.includeLive ?? true;
    const now = new Date().toISOString();

    const catalog: CatalogMarket[] = [];
    for await (const m of client.iterateMarkets({ status, pageSize: 100 }, maxPages)) {
      if (m.onchainMarketId) catalog.push(m);
    }

    const ids = [...new Set(catalog.map((m) => m.onchainMarketId!.toLowerCase()))];
    const topsById = new Map<string, TopRow>();
    const cardsById = new Map<string, MarketCard>();

    if (includeLive && ids.length) {
      for (const batch of chunk(ids, 64)) {
        const [topsRes, cardsRes] = await Promise.all([
          client.tops(batch).catch(() => ({ data: [] as TopRow[], unproven: [] as string[] })),
          client.marketCards(batch).catch(() => ({ data: [] as MarketCard[], unproven: [] as string[] })),
        ]);
        for (const t of topsRes.data) topsById.set(t.market_id.toLowerCase(), t);
        for (const c of cardsRes.data) cardsById.set(c.market_id.toLowerCase(), c);
      }
    }

    for (const m of catalog) {
      const id = m.onchainMarketId!.toLowerCase();
      const prev = this.#byId.get(id);
      const top = topsById.get(id);
      const card = cardsById.get(id);
      const bestBid = top ? top.best_bid : (prev?.bestBid ?? null);
      const bestAsk = top ? top.best_ask : (prev?.bestAsk ?? null);
      const spreadPpm = bestBid !== null && bestAsk !== null ? bestAsk - bestBid : null;

      this.#put({
        marketId: id,
        catalogId: m.id ?? prev?.catalogId ?? null,
        slug: m.slug ?? prev?.slug ?? null,
        title: m.title ?? prev?.title ?? null,
        status: m.status ?? prev?.status ?? null,
        tags: m.tags ?? prev?.tags ?? [],
        state: card?.state ?? prev?.state ?? null,
        tradingMode: card?.trading_mode ?? prev?.tradingMode ?? null,
        tickSize: card?.tick_size ?? prev?.tickSize ?? null,
        feeRateBps: card?.fee_rate_bps ?? prev?.feeRateBps ?? null,
        feeExponent: card?.fee_exponent ?? prev?.feeExponent ?? null,
        bestBid,
        bestAsk,
        spreadPpm,
        lastTradePrice: top ? top.last_trade_price : (prev?.lastTradePrice ?? null),
        updatedAt: now,
      });
    }

    this.save();
    return { synced: catalog.length, liveUpdated: Math.max(topsById.size, cardsById.size) };
  }
}
