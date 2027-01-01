/**
 * Fuzzing for the catalog's answers, as the fuzzing ADR asks of boundaries
 * outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6).
 *
 * Each seed under `fuzz/` is replayed, then seeded mutations of the seeds
 * (edits to the parsed JSON tree and to its text) are checked against an
 * independent oracle: what the raw answer says, looked up field by field,
 * and what the plugin contract allows a record, a passage and a biography
 * to hold. `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure
 * prints the seed, iteration and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import { editions, person, passages, recordOf } from "../src/books.ts";
import { CatalogClient } from "../src/client.ts";
import { IntakeFailure, parseClaimAnswers, parseOfferAnswers } from "../src/intake.ts";
import {
  ProviderFailure,
  parseRecords,
  parseRows,
  parseSession,
  parseTitleRecords,
  parseSearch,
  type CatalogRecord,
} from "../src/protocol.ts";

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated inputs checked per corpus. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);

/** Values spliced into trees. */
const ODD: readonly unknown[] = [
  null,
  -1,
  0,
  1.5,
  1e300,
  "",
  "   ",
  "en",
  "\u0000\u0007",
  "\uD800",
  "x".repeat(40_000),
  "0".repeat(32),
  [],
  {},
  [["isbn", "9780593135204"]],
  { value: "x", source: "wikidata" },
  { text: "t", article: "a\nb", revision: "1", licence: "CC-BY-SA-4.0" },
  true,
];

/** Keys spliced into objects. */
const KEYS = ["__proto__", "resolved", "plot", "bio", "data", "76456", "value", "rows"];

/**
 * Every seed of one corpus directory, as JSON text.
 *
 * @param dir - Directory under `fuzz/`.
 * @returns File name and text of each, sorted by name.
 */
function seedsOf(dir: string): [string, string][] {
  const url = new URL(`../fuzz/${dir}/`, import.meta.url);
  return readdirSync(url)
    .sort()
    .map((name) => [name, readFileSync(new URL(name, url), "utf8")]);
}

/**
 * Small deterministic PRNG (mulberry32).
 *
 * @param seed - Starting state.
 * @returns A function returning floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * One item of a list.
 *
 * @param rand - PRNG.
 * @param items - Non-empty list.
 * @returns The item.
 */
function pick<T>(rand: () => number, items: readonly T[]): T {
  return items[Math.floor(rand() * items.length)] as T;
}

/**
 * Applies one random edit to a JSON tree.
 *
 * @param value - The tree, changed in place where it is a container.
 * @param rand - PRNG.
 * @returns The edited tree.
 */
function mutateTree(value: unknown, rand: () => number): unknown {
  if (rand() < 0.08 || value === null || typeof value !== "object")
    return structuredClone(pick(rand, ODD));
  if (Array.isArray(value)) {
    if (value.length === 0 || rand() < 0.2) value.push(structuredClone(pick(rand, ODD)));
    else {
      const at = Math.floor(rand() * value.length);
      if (rand() < 0.2) value.splice(at, 1);
      else value[at] = mutateTree(value[at], rand);
    }
    return value;
  }
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length === 0 || rand() < 0.1) {
    const odd = structuredClone(pick(rand, ODD));
    // Defined, not assigned, so `__proto__` becomes a plain key as in JSON.
    Object.defineProperty(record, pick(rand, KEYS), {
      value: odd,
      enumerable: true,
      configurable: true,
      writable: true,
    });
    return record;
  }
  const key = pick(rand, keys);
  if (rand() < 0.15) delete record[key];
  else record[key] = mutateTree(record[key], rand);
  return record;
}

/**
 * One mutated input: tree edits, or a text edit that may not parse.
 *
 * @param seed - The seed's JSON text.
 * @param rand - PRNG.
 * @returns The input, or `undefined` when the edited text is not JSON.
 */
