/** Verify the same private prefix request an installation makes with podcast records enabled. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { URL } from "node:url";
import {
  catalogIdHex,
  parseRecords,
  PATHS,
  prefixOf,
} from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";

/**
 * Confirm that the book fixtures are readable beside the paired podcast catalog.
 * @param send - An authenticated POST over the existing validation session.
 */
export async function checkRecords(
  send: (path: string, body: string) => Promise<Response>,
): Promise<void> {
  const books = JSON.parse(
    readFileSync(new URL("./book-replay.json", import.meta.url), "utf8"),
  ) as [string, string[]][];
  const ids = books[0]![1].slice(0, 8);
  const prefixes = new Set(ids.map((id) => prefixOf(catalogIdHex(id, "W")!)));
  assert.equal(prefixes.size, 8);
  const response = await send(PATHS.records, JSON.stringify({ prefixes: [...prefixes].sort() }));
  assert.equal(response.status, 200);
  assert.match(response.headers.get("cache-control") ?? "", /no-store/);
  const { records } = parseRecords(await response.json(), prefixes);
  assert.ok(ids.every((id) => records.has(id)));
  console.log(JSON.stringify({ recordPrefixes: prefixes.size, verifiedWorks: ids.length }));
}
