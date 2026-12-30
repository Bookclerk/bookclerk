// The Wikidata pack against a catalog: read from a folder and read file by
// file over HTTP, as the import job reads it, and what the job's steps hand
// each script. Runs in Node, since the scripts do.

import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { Readable } from "node:stream";
import { promisify } from "node:util";
import { gzipSync } from "node:zlib";
import { afterAll, beforeAll, describe, it } from "vitest";

import { CATALOG_ORIGIN, serveCatalogFile } from "./catalog-outbound.ts";
import { INDEX_SHARDS, indexKey, indexShard, rowCode, type Identifier } from "./identifiers.ts";
import { formatId, openLibraryEditionId, openLibraryWorkId } from "./ids.ts";
import { writeNameFile } from "./name-files.ts";
import type { NameEntry } from "./name-runs.ts";
import { writeIndexFile } from "./parquet-index.ts";
import { RECORD_KINDS, recordKey } from "./records.ts";
import {
  folderSource,
  liveSource,
  type CatalogSet,
  type CatalogSource,
} from "./scripts/catalog-source.ts";
import { idsByIdentifier } from "./scripts/pack-support.ts";
import { fetchEntities, keepEntities } from "./scripts/kept-entities.ts";
import { linesOf } from "./scripts/lines.ts";
import { librivoxSteps } from "./scripts/librivox-steps.ts";
import { wikidataSteps } from "./scripts/wikidata-steps.ts";
import { indexPath, MANIFEST_KEY } from "./storage.ts";
import type { WikidataEntity } from "./wikidata-dump.ts";
import { FACTS_MANIFEST_KEY, parseFactManifest } from "./wikidata-facts.ts";

/** Runs a program to its end. */
const exec = promisify(execFile);

/** The test catalog's generation. */
const GENERATION = "ol-2026-12-31";

/** The translated edition's ISBN: the only thing Wikidata's item shares with the catalog. */
const ISBN: Identifier = { scheme: "isbn", value: "9782070612758" };

/** One page of LibriVox's feed, with one book. */
const PAGE = readFileSync(join(import.meta.dirname, "corpus/librivox_page/chapters.json"));

let folder = "";
let server: Server;
let origin = "";
/** Requests still to be refused, to see them asked again. */
let refusals = 0;

/**
 * An entity with nothing but what a test gives it.
 *
 * @param fields - Its fields.
 * @returns The entity.
 */
function entity(fields: Partial<WikidataEntity> & { qid: string }): WikidataEntity {
  return {
    instanceOf: [],
    identifiers: [],
    authors: [],
    series: [],
    genres: [],
    awards: [],
    viaf: [],
    isni: [],
    pseudonyms: [],
    ...fields,
  };
}

/**
 * Writes a file under the test's folder.
 *
 * @param path - Its path there.
 * @param bytes - Its content.
 */
function write(path: string, bytes: string | ArrayBuffer): void {
  const target = join(folder, path);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, typeof bytes === "string" ? bytes : new Uint8Array(bytes));
}

/**
 * Packs the test's entities.
 *
 * @param out - Output folder, under the test's.
 * @param catalog - The catalog arguments and the bios.
 * @returns What the script printed.
 */
async function pack(out: string, ...catalog: string[]): Promise<string> {
  const { stdout } = await exec(process.execPath, [
    join(import.meta.dirname, "scripts/pack-wikidata.ts"),
    join(folder, "books.jsonl"),
    join(folder, "linked.jsonl"),
    join(folder, out),
    "wd-1",
    "",
    ...catalog,
  ]);
  return stdout;
}

/**
 * Every file of a folder.
 *
 * @param at - The folder, under the test's.
 * @returns Each file's bytes as hex, by path.
 */
function filesOf(at: string): Record<string, string> {
  const root = join(folder, at);
  const names = readdirSync(root, { recursive: true, encoding: "utf8" }).sort();
  return Object.fromEntries(
    names
      .filter((name) => /\.(?:parquet|json)$/.test(name))
      .map((name) => [name, readFileSync(join(root, name)).toString("hex")]),
  );
}