function mutate(seed: string, rand: () => number): unknown {
  if (rand() < 0.3) {
    const at = Math.floor(rand() * seed.length);
    const text =
      seed.slice(0, at) +
      pick(rand, ["", '"', "0", "-", "f", "Z", "\\ud800", "null"]) +
      seed.slice(at + Math.floor(rand() * 4));
    try {
      return JSON.parse(text) as unknown;
    } catch {
      return undefined;
    }
  }
  let tree = JSON.parse(seed) as unknown;
  for (let k = 1 + Math.floor(rand() * 3); k > 0; k--) tree = mutateTree(tree, rand);
  return tree;
}

/**
 * Runs a check over the seeds and their mutations.
 *
 * @param dir - Corpus directory.
 * @param check - Checks one input; it may throw a `ProviderFailure` or an `IntakeFailure`.
 * @returns How many inputs were not refused.
 */
async function drive(
  dir: string,
  check: (input: unknown) => void | Promise<void>,
): Promise<number> {
  const seeds = seedsOf(dir);
  let accepted = 0;
  const run = async (input: unknown, label: string): Promise<void> => {
    try {
      await check(structuredClone(input));
      accepted++;
    } catch (err) {
      if (err instanceof ProviderFailure && err.code === "unavailable") return;
      if (err instanceof IntakeFailure && err.reason === "rejected") return;
      console.error(`${label}: ${JSON.stringify(input)?.slice(0, 4000)}`);
      throw err;
    }
  };
  for (const [name, text] of seeds) await run(JSON.parse(text), `${dir}/${name}`);
  for (let i = 0; i < ITERATIONS; i++) {
    const rand = prng(SEED + i);
    const [name, text] = pick(rand, seeds);
    const input = mutate(text, rand);
    if (input !== undefined) await run(input, `${dir}/${name} seed ${SEED} iteration ${i}`);
  }
  return accepted;
}

/**
 * Checks a text the host stores.
 *
 * @param value - The text.
 * @param maxBytes - Most UTF-8 bytes.
 * @param what - Name for failure messages.
 */
function checkText(value: string, maxBytes: number, what: string): void {
  assert.notEqual(value.trim(), "", `${what} is blank`);
  assert.ok(Buffer.byteLength(value) <= maxBytes, `${what} is too long`);
  assert.equal(Buffer.from(value).toString(), value, `${what} has a lone surrogate`);
  for (const c of value) {
    const code = c.codePointAt(0) ?? 0;
    const control = code < 32 || (code >= 127 && code < 160);
    assert.ok(!control || "\t\n\r".includes(c), `${what} has a control character`);
  }
}

/**
 * Every string anywhere in a JSON tree, cleaned the way a reader would to
 * compare them: white space and control characters dropped.
 *
 * @param value - The tree.
 * @param out - Receives the strings.
 * @returns The strings, joined.
 */
function allText(value: unknown, out: string[] = []): string[] {
  if (typeof value === "string") out.push(squash(value));
  else if (typeof value === "object" && value !== null)
    for (const v of Object.values(value)) allText(v, out);
  return out;
}

/**
 * A text without white space, control characters and surrogate damage.
 *
 * @param text - The text.
 * @returns What is left of it.
 */
function squash(text: string): string {
  return [...Buffer.from(text).toString()]
    .filter((c) => c > " " && !(c >= "\u007f" && c <= "\u00a0") && c.trim() !== "")
    .join("");
}

/**
 * The raw entries of a records answer, by id.
 *
 * @param input - The answer.
 * @returns Entries that are objects with a string id.
 */
function rawEntries(input: unknown): Map<string, Record<string, unknown>[]> {
  const out = new Map<string, Record<string, unknown>[]>();
  const records = (input as { records: Record<string, unknown> }).records;
  for (const list of Object.values(records))
    for (const entry of Array.isArray(list) ? (list as unknown[]) : []) {
      const id = (entry as { id?: unknown } | null)?.id;
      if (typeof id === "string")
        out.set(id, [...(out.get(id) ?? []), entry as Record<string, unknown>]);
    }
  return out;
}

/** What the seeds' prefixes are, so mutated answers are asked for the same. */
const PREFIXES: ReadonlySet<string> = new Set(
  seedsOf("records_answer").flatMap(([, text]) =>
    Object.keys((JSON.parse(text) as { records: object }).records),
  ),
);

