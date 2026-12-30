// MCP answers: discovery, the tool list and each tool over in-memory files.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { compareBytes, indexKey, indexShard, INDEX_SHARDS, normalize } from "./identifiers.ts";
import { formatId } from "./ids.ts";
import { librivoxEditionId } from "./librivox-records.ts";
import { MCP_ERRORS, MCP_VERSION, META_SERVER } from "./mcp-request.ts";
import { answerMcp, SERVER_INFO, type McpContext } from "./mcp-server.ts";
import { TOOLS } from "./mcp-tools.ts";
import { nameFiles, RECORD_LAYOUT } from "./name-files.ts";
import { nameFilePath } from "./name-import.ts";
import { buildNameRun } from "./name-runs.ts";
import { NAME_KINDS } from "./names.ts";
import { writeIndexFile } from "./parquet-index.ts";
import { LINK_NAME, RECORD_KINDS, recordKey } from "./records.ts";
import { BLOCK, FooterCache, indexPath, type Manifest } from "./storage.ts";

const generation = "g-mcp";
const files = new Map<string, Uint8Array>();
const isbn = normalize("isbn", "978-0-306-40615-7");
if (isbn === undefined) throw new Error("test ISBN does not normalize");
const key = await indexKey(isbn);
const edition = Uint8Array.of(0x44, 0x55, 0x60, ...new Array<number>(13).fill(1));
const work = Uint8Array.of(0x44, 0x55, 0x6f, ...new Array<number>(13).fill(2));
const person = Uint8Array.of(0x77, 0x88, 0x90, ...new Array<number>(13).fill(3));
// LibraryThing numbers works: a number whose key falls in the ISBN's shard,
// so one index file serves both.
const shard = indexShard(key);
let thing = { scheme: "librarything" as const, value: "1" };
let thingKey = await indexKey(thing);
for (let n = 2; indexShard(thingKey) !== shard; n++) {
  thing = { ...thing, value: String(n) };
  thingKey = await indexKey(thing);
}
const index = new Uint8Array(
  writeIndexFile(
    [
      { key, scheme: 1, cid: edition },
      // Same key under another scheme: not an ISBN match.
      { key, scheme: 2, cid: work },
      { key: thingKey, scheme: 9, cid: work },
    ].sort((a, b) => compareBytes(a.key, b.key)),
    500,
  ),
);
files.set(indexPath(generation, shard), index);
const recordFiles = [
  ...nameFiles(
    buildNameRun([
      {
        key: recordKey(edition),
        name: '{"title":"Plato"}',
        kind: RECORD_KINDS.edition,
        cid: edition,
      },
      { key: recordKey(work), name: '{"title":"Plato"}', kind: RECORD_KINDS.work, cid: work },
      { key: recordKey(work), name: LINK_NAME, kind: RECORD_KINDS.editionOf, cid: edition },
      { key: recordKey(person), name: '{"name":"A"}', kind: RECORD_KINDS.person, cid: person },
    ]),
    1000,
    undefined,
    RECORD_LAYOUT,
  ),
].map(({ first, bytes }, i) => {
  const path = nameFilePath(generation, "records", 0, i);
  files.set(path, bytes);
  return { path, first, size: bytes.length };
});
const nameList = [
  ...nameFiles(
    buildNameRun([
      { key: "plato", name: "Plato", kind: NAME_KINDS.title, cid: work },
      { key: "plato smith", name: "Plato Smith", kind: NAME_KINDS.person, cid: person },
    ]),
  ),
].map(({ first, bytes }, i) => {
  const path = nameFilePath(generation, "names", 0, i);
  files.set(path, bytes);
  return { path, first, size: bytes.length };
});
const manifest: Manifest = {
  generation,
  indexSizes: Array.from({ length: INDEX_SHARDS }, (_, i) => (i === shard ? index.length : 0)),
  names: { names: nameList, sounds: [] },
  records: recordFiles,
};
const ctx: McpContext = {
  manifest,
  readBlock: async (path, i, _size, count) =>
    (files.get(path) ?? new Uint8Array()).subarray(i * BLOCK, (i + count) * BLOCK),
  footers: new FooterCache(),
};

