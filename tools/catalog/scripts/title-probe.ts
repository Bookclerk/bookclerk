/** Rehearse two complete public prefixes against isolated objects, never the live map. */
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { CatalogClient } from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/client.ts";
import {
  catalogId,
  parseRecord,
  TITLE_SCHEME,
} from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
import { b2Bucket, bucketConfig, type CatalogBucket } from "../bucket.ts";
import type { RecordAnswer } from "../records.ts";
import { TITLE_MAP_BYTES, readTitles, TitleMapCache } from "../title-index.ts";
import { packShard, pageBytes, summary, type TitleRow } from "./title-pack.ts";
import { memoryBucket } from "../test-support/memory-bucket.ts";

/** Never use a request, caller's data or a workflow parameter to choose a key. */
const PROBE = "titles/probes/v2/";

/** Last operation, for safe diagnostics without request or response bodies. */
let stage = "initialization";

/** Compare complete plugin answers. Use the shipped build so no plugin SDK install is needed. */
async function measure(bucket: Pick<CatalogBucket, "get" | "put">, title: string, author: string) {
  const modulePath = "../../../crates/bookclerk-plugins/optional/metadata-catalog/modules/books.js";
  const { search } = (await import(modulePath)) as {
    search: (
      client: CatalogClient,
      params: { title: string; author: string },
    ) => Promise<unknown[]>;
  };
  const docs = new Map<string, ReturnType<typeof summary>>();
  let generation = "",
    prefix = "",
    source = "",
    calls = 0,
    bytes = 0,
    ms = 0;
  const rows: TitleRow[] = [];
  const client = new CatalogClient({
    fetch: async (url, init) => {
      const headers = new Headers(init.headers);
      headers.delete("x-catalog-view");
      stage = url.endsWith("/session") ? "session" : url.endsWith("/lookup") ? "lookup" : "records";
      const start = performance.now();
      const response = await fetch(url, { ...init, headers, signal: AbortSignal.timeout(30000) });
      console.log(stage, response.status);
      if (url.endsWith("/session")) return response;
      assert.equal(response.status, 200);
      const data = await response.arrayBuffer();
      ms += performance.now() - start;
      calls++;
      bytes += data.byteLength;
      const answer = JSON.parse(new TextDecoder().decode(data)) as {
        generation: string;
        rows?: Record<string, TitleRow[]>;
        records?: Record<string, RecordAnswer[]>;
        truncated?: string[];
        sources?: unknown;
      };
      if (!generation) generation = answer.generation;
      assert.equal(answer.generation, generation);
      if (answer.rows) {
        const keys = Object.keys(answer.rows);
        assert.equal(keys.length, 1);
        prefix = keys[0] ?? "";
        assert.match(prefix, /^[0-9a-f]{5}$/);
        for (const row of answer.rows[prefix] ?? []) if (row[1] === TITLE_SCHEME) rows.push(row);
      } else {
        assert.equal(answer.truncated?.length, 0);
        const revision = JSON.stringify(answer.sources ?? {});
        if (!source) source = revision;
        assert.equal(source, revision);
        for (const item of Object.values(answer.records ?? {}).flat()) {
          const parsed = parseRecord(item);
          if (parsed && parsed.letter !== "E") docs.set(parsed.id, summary(item));
        }
      }
      return new Response(data);
    },
  });
  const expected = await search(client, { title, author });
  assert.ok(expected.length > 0 && rows.length > 0);
  const baseline = { calls, bytes, httpMs: Math.round(ms) };
  // Fetch the other members of the prefix once, outside the measured lookup.
  const workIds = [...new Set(rows.map((row) => catalogId("W", row[2])))];
  for (const kind of ["W", "P"] as const) {
    const ids =
      kind === "W"
        ? workIds
        : [
            ...new Set(
              workIds.flatMap((id) => parseRecord(docs.get(id))?.authors.slice(0, 6) ?? []),
            ),
          ];
    const missing = ids.filter((id) => !docs.has(id));
    assert.ok(missing.length <= 350);
    for (let i = 0; i < missing.length; i += 50) {
      await new Promise((resolve) => setTimeout(resolve, 2600));
      await client.records(missing.slice(i, i + 50), kind, []);
    }
  }
  stage = "packing";
  const page = pageBytes("v2", prefix, rows, (id) => docs.get(id));
  assert.ok(page);
  const shard = packShard(new Map([[Number.parseInt(prefix.slice(3), 16), page]]));
  const hash = createHash("sha256").update(shard).digest();
  const object = PROBE + hash.toString("hex") + ".bin";
  const directory = Buffer.alloc(TITLE_MAP_BYTES);
  hash.copy(directory, Number.parseInt(prefix.slice(0, 3), 16) * 32);
  const mapKey = PROBE + createHash("sha256").update(directory).digest("hex") + ".map";
  for (const [key, file] of [
    [object, shard],
    [mapKey, directory],
  ] as const) {
    stage = "checking existing B2 object";
    if (!(await bucket.get(key))) {
      stage = "writing B2 object";
      await bucket.put(key, new Uint8Array(file));
    }
    stage = "verifying B2 upload";
    assert.ok(file.equals((await bucket.get(key)) ?? new Uint8Array()));
    if (key === mapKey) {
      try {
        const trial = await bucket.get(key, { offset: 0, length: file.length });
        console.log("Full map range matched", !!trial && file.equals(trial));
      } catch (error) {
        console.log(
          "Full map range refused",
          error instanceof Error && error.message.endsWith("did not honour the range"),
        );
      }
    }
  }
  const indexed = [];
  const maps = new TitleMapCache();
  for (let run = 0; run < 3; run++) {
    stage = "B2 range read";
    let ranges = 0,
      elapsed = 0;
    const fast = new CatalogClient({
      workBits: 0,
      fetch: async (url, init) => {
        if (url.endsWith("/session")) return Response.json({ token: "local", expires_in: 3600 });
        assert.equal(init.body, JSON.stringify({ prefixes: [prefix] }));
        const start = performance.now();
        const result = await readTitles(
          PROBE,
          prefix,
          generation,
          async (key, offset, length) => {
            const path = key === PROBE + "/shards.bin" ? mapKey : object;
            if (path === object)
              assert.equal(key, "titles/objects/v2/" + hash.toString("hex") + ".bin");
            stage = path === mapKey ? "map" : offset === 0 ? "directory" : "page";
            const data = await bucket.get(path, path === mapKey ? undefined : { offset, length });
            console.log(stage, data?.length === length);
            ranges++;
            assert.ok(data);
            return data;
          },
          maps,
        );
        elapsed += performance.now() - start;
        stage = "validating indexed page";
        assert.ok(result);
        return Response.json(result);
      },
    });
    const actual = await search(fast, { title, author });
    stage = "comparing answers";
    assert.deepEqual(actual, expected);
    indexed.push({ ranges, readMs: Math.round(elapsed) });
  }
  console.log(
    JSON.stringify({ title, baseline, indexed, pageBytes: page.length, results: expected.length }),
  );
}

