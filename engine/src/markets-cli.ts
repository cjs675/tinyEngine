#!/usr/bin/env node
/**
 * CLI for syncing, storing, searching, and inspecting Tiny market IDs.
 *
 * Examples:
 *   npm run markets -w engine                     # sync trading markets + live tops/cards
 *   npm run markets -w engine -- --search btc     # search stored markets
 *   npm run markets -w engine -- --id <id|slug>   # inspect one stored market
 *   npm run markets -w engine -- --quoted         # only markets with live bid & ask
 *   npm run markets -w engine -- --all            # print all stored markets
 */

import { type CatalogQuery, TinyClient, ppmToCents } from "tinyxyz";
import { DEFAULT_MARKETS_FILE, MarketStore, type MarketRecord } from "./markets.ts";

function parseArgs(argv: string[]) {
  const out = {
    sync: false,
    all: false,
    quotedOnly: false,
    limit: 25,
    search: undefined as string | undefined,
    id: undefined as string | undefined,
    file: DEFAULT_MARKETS_FILE,
    status: "MARKET_STATUS_TRADING" as NonNullable<CatalogQuery["status"]>,
    noLive: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    if (arg === "--sync") out.sync = true;
    else if (arg === "--all") out.all = true;
    else if (arg === "--quoted") out.quotedOnly = true;
    else if (arg === "--no-live") out.noLive = true;
    else if (arg === "--search" && argv[i + 1]) out.search = argv[++i];
    else if (arg === "--id" && argv[i + 1]) out.id = argv[++i];
    else if (arg === "--limit" && argv[i + 1]) out.limit = Math.max(1, Number(argv[++i]) || 25);
    else if (arg === "--file" && argv[i + 1]) out.file = argv[++i]!;
    else if (arg === "--status" && argv[i + 1]) out.status = argv[++i]! as NonNullable<CatalogQuery["status"]>;
  }
  return out;
}

function fmtPrice(ppm: number | null): string {
  return ppm === null ? "-" : `${ppmToCents(ppm)}c`;
}

function printTable(rows: MarketRecord[]): void {
  if (!rows.length) {
    console.log("No matching markets found.");
    return;
  }
  console.log("market_id | bid | ask | spread | tick | slug | title");
  for (const m of rows) {
    console.log(
      [
        m.marketId,
        fmtPrice(m.bestBid),
        fmtPrice(m.bestAsk),
        fmtPrice(m.spreadPpm),
        fmtPrice(m.tickSize),
        m.slug ?? "-",
        m.title ?? "-",
      ].join(" | "),
    );
  }
}

async function main(): Promise<void> {
  const args = parseArgs(process.argv.slice(2));
  const store = new MarketStore(args.file);
  const loaded = store.load();

  const shouldSync = args.sync || !loaded || (!args.search && !args.id && !args.all && !args.quotedOnly);
  if (shouldSync) {
    const client = new TinyClient();
    const { synced, liveUpdated } = await store.sync(client, {
      status: args.status,
      includeLive: !args.noLive,
    });
    console.error(`Synced ${synced} market(s) (${liveUpdated} live) -> ${store.filePath}`);
  }

  if (args.id) {
    const found = store.get(args.id);
    if (!found) {
      console.error(`Market not found in store: ${args.id}`);
      process.exitCode = 1;
      return;
    }
    console.log(JSON.stringify(found, null, 2));
    return;
  }

  const limit = args.all ? undefined : args.limit;
  const rows = args.search
    ? store.search(args.search, limit)
    : store.list({ quotedOnly: args.quotedOnly, limit });

  printTable(rows);
}

main().catch((err: Error) => {
  console.error(`markets cli failed: ${err.message}`);
  process.exit(1);
});