beforeAll(async () => {
  folder = mkdtempSync(join(tmpdir(), "wikidata-pack-"));
  const edition = await openLibraryEditionId("OL1M");
  const translated = await openLibraryWorkId("OL1W");
  const original = await openLibraryWorkId("OL2W");
  const key = await indexKey(ISBN);
  const shard = indexShard(key);
  const index = writeIndexFile([{ key, scheme: rowCode(ISBN), cid: edition.bytes }]);
  write(`catalog/${indexPath(GENERATION, shard)}`, index);
  const record = (
    kind: NameEntry["kind"],
    id: { readonly bytes: Uint8Array },
    data: unknown,
  ): NameEntry => ({ key: recordKey(id.bytes), kind, name: JSON.stringify(data), cid: id.bytes });
  const entries = [
    record(RECORD_KINDS.edition, edition, {
      title: "Le Hobbit",
      work: formatId(translated),
      languages: ["fre"],
      identifiers: [["isbn", ISBN.value]],
    }),
    record(RECORD_KINDS.work, translated, { title: "Le Hobbit", authors: [] }),
    record(RECORD_KINDS.work, original, { title: "The Hobbit", authors: [] }),
  ].sort((a, b) => (a.key < b.key ? -1 : 1));
  const records = writeNameFile(entries);
  const path = `records/${GENERATION}/000-000.parquet`;
  write(`catalog/${path}`, records);
  const indexSizes = Array.from({ length: INDEX_SHARDS }, (_, i) =>
    i === shard ? index.byteLength : 0,
  );
  write(
    `catalog/${MANIFEST_KEY}`,
    JSON.stringify({
      version: 1,
      generation: GENERATION,
      indexSizes,
      records: [{ path, first: entries[0]?.key, size: records.byteLength }],
    }),
  );

  const lines = (list: WikidataEntity[]): string => list.map((e) => JSON.stringify(e)).join("\n");
  write(
    "books.jsonl",
    lines([
      entity({
        qid: "Q10",
        label: "Le Hobbit",
        instanceOf: ["Q3331189"],
        identifiers: [ISBN],
        genres: ["Q12"],
        languages: ["Q150"],
        editionOf: "Q11",
      }),
    ]),
  );
  write(
    "linked.jsonl",
    lines([
      entity({
        qid: "Q11",
        label: "The Hobbit",
        identifiers: [{ scheme: "olid", value: "OL2W" }],
        languages: ["Q1860"],
      }),
      entity({ qid: "Q12", label: "fantasy" }),
      entity({ qid: "Q150", label: "French" }),
      entity({ qid: "Q1860", label: "English" }),
    ]),
  );

  // Serves the folder the way the Worker serves the bucket to the job.
  const bucket = {
    get: async (name: string) => {
      try {
        return new Uint8Array(readFileSync(join(folder, "catalog", name)));
      } catch {
        return undefined;
      }
    },
  };
  server = createServer((request, response) => {
    void (async () => {
      if (refusals > 0) {
        refusals--;
        response.writeHead(500).end();
        return;
      }
      const url = `${CATALOG_ORIGIN}${request.url ?? "/"}`;
      const answer = await serveCatalogFile(new Request(url), bucket);
      response.writeHead(answer.status);
      response.end(new Uint8Array(await answer.arrayBuffer()));
    })();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});

afterAll(() => {
  server.close();
  rmSync(folder, { recursive: true });
});

describe("Wikidata pack", () => {
  it("joins the live catalog as it joins a folder", async () => {
    const local = await pack("local", join(folder, "catalog"), GENERATION);
    const live = await pack("live", origin, "");
    assert.equal(live, local);
    assert.match(live, /1 ISBNs, 1 in the catalog, 1 editions, 1 read/);
    assert.match(live, /1 works claimed as translations, 1 linked to 1 originals/);
    assert.deepEqual(filesOf("live"), filesOf("local"));
    const manifest = readFileSync(join(folder, "live", FACTS_MANIFEST_KEY), "utf8");
    assert.equal(parseFactManifest(JSON.parse(manifest))?.joined, GENERATION);
    // Without a catalog the item, known only by ISBN, reaches no record.
    await pack("alone");
    assert.notDeepEqual(filesOf("alone"), filesOf("local"));
  });

  it("fails rather than pack facts that joined nothing", async () => {
    await assert.rejects(pack("missing", `${origin}/nowhere`, ""), /does not exist/);
    const empty = join(folder, "empty");
    for (const set of ["index", "records"])
      mkdirSync(join(empty, set, "ol-0"), { recursive: true });
    await assert.rejects(pack("none", empty, "ol-0"), /holds none of the 1 ISBNs/);
    await assert.rejects(pack("unnamed", empty), /needs its generation/);
  });
});

/**
 * Every row of a source's set.
 *
 * @param source - The source.
 * @param set - The set.
 * @returns The rows.
 */
async function allRows(source: CatalogSource, set: CatalogSet): Promise<Record<string, unknown>[]> {
  const rows: Record<string, unknown>[] = [];
  for await (const row of source.rows(set)) rows.push(row);
  return rows;
}

describe("live catalog source", () => {
  it("asks again after a failure, and gives up in the end", async () => {
    refusals = 3;
    const source = await liveSource(origin, 1);
    assert.equal(source.generation, GENERATION);
    const local = folderSource(join(folder, "catalog"), GENERATION);
    for (const set of ["index", "records"] as const) {
      refusals = 2;
      assert.deepEqual(await allRows(source, set), await allRows(local, set));
    }
    refusals = 6;
    await assert.rejects(liveSource(origin, 1), /failed 6 times, last with HTTP 500/);
  });

  it("refuses a malformed manifest", async () => {
    const bad = createServer((_request, response) => response.end("{"));
    await new Promise<void>((resolve) => bad.listen(0, "127.0.0.1", resolve));
    const at = `http://127.0.0.1:${(bad.address() as AddressInfo).port}`;
    await assert.rejects(liveSource(at, 1), /manifest is malformed/);
    bad.close();
  });
});

describe("lines of a file", () => {
  it("end at a line feed only", async () => {
    const lines = ['{"a":"one\u2028two\u2029three\u0085é"}', '{"b":2}\r', "last"];
    const bytes = Buffer.from(`${lines[0]}\n\n${lines[1]}\n${lines[2]}`);
    // One byte at a time, so characters and lines come in pieces.
    for (const size of [1, bytes.length]) {
      const chunks: Buffer[] = [];
      for (let at = 0; at < bytes.length; at += size) chunks.push(bytes.subarray(at, at + size));
      const found: string[] = [];
      for await (const line of linesOf(Readable.from(chunks, { objectMode: false })))
        found.push(line);
      assert.deepEqual(found, lines);
    }
  });
});

describe("kept entities", () => {
  it("come back byte for byte, in whatever pieces", async () => {
    const from = join(folder, "filtered");
    // Cut in the middle of a line and of a character; one without articles.
    const books = `${JSON.stringify({ label: "Amélie — ".repeat(40) })}\n`.repeat(5);
    write("filtered/books.jsonl", books);
    write("filtered/linked.jsonl", "");
    write("filtered/bios.jsonl", "x".repeat(200));
    keepEntities(from, join(folder, "catalog"), "wd-1", 100);
    await fetchEntities(origin, join(folder, "back"), 1);
    const back = (name: string): string => readFileSync(join(folder, "back", name), "utf8");
    assert.equal(back("books.jsonl"), books);
    assert.equal(back("linked.jsonl"), "");
    assert.equal(back("plots.jsonl"), "");
    assert.equal(back("bios.jsonl"), "x".repeat(200));
    write("catalog/entities/wd-1/bios-001.jsonl.gz", "other");
    await assert.rejects(fetchEntities(origin, join(folder, "back"), 1), /not its listed size/);
    write("catalog/entities/manifest.json", "{}");
    await assert.rejects(fetchEntities(origin, join(folder, "back"), 1), /malformed/);
    assert.throws(() => {
      keepEntities(folder, join(folder, "none"), "NO");
    }, /would not be read back|missing/);
    assert.throws(() => {
      keepEntities(join(folder, "nowhere"), join(folder, "none"), "wd-1");
    }, /books.jsonl is missing/);
  });
});

describe("LibriVox job steps", () => {
  it("reads the feed, brings the entities and packs with the live catalog", async () => {
    const run = async (failing?: string): Promise<{ failed: unknown; calls: string[][] }> => {
      const calls: string[][] = [];
      const step = async (name: string, ...args: string[]): Promise<void> => {
        calls.push([name, ...args]);
        if (name === failing) throw new Error(name);
      };
      const failed = await librivoxSteps(
        (script, args) => step(script, ...args),
        (to) => step("load", to),
        "/work",
        "lv-1",
      );
      return { failed, calls };
    };
    const all = [
      ["fetch-librivox.ts", "/work/pages"],
      ["load", "/work/filtered"],
      [
        "pack-librivox.ts",
        "/work/pages",
        "/work/out",
        "lv-1",
        CATALOG_ORIGIN,
        "",
        "/work/filtered",
      ],
    ];
    assert.deepEqual(await run(), { failed: undefined, calls: all });
    assert.deepEqual(await run("fetch-librivox.ts"), { failed: "feed", calls: all.slice(0, 1) });
    assert.equal((await run("load")).failed, "entities");
    assert.equal((await run("pack-librivox.ts")).failed, "pack");
  });

  it("packs from the live catalog what it packs from a folder", async () => {
    write("pages/page-000000.json.gz", new Uint8Array(gzipSync(PAGE)).buffer);
    write("pages/complete.json", "{}");
    const packed = async (out: string, ...catalog: string[]): Promise<string> => {
      const script = join(import.meta.dirname, "scripts/pack-librivox.ts");
      const { stdout } = await exec(process.execPath, [
        script,
        join(folder, "pages"),
        join(folder, out),
        "lv-1",
        ...catalog,
        folder,
      ]);
      return stdout;
    };
    const local = await packed("lv-local", join(folder, "catalog"), GENERATION);
    assert.match(local, /"books":1/);
    assert.equal(await packed("lv-live", origin, ""), local);
    assert.deepEqual(filesOf("lv-live"), filesOf("lv-local"));
  });
});

describe("identifier lookups of a pack", () => {
  it("counts an edition once that the changes hold again", async () => {
    const key = await indexKey(ISBN);
    const ids = await Promise.all(
      [1, 2, 3, 4, 5].map(async (n) => (await openLibraryEditionId(`OL${n}M`)).bytes),
    );
    const row = (cid: Uint8Array): Record<string, unknown> => ({
      key,
      scheme: rowCode(ISBN),
      cid,
    });
    // The base's index with four editions, then the changes' with all five.
    const source: CatalogSource = {
      generation: GENERATION,
      version: GENERATION,
      async *rows() {
        yield* [...ids.slice(0, 4), ...ids].map(row);
      },
    };
    for (const max of [5, Infinity]) {
      const found = await idsByIdentifier(source, [ISBN], max);
      assert.deepEqual([...found.values()], [ids]);
    }
    const capped = await idsByIdentifier(source, [ISBN], 2);
    assert.deepEqual([...capped.values()], [ids.slice(0, 2)]);
  });
});

describe("Wikidata job steps", () => {
  /**
   * Runs the steps with a script runner that records its calls.
   *
   * @param failing - Scripts that fail.
   * @returns The outcome and the calls.
   */
  function steps(...failing: string[]): Promise<{ failed: unknown; calls: string[][] }> {
    return stepsOver("https://dumps.wikimedia.org/x.gz", ...failing);
  }

  /**
   * Likewise, for a given dump or none.
   *
   * @param url - The dump.
   * @param failing - Scripts, `keep` or `load`, that fail.
   * @returns The outcome and the calls.
   */
  async function stepsOver(
    url: string | undefined,
    ...failing: string[]
  ): Promise<{ failed: unknown; calls: string[][] }> {
    const calls: string[][] = [];
    const failed = await wikidataSteps(
      async (script, args) => {
        calls.push([script, ...args]);
        if (failing.includes(script)) throw new Error(script);
      },
      {
        keep: (...args) => {
          calls.push(["keep", ...args]);
          if (failing.includes("keep")) throw new Error("keep");
        },
        load: async (to) => {
          calls.push(["load", to]);
          if (failing.includes("load")) throw new Error("load");
        },
      },
      "/work",
      url,
      "wd-1",
    );
    return { failed, calls };
  }

  it("packs the plots, the bios and the live catalog", async () => {
    const books = "/work/filtered/books.jsonl";
    const linked = "/work/filtered/linked.jsonl";
    const plots = "/work/filtered/plots.jsonl";
    const bios = "/work/filtered/bios.jsonl";
    const all = [
      ["filter-wikidata.ts", "https://dumps.wikimedia.org/x.gz", "/work/filtered"],
      ["fetch-plots.ts", books, plots],
      ["fetch-plots.ts", linked, bios, "bios"],
      ["keep", "/work/filtered", "/work/out", "wd-1"],
      ["pack-wikidata.ts", books, linked, "/work/out", "wd-1", plots, CATALOG_ORIGIN, "", bios],
    ];
    assert.deepEqual(await steps(), { failed: undefined, calls: all });
    // Articles are extra; the facts are packed without them.
    assert.deepEqual(await steps("fetch-plots.ts"), { failed: undefined, calls: all });
    // Without a dump, only what was kept is packed again.
    assert.deepEqual(await stepsOver(undefined), {
      failed: undefined,
      calls: [["load", "/work/filtered"], all.at(-1)],
    });
  });

  it("names the step that failed", async () => {
    const filter = await steps("filter-wikidata.ts");
    assert.equal(filter.failed, "filter");
    assert.equal(filter.calls.length, 1);
    assert.equal((await steps("pack-wikidata.ts")).failed, "pack");
    assert.equal((await steps("keep")).failed, "entities");
    assert.equal((await stepsOver(undefined, "load")).failed, "entities");
  });
});
