// What the episodes' search reads that the Worker did not write itself: the
// manifest of its sets, a set's list of gone keys, and what the daily
// build's Container asks for and offers. Seed corpus replay and seeded
// mutation fuzzing.
//
// The Container runs over texts anyone may publish in a feed, so its
// requests and what it says it made are untrusted (fuzzing ADR decision 6).

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { foundKey } from "./catalog-outbound.ts";
import { isEpisodeOutput, lateMonths, parseEpisodeStart, parseMade } from "./episode-job.ts";
import {
  episodeSetsBytes,
  emptySearch,
  GoneKeys,
  parseEpisodeSets,
  rebuildNames,
  setPieces,
  writeGone,
} from "./episode-sets.ts";
import { parseSearchManifest } from "./search-files.ts";
import { GENERATION_PATTERN } from "./vector-files.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/**
 * Whether a text is made of so many digits.
 *
 * @param text - The text.
 * @param least - Fewest.
 * @param most - Most.
 * @param of - The digits.
 * @returns True when it is.
 */
function digits(text: string | undefined, least: number, most = least, of = "0123456789"): boolean {
  const own = (text ?? "").split("");
  return own.length >= least && own.length <= most && own.every((c) => of.includes(c));
}

/**
 * Whether a text is a year and a month, read by its parts.
 *
 * @param text - The text.
 * @param strict - Whether the month must exist.
 * @returns True when it is.
 */
function isMonth(text: string, strict: boolean): boolean {
  const [year, month, ...more] = text.split("-");
  if (more.length > 0 || !digits(year, 4) || !digits(month, 2)) return false;
  return !strict || (Number(month) >= 1 && Number(month) <= 12);
}

/**
 * Whether a value is the counts of a set without episodes, by sorting its
 * fields into text.
 *
 * @param value - The value.
 * @returns True when it is.
 */
function isEmptySearch(value: unknown): boolean {
  if (typeof value !== "object" || value === null) return false;
  const { generation, sizes, ...own } = value as Record<string, unknown>;
  if (typeof generation !== "string" || !GENERATION_PATTERN.test(generation)) return false;
  if (typeof sizes !== "object" || sizes === null) return false;
  const text = (of: object, keys: string[]): string =>
    keys.map((key) => JSON.stringify((of as Record<string, unknown>)[key])).join();
  return (
    text(own, ["version", "model", "revision"]) === '1,"none","none"' &&
    text(own, ["dims", "works", "clusters", "sample"]) === "0,0,0,0" &&
    text(sizes, ["works", "centers", "terms", "postings"]) === "0,0,0,0"
  );
}

/**
 * Whether a value is a set, read field by field. The counts of its search
 * files have a fuzz test of their own (search-manifest.fuzz.test.ts).
 *
 * @param value - The value.
 * @param legacy - Whether to check the version 1 fields.
 * @returns True when it is.
 */
function isSet(value: unknown, legacy = false): boolean {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const { name, gone, about: size, search, showFiles } = value as Record<string, unknown>;
  const about = legacy ? 0 : size;
  if (typeof name !== "string" || typeof gone !== "number" || typeof about !== "number")
    return false;
  const seeded = name.startsWith("seed-") && digits(name.slice(5), 2);
  const ofShows = name === "shows" || name === "alike";
  if (legacy && name === "alike") return false;
  if (
    !legacy &&
    showFiles !== undefined &&
    !(
      ofShows &&
      typeof showFiles === "number" &&
      showFiles >= 1 &&
      showFiles <= 2 ** 53 - 1 &&
      showFiles % 1 === 0
    )
  )
    return false;
  if (!ofShows && !seeded && !isMonth(name, true)) return false;
  if (!(about >= 0 && about <= (ofShows ? 0 : 2 ** 30) && about % 1 === 0)) return false;
  if (!(gone >= 0 && gone <= 1e6 && gone % 1 === 0)) return false;
  return parseSearchManifest(search) !== undefined || isEmptySearch(search);
}

/**
 * Checks a manifest.
 *
 * @param text - The document.
 * @param label - Name for failures.
 */
