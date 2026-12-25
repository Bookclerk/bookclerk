/**
 * A stand-in catalog service that answers from the fixtures. The service's
 * own test (`tools/catalog/plugin-contract.test.ts`) keeps the fixtures
 * equal to what the real one answers.
 */

import { readFileSync } from "node:fs";

import type { Identifier, MetadataLookupParams } from "@bookclerk/plugin-sdk/workerd";

import { CatalogClient, type ClientOptions } from "../../src/client.ts";
import { PATHS } from "../../src/protocol.ts";

/** The fixtures' fixed clock, in milliseconds. */
export const NOW_MS = 1_796_800_000_000;

/**
 * A fixture.
 *
 * @param name - File name under `test/fixtures/`, without its extension.
 * @returns The parsed answer.
 */
export function fixture(name: string): Record<string, unknown> {
  const text = readFileSync(new URL(`../fixtures/${name}.json`, import.meta.url), "utf8");
  return JSON.parse(text) as Record<string, unknown>;
}

/** One request the stand-in saw. */
export interface Seen {
  /** Its path. */
  readonly path: string;
  /** Its bearer token, if any. */
  readonly token: string | undefined;
  /** The prefixes it asked for; empty for a sign-in. */
  readonly prefixes: readonly string[];
}

/**
 * A client of a stand-in service.
 *
 * @param change - Replaces an answer by returning one, given the request
 *   and how many came before it.
 * @param options - Client options that differ from the fast defaults.
 * @returns The client and the requests it sent.
 */
export function service(
  change: (seen: Seen, count: number) => Response | undefined = () => undefined,
  options: Partial<ClientOptions> = {},
): { client: CatalogClient; seen: Seen[] } {
  const rows = Object.assign(
    {},
    ...["lookup", "titles"].map((name) => fixture(name).rows),
  ) as Record<string, unknown>;
  const records = Object.assign(
    {},
    ...["editions", "works", "people"].map((name) => fixture(name).records),
  ) as Record<string, unknown>;
  const seen: Seen[] = [];
  let tokens = 0;
  // Waiting for a turn moves the clock instead of taking time.
  let clock = NOW_MS;
  const client = new CatalogClient({
    now: () => clock,
    sleep: async (ms) => {
      clock += ms;
    },
    workBits: 4,
    fetch: async (url, init) => {
      const path = new URL(url).pathname;
      const body = JSON.parse(init.body as string) as { prefixes?: string[] };
      const request: Seen = {
        path,
        token: new Headers(init.headers).get("authorization")?.replace("Bearer ", ""),
        prefixes: body.prefixes ?? [],
      };
      const changed = change(request, seen.length);
      seen.push(request);
      if (changed !== undefined) return changed;
      if (path === PATHS.session)
        return Response.json({ token: `token-${++tokens}`, tier: "basic", expires_in: 3600 });
      const all = path === PATHS.lookup ? rows : records;
      const found = Object.fromEntries(request.prefixes.map((p) => [p, all[p] ?? []]));
      return Response.json(
        path === PATHS.lookup
          ? { generation: "ol-2026-12-01", rows: found }
          : { generation: "ol-2026-12-01", records: found, truncated: [] },
      );
    },
    ...options,
  });
  return { client, seen };
}

/**
 * Lookup params as the host sends them to a provider without an account.
 *
 * @param identifiers - The identifiers to look up.
 * @returns The params.
 */
export function lookupParams(identifiers: Identifier[]): MetadataLookupParams {
  return {
    identifiers,
    credential: { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false },
  };
}
