// Catalog file requests from a Container's job: seed corpus replay and
// seeded mutation fuzzing.
//
// The job runs over untrusted dump bytes, so what it asks of the Worker is
// untrusted (fuzzing ADR decision 6). catalogFileKey must give a key
// exactly for the URLs an independent reading accepts, and the key must
// always lie in one of the places a job may read.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { CATALOG_ORIGIN, catalogFileKey, serveCatalogFile } from "./catalog-outbound.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "/",
  "..",
  "../",
  "%2e%2e",
  "?x=1",
  "#x",
  "index/",
  "records/",
  "names/",
  "entities/",
  "bios-",
  ".jsonl.gz",
  "claims/",
  "manifest.json",
  ".parquet",
  "000-000",
  "fff",
  "@",
  ":80",
  "\n",
  "a".repeat(41),
];

/**
 * Whether a text is made only of some characters.
 *
 * @param text - The text.
 * @param allowed - The characters.
 * @param min - Fewest characters.
 * @param max - Most characters.
 * @returns True when it is.
 */
function madeOf(text: string | undefined, allowed: string, min: number, max: number): boolean {
  if (text === undefined || text.length < min || text.length > max) return false;
  return text.split("").every((c) => allowed.includes(c));
}

const DIGITS = "0123456789";
const GENERATION = `abcdefghijklmnopqrstuvwxyz${DIGITS}-`;

/**
 * The independent reading.
 *
 * @param url - The URL.
 * @returns The key the parser must give, or undefined.
 */
function oracle(url: string): string | undefined {
  const parts = url.split("/");
  if (parts.slice(0, 3).join("/") !== "http://catalog.internal") return undefined;
  const [folder, generation, file, ...more] = parts.slice(3);
  const key = parts.slice(3).join("/");
  if (key === "manifest.json" || key === "entities/manifest.json") return key;
  if (more.length > 0 || !madeOf(generation, GENERATION, 1, 40) || file === undefined)
    return undefined;
  if (folder === "entities") {
    const [set, rest, ...others] = file.split("-");
    const [part, ...ending] = (rest ?? "").split(".");
    const known = ["books", "linked", "plots", "bios"].includes(set ?? "");
    const good = known && others.length === 0 && ending.join(".") === "jsonl.gz";
    return good && madeOf(part, DIGITS, 3, 3) ? key : undefined;
  }
  if (!file.endsWith(".parquet")) return undefined;
  const name = file.slice(0, -".parquet".length);
  if (folder === "index") return madeOf(name, `${DIGITS}abcdef`, 3, 3) ? key : undefined;
  if (folder !== "records") return undefined;
  const numbers = name.split("-");
  return numbers.length === 2 && numbers.every((n) => madeOf(n, DIGITS, 3, 3)) ? key : undefined;
}

describe("catalogFileKey fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, url] of seeds("catalog_file")) {
      assert.equal(catalogFileKey("GET", url), url.slice(CATALOG_ORIGIN.length + 1), name);
      assert.equal(catalogFileKey("GET", url), oracle(url), name);
      for (const method of ["HEAD", "POST", "PUT", "DELETE", "get"])
        assert.equal(catalogFileKey(method, url), undefined, `${method} ${name}`);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("catalog_file");
    for (let s = 1; s <= 20_000; s++) {
      const rand = rng(s);
      const [name, url] = choose(rand, corpus);
      const mutated = mutate(rand, url, FRAGMENTS);
      assert.equal(catalogFileKey("GET", mutated), oracle(mutated), `${name} seed ${s}`);
    }
  });
});

describe("serveCatalogFile", () => {
  it("serves whole files and nothing else", async () => {
    const asked: string[] = [];
    const bucket = {
      get: async (key: string) => {
        asked.push(key);
        return key === "manifest.json" ? new TextEncoder().encode("{}") : undefined;
      },
    };
    const found = await serveCatalogFile(new Request(`${CATALOG_ORIGIN}/manifest.json`), bucket);
    assert.equal(found.status, 200);
    assert.equal(found.headers.get("content-length"), "2");
    assert.equal(await found.text(), "{}");
    const missing = `${CATALOG_ORIGIN}/index/ol-1/000.parquet`;
    assert.equal((await serveCatalogFile(new Request(missing), bucket)).status, 404);
    assert.deepEqual(asked, ["manifest.json", "index/ol-1/000.parquet"]);
    for (const refused of [
      "vectors/manifest.json",
      "claims/ol-1.json",
      "names/ol-1/names/000-000.parquet",
    ])
      assert.equal(
        (await serveCatalogFile(new Request(`${CATALOG_ORIGIN}/${refused}`), bucket)).status,
        404,
      );
    assert.equal(asked.length, 2, "a refused request never reaches the bucket");
  });
});