function checkSets(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  const from = (typeof value === "object" && value !== null ? value : {}) as Record<
    string,
    unknown
  >;
  const { version, sets, retired } = from;
  let fine =
    (version === 2 || version === 1) &&
    Array.isArray(sets) &&
    Array.isArray(retired) &&
    sets.length <= 40 &&
    retired.length <= 100 &&
    [...(sets as unknown[]), ...(retired as unknown[])].every((set) => isSet(set, version === 1));
  let expected: string[] | undefined;
  if (fine) {
    const names = (sets as { name: string }[]).map(({ name }) => name);
    fine = names.every((name, i) => names.indexOf(name) === i);
    if (fine && version === 1) {
      const all = [...(sets as unknown[]), ...(retired as unknown[])] as {
        search: { generation: string };
      }[];
      if (names.includes("shows")) names.push("alike");
      if (names.length <= 40 && all.every(({ search }) => search.generation !== "upgraded"))
        expected = names;
    }
  }
  assert.deepEqual(rebuildNames(value, "upgraded"), expected, label);
  const got = parseEpisodeSets(value);
  assert.equal(got !== undefined, fine && version === 2, label);
  if (got === undefined) return;
  const again = JSON.parse(new TextDecoder().decode(episodeSetsBytes(got))) as unknown;
  assert.deepEqual(parseEpisodeSets(again), got, label);
  for (const set of got.sets) {
    const pieces = setPieces(set);
    const { works, centers, terms, postings } = set.search.sizes;
    assert.equal(
      pieces.reduce((sum, { size }) => sum + size, 0),
      works + centers + terms + postings + 8 * set.gone + set.about,
      label,
    );
    assert.equal(new Set(pieces.map(({ path }) => path)).size, pieces.length, label);
  }
}

/**
 * The sets a day's run may build, by the calendar's own arithmetic.
 *
 * @param day - The day, untrusted.
 * @returns Their names; none for a day that does not exist.
 */
function buildable(day: unknown): unknown[] {
  const [y = "", m = "", d = "", ...more] = typeof day === "string" ? day.split("-") : [];
  if (more.length > 0 || !digits(y, 4) || !digits(m, 2) || !digits(d, 2)) return [];
  const [year, month, date] = [Number(y), Number(m), Number(d)];
  const leap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
  const lengths = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  if (date < 1 || date > (lengths[month - 1] ?? 0)) return [];
  const [by, bm] = month === 1 ? [year - 1, 12] : [year, month - 1];
  const before = `${String(by).padStart(4, "0")}-${String(bm).padStart(2, "0")}`;
  if (date === 1) return [before, "shows", "alike"];
  return [`${y}-${m}`, "shows", "alike"];
}

/**
 * Whether some names are sets a day's run may build, each once.
 *
 * @param names - The names.
 * @param day - The day.
 * @returns True when there is at least one and all are.
 */
function areOf(names: readonly unknown[], day: unknown): boolean {
  const left = buildable(day);
  const current = left[0];
  let extra = false;
  for (const name of names) {
    const at = left.indexOf(name);
    if (at < 0) {
      if (
        extra ||
        typeof current !== "string" ||
        typeof name !== "string" ||
        !isMonth(name, true) ||
        name >= current
      )
        return false;
      extra = true;
      continue;
    }
    left.splice(at, 1);
  }
  return names.length > 0;
}

/**
 * Checks a start body.
 *
 * @param text - The body.
 * @param label - Name for failures.
 */
function checkStart(text: string, label: string): void {
  let fine = false;
  try {
    const value = JSON.parse(text) as Record<string, unknown> | null;
    const keys = Object.keys(value ?? {})
      .sort()
      .join();
    const { generation, sets } = value ?? {};
    fine = keys === "generation,sets" && Array.isArray(sets) && areOf(sets, generation);
  } catch {
    // Not JSON.
  }
  assert.equal(parseEpisodeStart(text) !== undefined, fine, label);
}

/**
 * Checks what a build says it made.
 *
 * @param text - The document.
 * @param label - Name for failures.
 */
function checkMade(text: string, label: string): void {
  let fine = false;
  try {
    const value = JSON.parse(text) as unknown;
    if (Array.isArray(value) && value.every((set) => isSet(set))) {
      const sets = value as { name: string; search: { generation: string } }[];
      const days = new Set(sets.map(({ search }) => search.generation));
      const names = sets.map(({ name }) => name);
      fine = days.size === 1 && areOf(names, [...days][0]);
    }
  } catch {
    // Not JSON.
  }
  assert.equal(parseMade(text) !== undefined, fine, label);
}