/**
 * Checks one parsed record against the raw entries of its id.
 *
 * @param record - The parsed record.
 * @param raw - The raw entries.
 */
function checkRecord(record: CatalogRecord, raw: readonly Record<string, unknown>[]): void {
  assert.ok(raw.length > 0, "the record's id is in the answer");
  const types = { E: "edition", W: "work", P: "person" };
  assert.ok(raw.some((r) => r["type"] === types[record.letter]));
  const said = allText(raw);
  const texts = [
    record.name,
    record.subtitle,
    record.published,
    record.description,
    record.plot?.text,
    record.bio?.text,
    ...record.publishers,
    ...record.authorNames,
    ...record.narrators,
    ...record.genres,
    ...record.languages,
    ...record.otherNames,
    ...record.series.flatMap((s) => [s.name, s.place]),
  ];
  for (const text of texts) {
    if (text === undefined) continue;
    checkText(text, 32 * 1024, "text");
    assert.ok(
      said.some((s) => s.includes(squash(text).slice(0, 50))),
      "every text comes from the answer",
    );
  }
  for (const credit of [record.plot, record.bio]) {
    if (credit === undefined) continue;
    assert.match(credit.revision, /^[0-9]+$/);
    assert.ok(
      raw.some((r) =>
        [r["plot"], r["bio"]].some(
          (a) =>
            (a as { licence?: unknown } | null | undefined)?.licence === "CC-BY-SA-4.0" &&
            (a as { revision?: unknown }).revision === credit.revision,
        ),
      ),
      "a credited text carries its own licence and revision",
    );
  }
  for (const id of [...record.authors, ...(record.work === undefined ? [] : [record.work])])
    assert.match(id, /^[WP][0-7][0-9A-HJKMNP-TV-Z]{25}$/);
  const resolved = raw.map((r) => r["resolved"] as Record<string, { value?: unknown }> | undefined);
  const { minutes, abridged } = record;
  if (minutes !== undefined) {
    assert.ok(Number.isInteger(minutes) && minutes >= 1 && minutes <= 100_000);
    assert.ok(
      resolved.some((r) => Math.abs(Number(r?.["seconds"]?.value) - 60 * minutes) <= 30),
      "a length is the answer's, in minutes",
    );
  }
  if (abridged !== undefined) assert.ok(resolved.some((r) => r?.["abridged"]?.value === abridged));
  if (record.original !== undefined) {
    assert.match(record.original, /^W[0-7][0-9A-HJKMNP-TV-Z]{25}$/);
    assert.notEqual(record.original, record.id);
    assert.ok(
      raw.some((r) => (r["translationOf"] as { id?: unknown } | null)?.id === record.original),
      "only the record's own link names an original",
    );
  }
}

test("sign-in answers give a header-safe token or nothing", async () => {
  const accepted = await drive("session_answer", (input) => {
    const { token, seconds } = parseSession(input);
    const raw = input as { token: unknown; expires_in: unknown };
    assert.equal(token, raw.token);
    assert.equal(seconds, raw.expires_in);
    new Headers({ authorization: `Bearer ${token}` });
    assert.ok(seconds >= 1 && seconds <= 86_400);
  });
  assert.ok(accepted > 0);
});

test("offer answers give one known word per offer, and never ask more than was said", async () => {
  const count = 5;
  const accepted = await drive("offer_answer", (input) => {
    const answers = parseOfferAnswers(input, count);
    const raw = (input as { answers: unknown[] }).answers;
    assert.ok(Array.isArray(raw) && raw.length === count);
    assert.equal(answers.length, count);
    for (const [i, answer] of answers.entries()) {
      const known = ["send", "counted", "full", "later"].includes(raw[i] as string);
      assert.equal(answer, known ? raw[i] : "refused");
    }
  });
  assert.ok(accepted > 0);
});

