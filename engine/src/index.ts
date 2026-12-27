/**
 * tinyxyz-engine: live market-making strategy engine for tiny.xyz.
 *
 * Exports pure quoter/risk modules and MarketMakerRunner, and acts as the
 * CLI entry point when invoked directly (`node dist/index.js`).
 */

import { pathToFileURL } from "node:url";
import { MarketStream, TinyClient, UserStream } from "tinyxyz";
import { loadEngineConfig } from "./config.ts";
import { MarketMakerRunner } from "./runner.ts";

export * from "./config.ts";
export * from "./markets.ts";
export * from "./quoter.ts";
export * from "./risk.ts";
export * from "./runner.ts";

async function main(): Promise<void> {
  const config = loadEngineConfig(process.env);
  const client = TinyClient.fromEnv(process.env);
  if (!client.canSign || !client.address) {
    throw new Error("Missing TINY_ADDRESS, TINY_API_KEY, TINY_SECRET, TINY_SIGNER_KEY, or TINY_WALLET");
  }

  const credentials = {
    address: process.env.TINY_ADDRESS!,
    apiKey: process.env.TINY_API_KEY!,
    secret: process.env.TINY_SECRET!,
  };

  const marketStream = new MarketStream();
  const userStream = new UserStream({
    credentials,
    readSnapshot: (account) => client.snapshot({ account }),
    clock: () => client.now(),
  });

  const runner = new MarketMakerRunner({ client, marketStream, userStream, config });

  const shutdown = (sig: string) => {
    void runner.stop(sig).finally(() => process.exit(0));
  };
  process.once("SIGINT", () => shutdown("SIGINT"));
  process.once("SIGTERM", () => shutdown("SIGTERM"));

  await runner.start();
}

const isEntrypoint = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isEntrypoint) {
  main().catch((err: Error) => {
    console.error(`tinyxyz-engine failed: ${err.message}`);
    process.exit(1);
  });
}