/**
 * Reads the build's request by its parts.
 *
 * @param url - The URL.
 * @returns The key it may have, or undefined.
 */
function keyOracle(url: string): string | undefined {
  const [scheme, empty, host, folder, found, month = "", file, ...more] = url.split("/");
  if (scheme !== "http:" || empty !== "" || host !== "catalog.internal") return undefined;
  if (folder === "podcasts" && found === "search" && month === "manifest.json")
    return file === undefined ? "podcasts/search/manifest.json" : undefined;
  if (folder === "podcasts" && found === "search") {
    const [piece = "", ...none] = more;
    const seeded = month.startsWith("seed-") && digits(month.slice(5), 2);
    const named =
      (seeded || isMonth(month, false)) &&
      digits(file, 1, 40, "abcdefghijklmnopqrstuvwxyz0123456789-") &&
      none.length === 0 &&
      ["about-", "gone-", "works-"].includes(piece.slice(0, -7)) &&
      piece.endsWith(".bin") &&
      digits(piece.slice(-7, -4), 3);
    return named ? `podcasts/search/${month}/${file}/${piece}` : undefined;
  }
  if (folder !== "podcasts" || found !== "found" || file === undefined || more.length > 0)
    return undefined;
  if (month !== "shows" && !isMonth(month, false)) return undefined;
  const key = `podcasts/found/${month}/${file}`;
  if (file === "") return key;
  if (!file.endsWith(".jsonl.gz")) return undefined;
  const [name = "", digest, ...extra] = file.slice(0, -".jsonl.gz".length).split(".");
  if (extra.length > 0 || (digest !== undefined && !digits(digest, 64, 64, "0123456789abcdef")))
    return undefined;
  const [hour, part, round, piece, ...rest] = name.split("-");
  return rest.length === 0 &&
    digits(hour, 1, 9) &&
    digits(part, 2, 2, "0123456789abcdef") &&
    digits(round, 1, 3) &&
    digits(piece, 1, 6)
    ? key
    : undefined;
}