/**
 * A tools/call's structured answer.
 *
 * @param tool - The tool.
 * @param args - Its arguments.
 * @param context - Files and caches.
 * @returns The result object.
 */
async function call(
  tool: string,
  args: Record<string, unknown>,
  context: McpContext = ctx,
): Promise<{
  isError: boolean;
  structuredContent?: Record<string, unknown>;
  content: { text: string }[];
}> {
  const reply = await answerMcp(1, "tools/call", tool, args, context);
  assert.ok("result" in reply);
  return reply.result as never;
}

describe("MCP answers", () => {
  it("describes the server and lists every tool with an object schema", async () => {
    const discover = await answerMcp("a", "server/discover", undefined, undefined, ctx);
    assert.ok("result" in discover);
    const result = discover.result as Record<string, unknown>;
    assert.equal(result["resultType"], "complete");
    assert.deepEqual(result["supportedVersions"], [MCP_VERSION]);
    assert.deepEqual(result["_meta"], { [META_SERVER]: SERVER_INFO });
    const list = await answerMcp(2, "tools/list", undefined, undefined, ctx);
    assert.ok("result" in list);
    const tools = (list.result as { tools: typeof TOOLS }).tools;
    assert.deepEqual(
      tools.map((t) => t.name),
      ["lookup_identifier", "search_names", "search_books", "get_records", "identify_audio"],
    );
    for (const t of tools) assert.equal(t.inputSchema["type"], "object");
  });

  it("looks up an identifier's editions and their records", async () => {
    const got = await call("lookup_identifier", { scheme: "isbn", value: "0306406152" });
    assert.equal(got.isError, false);
    assert.deepEqual(got.structuredContent?.["records"], [
      {
        id: formatId({ kind: "edition", bytes: edition }),
        type: "edition",
        data: { title: "Plato" },
      },
    ]);
    assert.deepEqual(JSON.parse(got.content[0]?.text ?? ""), got.structuredContent);
    const none = await call("lookup_identifier", { scheme: "isbn", value: "9781861972712" });
    assert.deepEqual(none.structuredContent?.["records"], []);
  });

  it("finds the work of an identifier that numbers works", async () => {
    const got = await call("lookup_identifier", thing);
    assert.deepEqual(got.structuredContent?.["records"], [
      {
        id: formatId({ kind: "work", bytes: work }),
        type: "work",
        data: { title: "Plato" },
        editions: [formatId({ kind: "edition", bytes: edition })],
      },
    ]);
  });

  it("finds a LibriVox recording by its number, in LibriVox's own files", async () => {
    const recording = (await librivoxEditionId("47")).bytes;
    const [file] = nameFiles(
      buildNameRun([
        {
          key: recordKey(recording),
          name: '{"title":"Plato"}',
          kind: RECORD_KINDS.librivoxEdition,
          cid: recording,
        },
      ]),
      1000,
      undefined,
      RECORD_LAYOUT,
    );
    assert.ok(file !== undefined);
    const path = "librivox/g/0.parquet";
    files.set(path, file.bytes);
    const context: McpContext = {
      ...ctx,
      layers: [[{ path, first: file.first, size: file.bytes.length }]],
    };
    const found = async (args: Record<string, unknown>, from = context): Promise<string[]> => {
      const got = await call("lookup_identifier", { scheme: "librivox", ...args }, from);
      const records = (got.structuredContent?.["records"] ?? []) as { id: string }[];
      return records.map((r) => r.id);
    };
    assert.deepEqual(await found({ value: "47" }), [
      formatId({ kind: "edition", bytes: recording }),
    ]);
    assert.deepEqual(await found({ value: "48" }), []);
    assert.deepEqual(await found({ value: "47", level: "work" }), []);
    // Without LibriVox's files there is no such record.
    assert.deepEqual(await found({ value: "47" }, ctx), []);
  });

  it("searches names and reads records by id", async () => {
    const names = await call("search_names", { text: "Pla" });
    assert.deepEqual(names.structuredContent?.["names"], [
      { name: "Plato", kind: "title", id: formatId({ kind: "work", bytes: work }) },
      { name: "Plato Smith", kind: "person", id: formatId({ kind: "person", bytes: person }) },
    ]);
    const records = await call("get_records", {
      ids: [formatId({ kind: "work", bytes: work }), formatId({ kind: "person", bytes: person })],
    });
    assert.deepEqual(records.structuredContent?.["records"], [
      {
        id: formatId({ kind: "work", bytes: work }),
        type: "work",
        data: { title: "Plato" },
        editions: [formatId({ kind: "edition", bytes: edition })],
      },
      { id: formatId({ kind: "person", bytes: person }), type: "person", data: { name: "A" } },
    ]);
  });

  it("reports bad arguments as tool errors and unknown tools as protocol errors", async () => {
    for (const [tool, args] of [
      ["lookup_identifier", { scheme: "isbn", value: "123" }],
      ["lookup_identifier", { scheme: "DOI", value: "x" }],
      ["lookup_identifier", { scheme: "isbn", value: 7 }],
      ["lookup_identifier", { scheme: "isbn", value: "0306406152", x: 1 }],
      ["search_names", { text: "a", kind: "place" }],
      ["search_names", { text: "a", other: 1 }],
      ["get_records", { ids: [] }],
      ["get_records", { ids: ["nope"] }],
      ["get_records", { ids: ["x"], more: 1 }],
      ["get_records", { ids: [{ toString: null }] }],
    ] as const) {
      const got = await call(tool, args);
      assert.equal(got.isError, true, `${tool} ${JSON.stringify(args)}`);
      assert.equal(got.structuredContent, undefined);
    }
    const unknown = await answerMcp(3, "tools/call", "drop_tables", {}, ctx);
    assert.ok("error" in unknown);
    assert.equal(unknown.error.code, MCP_ERRORS.invalidParams);
    const unloaded = await call(
      "get_records",
      { ids: [formatId({ kind: "work", bytes: work })] },
      { ...ctx, manifest: undefined },
    );
    assert.equal(unloaded.isError, true);
  });

  it("lists ids whose prefix the read budget cut short as incomplete", async () => {
    // 600 people under one 20-bit prefix: more than two row groups.
    const people = Array.from({ length: 600 }, (_, i) =>
      Uint8Array.of(0xaa, 0xbb, 0xc0, i >> 8, i & 0xff, ...new Array<number>(11).fill(4)),
    );
    const dense = new Map<string, Uint8Array>();
    const list = [
      ...nameFiles(
        buildNameRun(
          people.map((cid) => ({
            key: recordKey(cid),
            name: '{"name":"P"}',
            kind: RECORD_KINDS.person,
            cid,
          })),
        ),
        100_000,
        undefined,
        RECORD_LAYOUT,
      ),
    ].map(({ first, bytes }, i) => {
      const path = nameFilePath(generation, "records", 0, i);
      dense.set(path, bytes);
      return { path, first, size: bytes.length };
    });
    const denseCtx: McpContext = {
      manifest: { ...manifest, records: list },
      readBlock: async (path, i, _size, count) =>
        (dense.get(path) ?? new Uint8Array()).subarray(i * BLOCK, (i + count) * BLOCK),
      footers: new FooterCache(),
    };
    const first = formatId({ kind: "person", bytes: people[0] ?? new Uint8Array() });
    const last = formatId({ kind: "person", bytes: people[599] ?? new Uint8Array() });
    const got = await call("get_records", { ids: [first, last] }, denseCtx);
    assert.equal(got.isError, false);
    const records = got.structuredContent?.["records"] as { id: string }[];
    assert.deepEqual(
      records.map((r) => r.id),
      [first],
    );
    assert.deepEqual(got.structuredContent?.["incomplete"], [first, last]);
    const whole = await call("get_records", { ids: [formatId({ kind: "person", bytes: person })] });
    assert.deepEqual(whole.structuredContent?.["incomplete"], []);
  });
});