/** A rehearsal runs the same code without B2 credentials or writes. */
const local = process.argv[2] === "--memory";
const bucket = local
  ? memoryBucket()
  : b2Bucket(
      bucketConfig({
        B2_BUCKET: "bookclerk-catalog",
        B2_KEY_ID: process.env["B2_KEY_ID"] ?? "",
        B2_APPLICATION_KEY: process.env["B2_APPLICATION_KEY"] ?? "",
      }),
    );
console.log(
  local
    ? "In-memory rehearsal, live legacy API"
    : "Direct B2 ranges from the runner, live legacy API",
);
try {
  stage = "B2 manifest preflight";
  if (!local) assert.ok(await bucket.get("manifest.json"));
  console.log("Storage ready");
  await measure(bucket, "Dune", "Frank Herbert");
  await measure(bucket, "Pride and Prejudice", "Jane Austen");
} catch (error) {
  if (local) throw error;
  const status =
    error instanceof Error && "status" in error && typeof error.status === "number"
      ? error.status
      : undefined;
  const location =
    error instanceof Error
      ? error.stack
          ?.split("\n")
          .slice(1)
          .flatMap((line) => line.match(/(?:title-probe|bucket|client)\.ts:\d+/g) ?? [])
      : [];
  console.error({ stage, status, location });
  throw new Error("Title probe failed");
}