describe("episode sets fuzz", () => {
  it("accepts only closed months marked before today's build", () => {
    const live = {
      sets: [{ name: "2026-11", gone: 0, about: 0, search: emptySearch("2026-12-03") }],
      retired: [],
    };
    const check = (key: string): void => {
      const [folder, kind, month = "", day = "", ...rest] = key.split("/");
      const valid =
        folder === "podcasts" &&
        kind === "late-transcripts" &&
        !rest.length &&
        isMonth(month, true) &&
        month < day.slice(0, 7) &&
        buildable(day).length > 0 &&
        day < "2027-01-02";
      const expired = valid && month === "2026-11" && day < "2026-12-03";
      assert.deepEqual(
        lateMonths("2027-01-02", live, [key]),
        {
          due: valid && !expired ? [month] : [],
          expired: expired ? [key] : [],
        },
        key,
      );
    };
    const corpus = seeds("late_transcripts");
    for (const [, text] of corpus) check(text.trim());
    for (let n = 1; n <= 5000; n++) {
      const rand = rng(n);
      check(
        mutate(rand, choose(rand, corpus)[1].trim(), [
          "..",
          "/",
          "2026-12",
          "02",
          "12",
          "31",
          "-",
          "9",
          "99",
        ]),
      );
    }
  });
  it("accepts exactly the manifests a field by field check accepts", () => {
    const corpus = seeds("episode_sets");
    for (const [name, text] of corpus) {
      assert.ok(parseEpisodeSets(JSON.parse(text)) !== undefined, name);
      checkSets(text, name);
    }
    const legacy = seeds("episode_sets_v1");
    for (const [name, text] of legacy) {
      const value: unknown = JSON.parse(text);
      assert.equal(parseEpisodeSets(value), undefined, name);
      assert.ok(rebuildNames(value, "upgraded"), name);
      checkSets(text, name);
    }
    const manifests = [...corpus, ...legacy];
    const fragments = [
      '"name":',
      '"gone":',
      '"about":',
      '"showFiles":',
      "upgraded",
      "0",
      "1000001",
      "-1",
      "1.5",
      "seed-01",
      "alike",
      "2026-13",
      "2027-01",
      "null",
      "[]",
      "{}",
      ",",
      '"',
    ];
    for (let s = 1; s <= 10_000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, manifests);
      checkSets(mutate(rand, text, fragments), `${name} seed ${s}`);
    }
  });

  it("accepts exactly the starts and results of the sets a day may build", () => {
    const targets = [
      ["episode_start", checkStart, (text: string) => parseEpisodeStart(text)],
      ["episode_made", checkMade, (text: string) => parseMade(text)],
    ] as const;
    const fragments = [
      "2026-12",
      "2027-01-01",
      "-02-29",
      "-01",
      "0000",
      "shows",
      "seed-00",
      '"',
      ",",
      "[",
      "]",
      "{}",
      "null",
      ',"x":1',
    ];
    for (const [target, check, parse] of targets) {
      const corpus = seeds(target);
      for (const [name, text] of corpus) {
        assert.ok(parse(text) !== undefined, name);
        check(text, name);
      }
      for (let s = 1; s <= 10_000; s++) {
        const rand = rng(s);
        const [name, text] = choose(rand, corpus);
        const mutated = mutate(rand, text, fragments);
        check(mutated, `${name} seed ${s}: ${JSON.stringify(mutated.slice(0, 200))}`);
      }
    }
  });

  it("gives the build a set's rows and nothing else", () => {
    const corpus = seeds("episode_catalog_file");
    const check = (url: string, label: string): void => {
      assert.equal(foundKey("GET", url), keyOracle(url), label);
      assert.equal(foundKey("POST", url), undefined, label);
    };
    for (const [name, url] of corpus) {
      assert.ok(foundKey("GET", url) !== undefined, name);
      check(url, name);
    }
    const fragments = [
      "/",
      "../",
      "%2e",
      "?x",
      "#x",
      "found/",
      "search/",
      "about-",
      "gone-",
      "works-",
      "2026-12",
      "." + "a".repeat(64),
      "-",
      ".gz",
      "@",
      "\n",
    ];
    for (let s = 1; s <= 10_000; s++) {
      const rand = rng(s);
      const [name, url] = choose(rand, corpus);
      const mutated = mutate(rand, url, fragments);
      check(mutated, `${name} seed ${s}: ${JSON.stringify(mutated)}`);
    }
  });

  it("finds in a list of gone keys what a set of them holds, however damaged", () => {
    for (let s = 1; s <= 300; s++) {
      const rand = rng(s);
      const key = (): string => {
        const show = Math.floor(rand() * 20)
          .toString(16)
          .padStart(16, "0");
        return rand() < 0.2
          ? show
          : show +
              Math.floor(rand() * 20)
                .toString(16)
                .padStart(16, "0");
      };
      const keys = new Set(Array.from({ length: Math.floor(rand() * 60) }, key));
      const bytes = writeGone(keys);
      const gone = new GoneKeys(bytes);
      for (let i = 0; i < 40; i++) {
        const asked = key().padEnd(32, "0");
        assert.equal(gone.has(asked), keys.has(asked) || keys.has(asked.slice(0, 16)), `${s}`);
        assert.equal(GoneKeys.any([gone], asked), gone.has(asked), `${s}`);
      }
      // Damage may hide keys but never keeps a search from ending.
      for (let i = 0; i < 5; i++) bytes[Math.floor(rand() * bytes.length)] = rand() * 256;
      new GoneKeys(bytes.subarray(0, Math.floor(rand() * bytes.length))).has(key());
    }
  });

  it("serves only what the build makes for the object", () => {
    const folder = "podcasts/search/2026-12/2026-12-29";
    for (const key of [
      "podcasts/search/made.json",
      `${folder}/works-000.bin`,
      `${folder}/gone-000.bin`,
      `${folder}/about-000.bin`,
      "podcasts/search/alike/2026-12-29/works-000.bin",
    ])
      assert.ok(isEpisodeOutput(key), key);
    for (const key of [
      "",
      "podcasts/search/manifest.json",
      `${folder}/rows-000.bin`,
      `${folder}/works-0.bin`,
      `${folder}/../works-000.bin`,
      "../rows/podcasts/found/2026-12/1-00-0-0.jsonl.gz",
    ])
      assert.ok(!isEpisodeOutput(key), key);
  });
});