test("claim answers give one known word per claim", async () => {
  const count = 4;
  const accepted = await drive("claim_answer", (input) => {
    const answers = parseClaimAnswers(input, count);
    const raw = (input as { answers: unknown[] }).answers;
    assert.ok(Array.isArray(raw) && raw.length === count);
    assert.equal(answers.length, count);
    for (const [i, answer] of answers.entries()) {
      const known = ["accepted", "known", "later"].includes(raw[i] as string);
      assert.equal(answer, known ? raw[i] : "refused");
    }
  });
  assert.ok(accepted > 0);
});

test("lookup answers give exactly their well-formed rows", async () => {
  const prefix =
    Object.keys(
      (JSON.parse(seedsOf("lookup_answer")[0]?.[1] ?? "{}") as { rows: object }).rows,
    )[0] ?? "";
  const accepted = await drive("lookup_answer", (input) => {
    const rows = parseRows(input, prefix);
    const all = (input as { rows: Record<string, unknown> }).rows;
    const raw = Object.hasOwn(all, prefix) ? (all[prefix] as unknown[]) : [];
    const digits = (v: unknown): v is string =>
      typeof v === "string" &&
      v.length === 32 &&
      [...v].every((c) => "0123456789abcdef".includes(c));
    const expected = raw
      .filter(
        (r): r is [string, number, string] =>
          Array.isArray(r) &&
          digits(r[0]) &&
          r[0].slice(0, 5) === prefix &&
          Number.isInteger(r[1]) &&
          digits(r[2]),
      )
      .map(([key, scheme, cid]) => JSON.stringify({ key, scheme, cid }));
    assert.deepEqual(rows.map((r) => JSON.stringify(r)).sort(), expected.sort());
    for (const [i, row] of rows.entries())
      assert.ok(i === 0 || (rows[i - 1]?.key ?? "") <= row.key, "sorted by key");
  });
  assert.ok(accepted > 0);
});

test("records answers give records, passages and biographies the host accepts", async () => {
  const accepted = await drive("records_answer", async (input) => {
    const { records, truncated } = parseRecords(input, PREFIXES);
    for (const prefix of truncated) assert.ok(PREFIXES.has(prefix));
    const raw = rawEntries(input);
    for (const [id, record] of records) {
      assert.equal(record.id, id);
      checkRecord(record, raw.get(id) ?? []);
      const isbn = { kind: "index", id: { scheme: "isbn", value: "9780593135204" } } as const;
      const book = record.letter === "E" ? { edition: record } : { work: record };
      const answer = recordOf({ ...book, authors: [...records.values()] }, isbn);
      if (answer === undefined) continue;
      checkText(answer.title, 2048, "title");
      assert.ok(answer.identifiers.length > 0 && answer.identifiers.length <= 67);
      for (const genre of answer.genres ?? [])
        for (const piece of genre.path) checkText(piece.name, 800, "genre");
      for (const credit of answer.credits) checkText(credit.name, 800, "name");
      if (answer.coverUrl !== undefined) assert.equal(new URL(answer.coverUrl).protocol, "https:");
    }

    // The whole path from the mutated bytes to what the host validates.
    const client = new CatalogClient({
      workBits: 0,
      fetch: (url) =>
        Promise.resolve(
          Response.json(url.endsWith("session") ? { token: "t", expires_in: 3600 } : input),
        ),
    });
    for (const record of records.values()) {
      if (record.letter !== "P") continue;
      const found = await person(client, {
        name: "x",
        roles: [],
        ids: [{ source: "catalog", value: record.id }],
        workIdentifiers: [],
        languages: ["en"],
      });
      assert.equal(found.biographies.length, record.bio === undefined ? 0 : 1);
      for (const bio of found.biographies) {
        checkText(bio.text, 32 * 1024, "biography");
        checkText(bio.sourceUrl ?? "", 2048, "address");
        assert.equal(new URL(bio.sourceUrl ?? "").hostname, "en.wikipedia.org");
      }
    }
    const asked = { scheme: "openLibraryWork", value: "OL105W" } as const;
    const { groups } = await editions(client, {
      identifiers: [asked],
      mediaKinds: ["audio"],
      credential: { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false },
    });
    assert.ok(groups.length <= 1);
    for (const group of groups) {
      assert.equal(group.identifier, asked);
      const [workId] = group.workIdentifiers;
      const entries = raw.get(workId?.value ?? "") ?? [];
      assert.ok(entries.length > 0, "the group's work is in the answer");
      const listed = entries.flatMap((e) => (Array.isArray(e["audio"]) ? e["audio"] : []));
      assert.ok(group.editions.length <= 64);
      for (const edition of group.editions) {
        checkText(edition.title, 2048, "title");
        assert.equal(edition.mediaKind, "audio");
        const own = edition.identifiers.find((i) => i.scheme === "catalogEdition")?.value;
        assert.ok(
          listed.some((e) => (e as { id?: unknown } | null)?.id === own),
          "every audio edition is one its work lists",
        );
        for (const id of edition.identifiers) checkText(id.value, 100, "identifier");
      }
    }
    const { passages: plots } = await passages(client, {
      identifiers: [{ scheme: "openLibraryWork", value: "OL105W" }],
      languages: [],
    });
    for (const plot of plots) {
      checkText(plot.text, 64 * 1024, "plot");
      checkText(plot.sourceUrl, 2048, "address");
      assert.equal(new URL(plot.sourceUrl).hostname, "en.wikipedia.org");
      assert.ok(!/\s/.test(plot.sourceUrl));
      if (plot.title !== undefined) checkText(plot.title, 2048, "title");
      assert.equal(plot.licence, "CC-BY-SA-4.0");
    }
  });
  assert.ok(accepted > 0);
});

test("a title expansion contains unique works and people drawn from the response", async () => {
  const accepted = await drive("title_answer", (input) => {
    const found = parseTitleRecords(input);
    const raw = (input as { titles?: unknown } | null)?.titles;
    const ids = new Set<string>();
    const valid =
      Array.isArray(raw) &&
      raw.every((entry: unknown) => {
        if (
          !entry ||
          typeof entry !== "object" ||
          !("id" in entry) ||
          !("type" in entry) ||
          typeof entry.id !== "string" ||
          !/^[WP][0-7][0123456789ABCDEFGHJKMNPQRSTVWXYZ]{25}$/.test(entry.id) ||
          ids.has(entry.id)
        )
          return false;
        ids.add(entry.id);
        return entry.type === (entry.id[0] === "W" ? "work" : "person");
      });
    assert.equal(found !== undefined, valid);
    if (found && Array.isArray(raw)) {
      assert.deepEqual(new Set(found.keys()), ids);
      for (const [id, record] of found)
        checkRecord(
          record,
          (raw as Record<string, unknown>[]).filter((item) => item["id"] === id),
        );
    }
  });
  assert.ok(accepted > 0);
});

test("global results are one bounded ranked page of genuine work ids and scores", async () => {
  const accepted = await drive("search_answer", (input) => {
    const page = parseSearch(input, 10);
    const raw = input as { meaning: unknown; books: Record<string, unknown>[] };
    assert.equal(typeof page.meaning, "boolean");
    assert.equal(page.meaning, raw.meaning);
    assert.ok(Array.isArray(raw.books));
    assert.ok(page.books.length <= 10);
    assert.equal(page.books.length, raw.books.length);
    assert.equal(new Set(page.books.map((hit) => hit.id)).size, page.books.length);
    for (const [i, hit] of page.books.entries()) {
      assert.match(hit.id, /^W[0-7][0123456789ABCDEFGHJKMNPQRSTVWXYZ]{25}$/);
      assert.equal(hit.id, raw.books[i]?.id);
      assert.equal(hit.score, raw.books[i]?.score);
      assert.ok(Number.isFinite(hit.score) && hit.score >= 0 && hit.score <= 1);
      checkText(hit.title, 8192, "title");
      assert.ok(hit.authors.length <= 64);
      for (const name of hit.authors) checkText(name, 800, "author");
    }
  });
  assert.ok(accepted > 0);
});
