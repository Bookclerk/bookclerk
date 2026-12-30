// Fuzzing for the Worker's untrusted-input parsers, as the fuzzing ADR asks
// of boundaries outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
// decision 6): each seed in fuzz/<target>/ is replayed, then seeded mutations
// of the seeds are checked against an independent oracle. Run with `npm test`;
// FUZZ_SEED and FUZZ_ITERATIONS pick another run, and a failure prints the
// seed and input that reproduce it.

import assert from "node:assert/strict";
import { test } from "vitest";

import { renderMermaidSVG } from "beautiful-mermaid";

import { cleanSvg, diagram } from "./diagram.ts";
import { HTTP_METHODS } from "./api-reference.ts";
import {
  generatedSource,
  isGenerated,
  MAX_GENERATED_PATH_LENGTH,
  MAX_REFERENCES,
  parseGenerated,
  referenceModules,
  referenceOf,
  webApiOf,
  webApiPages,
} from "./generated.ts";
import type { GeneratedManifest, GeneratedReference } from "./generated.ts";
import { highlight } from "./highlight.ts";
import { datedPages, formatDate, MAX_DOC_KEY_LENGTH, pageDate } from "./last-updated.ts";
import {
  MAX_DOCUMENT_BYTES,
  MAX_SITEMAP_ENTRIES,
  previousSnapshotRun,
  readSitemap,
  readSnapshot,
} from "./indexnow.ts";
import { renderDoc, SEARCH_INDEX, timeHtml } from "./render.ts";
import {
  docsTarget,
  publishedCommit,
  pickEncoding,
  renderAddress,
  renderFormat,
  sitePageLocation,
} from "./worker.ts";
import type { Encoding } from "./worker.ts";

/**
 * Every seed under fuzz/, by path from this module (`./fuzz/<target>/<name>`).
 * Vite reads them when it transforms this test, so it runs inside the
 * Workers runtime, which has no view of the repository.
 */
const SEEDS: Readonly<Record<string, string>> = import.meta.glob<string>("./fuzz/*/*", {
  query: "?raw",
  import: "default",
  eager: true,
});

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated inputs checked per target. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 20000);

/** Fragments Accept-Encoding mutations splice in: list and parameter syntax, codings, odd qvalues and whitespace. */
const FRAGMENTS = [
  ",",
  ";",
  "=",
  " ",
  "\t",
  "q",
  "Q",
  "q=",
  "br",
  "BR",
  "gzip",
  "*",
  "identity",
  "0",
  "1",
  ".",
  "0.5",
  "1.000",
  "1.0001",
  ".5",
  "0x1",
  "1e0",
  "-0",
  " ",
  "\u0000",
  "é",
];

/**
 * Seeds a small deterministic PRNG (mulberry32).
 *
 * @param seed - Any 32-bit integer.
 * @returns A generator of floats in [0, 1).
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
 * Applies one to four random edits to an input.
 *
 * @param input - The input to mutate.
 * @param seeds - Every seed, for splicing.
 * @param rand - The PRNG.
 * @param fragments - Snippets of the target's syntax to splice in.
 * @returns The mutated input.
 */
function mutate(
  input: string,
  seeds: readonly string[],
  rand: () => number,
  fragments: readonly string[] = FRAGMENTS,
): string {
  let out = input;
  const pick = (list: readonly string[]): string => list[Math.floor(rand() * list.length)] ?? "";
  for (let n = 1 + Math.floor(rand() * 4); n > 0; n--) {
    const at = Math.floor(rand() * (out.length + 1));
    switch (Math.floor(rand() * 5)) {
      case 0:
        out = out.slice(0, at) + pick(fragments) + out.slice(at);
        break;
      case 1:
        out = out.slice(0, at) + out.slice(at + 1 + Math.floor(rand() * 4));
        break;
      case 2:
        out = out.slice(0, at) + out.slice(at).toUpperCase();
        break;
      case 3:
        out = `${out}, ${pick(seeds)}`;
        break;
      default:
        out = out.slice(0, at) + out.slice(Math.floor(rand() * (out.length + 1)));
    }
  }
  return out;
}

/**
 * Reads a qvalue the way RFC 9110 §12.4.2 spells it, without a regular
 * expression: "0" or "1", optionally followed by "." and up to three digits,
 * which must be zeros after a "1".
 *
 * @param text - The parameter value.
 * @returns The weight, or 0 for anything else.
 */
function oracleQvalue(text: string): number {
  if (text !== "0" && text !== "1" && !text.startsWith("0.") && !text.startsWith("1.")) return 0;
  const decimals = text.slice(2);
  if (decimals.length > 3) return 0;
  for (const c of decimals) {
    if (c < "0" || c > "9") return 0;
    if (text[0] === "1" && c !== "0") return 0;
  }
  return text[0] === "1" ? 1 : Number(`0.${decimals || "0"}`);
}

/**
 * The coding an Accept-Encoding header should get, computed independently of
 * worker.ts: every member's weight is collected first, then Brotli and gzip
 * are compared with `*` standing in for an unlisted coding.
 *
 * @param header - The header.
 * @returns The expected choice.
 */
function oracleEncoding(header: string): Encoding | null {
  const weights: Record<string, number> = Object.create(null);
  for (const member of header.split(",")) {
    const [name = "", ...params] = member.split(";");
    const coding = name.trim().toLowerCase();
    if (coding === "") continue;
    const qs = params.filter((p) => (p.split("=")[0] ?? "").trim().toLowerCase() === "q");
    const last = qs.at(-1);
    const weight =
      last === undefined
        ? 1
        : last.includes("=")
          ? oracleQvalue(last.slice(last.indexOf("=") + 1).trim())
          : 0;
    weights[coding] = Math.max(weights[coding] ?? 0, weight);
  }
  const of = (coding: string): number =>
    coding in weights ? (weights[coding] ?? 0) : (weights["*"] ?? 0);
  const br = of("br");
  const gzip = of("gzip");
  if (br === 0 && gzip === 0) return null;
  return br >= gzip ? "br" : "gzip";
}

/**
 * Reads a target's seed corpus.
 *
 * @param target - The directory under fuzz/.
 * @returns The seeds.
 */
function corpus(target: string): string[] {
  const prefix = `./fuzz/${target}/`;
  const seeds = Object.keys(SEEDS)
    .filter((path) => path.startsWith(prefix))
    .sort()
    .map((path) => SEEDS[path] ?? "");
  if (seeds.length === 0) throw new Error(`no seeds in fuzz/${target}`);
  return seeds;
}

test("pickEncoding agrees with the oracle on its seed corpus", () => {
  const seeds = corpus("accept_encoding");
  assert.ok(seeds.length >= 10);
  for (const seed of seeds)
    assert.equal(pickEncoding(seed), oracleEncoding(seed), JSON.stringify(seed));
});

test("pickEncoding agrees with the oracle on mutated inputs", () => {
  const seeds = corpus("accept_encoding");
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const input = mutate(seeds[Math.floor(rand() * seeds.length)] ?? "", seeds, rand);
    const got = pickEncoding(input);
    assert.ok(got === null || got === "br" || got === "gzip", JSON.stringify(input));
    assert.equal(
      got,
      oracleEncoding(input),
      `FUZZ_SEED=${SEED} iteration ${i}: ${JSON.stringify(input)}`,
    );
  }
});

/** Fragments code-block mutations splice in: quotes, escapes, comment marks, HTML-special characters and names. */
const CODE_FRAGMENTS = [
  '"',
  "'",
  "`",
  "\\",
  "#",
  "//",
  "/*",
  "*/",
  "--",
  "-",
  "$",
  "${",
  "}",
  "[",
  "]",
  "[[",
  "=",
  ":",
  "\n",
  " ",
  "\t",
  "<",
  ">",
  "&",
  "&amp;",
  "0x1",
  "1.5",
  "true",
  "fn",
  "SELECT",
  "sudo",
  "|",
  ";",
  "é",
  "\u0000",
  '<span class="hl-c">',
];

/** Language names the highlight seeds name, plus names it does not know. */
const LANGUAGES = [
  "bash",
  "sh",
  "console",
  "toml",
  "yaml",
  "json",
  "ts",
  "rust",
  "python",
  "sql",
  "nginx",
  "http",
  "text",
  "",
  "mermaid",
  "TOML",
];

/** The entities highlight.ts writes, and the characters they stand for. */
const ENTITIES: readonly [string, string][] = [
  ["&amp;", "&"],
  ["&lt;", "<"],
  ["&gt;", ">"],
  ["&quot;", '"'],
  ["&#39;", "'"],
];

/**
 * Reads highlight.ts's output back to text, written without reference to
 * highlight.ts: the output may only be escaped text and non-empty, unnested
 * `<span class="hl-X">` elements with X one of c, s, n, k, v, f.
 *
 * @param html - The output.
 * @returns The text it shows, or null when it holds anything else.
 */
function oracleText(html: string): string | null {
  const open = '<span class="hl-';
  let out = "";
  let inSpan = false;
  let spanText = 0;
  let i = 0;
  while (i < html.length) {
    if (html.startsWith(open, i)) {
      const kind = html[i + open.length] ?? "";
      if (
        inSpan ||
        !"csnkvf".includes(kind) ||
        kind === "" ||
        html.slice(i + open.length + 1, i + open.length + 3) !== '">'
      )
        return null;
      inSpan = true;
      spanText = 0;
      i += open.length + 3;
      continue;
    }
    if (html.startsWith("</span>", i)) {
      if (!inSpan || spanText === 0) return null;
      inSpan = false;
      i += "</span>".length;
      continue;
    }
    const c = html[i] ?? "";
    if (c === "<" || c === ">" || c === '"' || c === "'") return null;
    if (c === "&") {
      const entity = ENTITIES.find(([e]) => html.startsWith(e, i));
      if (entity === undefined) return null;
      out += entity[1];
      i += entity[0].length;
    } else {
      out += c;
      i += 1;
    }
    spanText++;
  }
  return inSpan ? null : out;
}

/**
 * Splits a highlight seed into its language (first line) and code (the rest).
 *
 * @param seed - The seed file's text.
 * @returns The language name and the code.
 */
function splitSeed(seed: string): [string, string] {
  const newline = seed.indexOf("\n");
  return newline === -1 ? [seed, ""] : [seed.slice(0, newline), seed.slice(newline + 1)];
}

/**
 * Checks one highlight run against the oracle.
 *
 * @param code - The code block.
 * @param lang - The fence's language.
 * @param context - What to print on failure.
 */
function checkHighlight(code: string, lang: string, context: string): void {
  const html = highlight(code, lang);
  if (html === null) {
    assert.ok(
      ["text", "", "mermaid"].includes(lang),
      `${context}: no grammar for ${JSON.stringify(lang)}`,
    );
    return;
  }
  assert.equal(
    oracleText(html),
    code,
    `${context}: ${JSON.stringify(code)} -> ${JSON.stringify(html)}`,
  );
  if (lang.toLowerCase() === "console") {
    // Terminal output stays plain: only a `$ ` line, or a line continuing
    // one that ends in an unescaped `\` (an odd run), may carry spans.
    // Spans never cross a newline.
    const codeLines = code.split("\n");
    const htmlLines = html.split("\n");
    assert.equal(htmlLines.length, codeLines.length, context);
    let command = false;
    codeLines.forEach((line, n) => {
      command =
        line.startsWith("$ ") || (command && /(^|[^\\])(\\\\)*\\$/.test(codeLines[n - 1] ?? ""));
      if (!command)
        assert.ok(
          !(htmlLines[n] ?? "").includes("<span"),
          `${context}: output line ${n} colored in ${JSON.stringify(code)} -> ${JSON.stringify(html)}`,
        );
    });
  }
}

test("highlight keeps its seed corpus intact and markup-free", () => {
  const seeds = corpus("highlight");
  assert.ok(seeds.length >= 10);
  for (const seed of seeds) {
    const [lang, code] = splitSeed(seed);
    checkHighlight(code, lang, "seed");
    assert.notEqual(highlight(code, lang), null, lang);
  }
});

test("highlight keeps mutated code intact and markup-free", () => {
  const seeds = corpus("highlight").map((seed) => splitSeed(seed)[1]);
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const code = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      CODE_FRAGMENTS,
    );
    const lang = LANGUAGES[Math.floor(rand() * LANGUAGES.length)] ?? "bash";
    checkHighlight(code, lang, `FUZZ_SEED=${SEED} iteration ${i} (${lang})`);
  }
});

/** Fragments dates-file mutations splice in: JSON syntax, keys, numbers, dates and odd characters. */
const DATE_FRAGMENTS = [
  '"',
  "{",
  "}",
  "[",
  "]",
  ":",
  ",",
  "\\",
  "\\u0000",
  " ",
  "\n",
  "1",
  "2",
  "0",
  "9",
  "-",
  "-02-29",
  "-13-",
  "1.0",
  "1e0",
  "null",
  "true",
  '"version"',
  '"pages"',
  '"README"',
  '"__proto__"',
  "2026-10-26",
  "T",
  "Z",
  "T12:00:00Z",
  "T23:59:59Z",
  "T24:00:00Z",
  "T12:60:00Z",
  "+00:00",
  ".000",
  "<",
  "&",
  "é",
];

/** Page keys the dates-file fuzzing asks for. */
const DATE_KEYS = [
  "README",
  "guide/getting-started",
  "adr/control-plane",
  "server/backups",
  "__proto__",
  "constructor",
  "toString",
  "",
  "missing",
];

/** Full month names, written without reference to last-updated.ts. */
const MONTH_NAMES = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];

/**
 * The date pageDate should find, computed independently of last-updated.ts:
 * the structure is checked with `in`/`typeof` lookups on a null-prototype copy,
 * the date with digit-by-digit reading and a days-in-month table, and the
 * optional `THH:MM:SSZ` time character by character with its field ranges.
 *
 * @param json - The dates file.
 * @param key - The page key.
 * @returns The expected `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SSZ`, or null.
 */
function oraclePageDate(json: string, key: string): string | null {
  let document: unknown;
  try {
    document = JSON.parse(json);
  } catch {
    return null;
  }
  if (typeof document !== "object" || document === null || document instanceof Array) return null;
  const top: Record<string, unknown> = Object.assign(Object.create(null), document);
  if (top["version"] !== 1) return null;
  const pages = top["pages"];
  if (typeof pages !== "object" || pages === null || pages instanceof Array) return null;
  if (!Object.getOwnPropertyNames(pages).includes(key)) return null;
  const value = Object.getOwnPropertyDescriptor(pages, key)?.value;
  if (
    typeof value !== "string" ||
    (value.length !== 10 && value.length !== 20) ||
    value[4] !== "-" ||
    value[7] !== "-"
  )
    return null;
  if (value.length === 20) {
    if (value[10] !== "T" || value[13] !== ":" || value[16] !== ":" || value[19] !== "Z")
      return null;
    const fields = [value.slice(11, 13), value.slice(14, 16), value.slice(17, 19)];
    const limits = [23, 59, 59];
    for (let f = 0; f < 3; f++) {
      const text = fields[f] ?? "";
      const tens = text.charCodeAt(0) - 48;
      const ones = text.charCodeAt(1) - 48;
      if (tens < 0 || tens > 9 || ones < 0 || ones > 9) return null;
      if (tens * 10 + ones > (limits[f] ?? 0)) return null;
    }
  }
  let year = 0;
  let month = 0;
  let day = 0;
  for (let i = 0; i < 10; i++) {
    if (i === 4 || i === 7) continue;
    const code = value.charCodeAt(i) - 48;
    if (code < 0 || code > 9) return null;
    if (i < 4) year = year * 10 + code;
    else if (i < 7) month = month * 10 + code;
    else day = day * 10 + code;
  }
  const leap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
  if (year === 0 || days === undefined || day < 1 || day > days) return null;
  return value;
}

/**
 * Checks one pageDate run, and the text the page would show, against the oracle.
 *
 * @param json - The dates file.
 * @param key - The page key.
 * @param context - What to print on failure.
 */
function checkPageDate(json: string, key: string, context: string): void {
  const got = pageDate(json, key);
  assert.equal(
    got,
    oraclePageDate(json, key),
    `${context}: ${JSON.stringify(key)} in ${JSON.stringify(json)}`,
  );
  if (got === null) return;
  const shown = formatDate(got);
  const [year = "", month = "", day = ""] = got.slice(0, 10).split("-");
  assert.equal(
    shown,
    `${MONTH_NAMES[Number(month) - 1]?.slice(0, 3)} ${Number(day)}, ${year}`,
    context,
  );
  assert.match(shown, /^[A-Za-z]{3} [0-9]{1,2}, [0-9]{4}$/, context);
  // The element needs no escaping: only the date's own characters reach it.
  const element = timeHtml(got);
  if (got.length === 20) {
    assert.equal(
      element,
      `<time datetime="${got}" data-local-date title="${shown}, ${got.slice(11, 16)} UTC">${shown}</time>`,
      context,
    );
  } else {
    assert.equal(element, `<time datetime="${got}">${shown}</time>`, context);
  }
}

test("pageDate agrees with the oracle on its seed corpus", () => {
  const seeds = corpus("last_updated");
  assert.ok(seeds.length >= 10);
  let found = 0;
  for (const seed of seeds) {
    for (const key of DATE_KEYS) {
      checkPageDate(seed, key, "seed");
      if (pageDate(seed, key) !== null) found++;
    }
  }
  assert.ok(found >= 5, "the seeds hold valid dates");
});

test("pageDate agrees with the oracle on mutated inputs", () => {
  const seeds = corpus("last_updated");
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const json = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      DATE_FRAGMENTS,
    );
    const key = DATE_KEYS[Math.floor(rand() * DATE_KEYS.length)] ?? "README";
    checkPageDate(json, key, `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});

/**
 * Tells whether a key may become a sitemap URL, written apart from
 * last-updated.ts's pattern: `/`-separated segments, each non-empty, not
 * starting with `.`, and made of ASCII letters, digits, `.`, `_` and `-`.
 *
 * @param key - The page key.
 * @returns True when the sitemap may list it.
 */
function oracleDocKey(key: string): boolean {
  if (key.length === 0 || key.length > MAX_DOC_KEY_LENGTH) return false;
  return key.split("/").every((segment) => {
    if (segment === "" || segment.startsWith(".")) return false;
    for (const ch of segment) {
      const ok =
        (ch >= "a" && ch <= "z") ||
        (ch >= "A" && ch <= "Z") ||
        (ch >= "0" && ch <= "9") ||
        ch === "." ||
        ch === "_" ||
        ch === "-";
      if (!ok) return false;
    }
    return true;
  });
}

/**
 * Checks one datedPages run against the oracle: null exactly when the
 * document is not a version 1 dates file, else every listed key with a real
 * date that may become a URL, in the file's order, and nothing else.
 *
 * @param json - The dates file.
 * @param context - What to print on failure.
 */
function checkDatedPages(json: string, context: string): void {
  const got = datedPages(json);
  let pages: unknown = null;
  try {
    const document: unknown = JSON.parse(json);
    if (typeof document === "object" && document !== null && !(document instanceof Array)) {
      const top: Record<string, unknown> = Object.assign(Object.create(null), document);
      if (
        top["version"] === 1 &&
        typeof top["pages"] === "object" &&
        top["pages"] !== null &&
        !(top["pages"] instanceof Array)
      )
        pages = top["pages"];
    }
  } catch {
    pages = null;
  }
  if (pages === null) {
    assert.equal(got, null, `${context}: ${JSON.stringify(json)}`);
    return;
  }
  const expected = Object.getOwnPropertyNames(pages)
    .filter((key) => oracleDocKey(key))
    .flatMap((key) => {
      const date = oraclePageDate(json, key);
      return date === null ? [] : [{ key, date }];
    });
  assert.deepEqual(got, expected, `${context}: ${JSON.stringify(json)}`);
}

test("datedPages agrees with the oracle on its seed corpus", () => {
  const seeds = corpus("last_updated");
  let listed = 0;
  for (const seed of seeds) {
    checkDatedPages(seed, "seed");
    listed += datedPages(seed)?.length ?? 0;
  }
  assert.ok(listed >= 5, "the seeds list valid pages");
});

test("datedPages agrees with the oracle on mutated inputs", () => {
  const seeds = corpus("last_updated");
  const rand = prng(SEED ^ 0x51);
  for (let i = 0; i < ITERATIONS; i++) {
    const json = mutate(seeds[Math.floor(rand() * seeds.length)] ?? "", seeds, rand, [
      ...DATE_FRAGMENTS,
      "/",
      "//",
      "./",
      "../",
      ".",
      "_",
    ]);
    checkDatedPages(json, `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});

/** Fragments manifest mutations splice in: JSON punctuation, the field names, kinds, paths and markup. */
const MANIFEST_FRAGMENTS = [
  '"',
  "{",
  "}",
  "[",
  "]",
  ":",
  ",",
  "\\",
  "\\u0000",
  " ",
  "\n",
  "1",
  "2",
  "null",
  "true",
  "false",
  '"version"',
  '"references"',
  '"sources"',
  '"folder"',
  '"kind"',
  '"title"',
  '"source"',
  '"landing"',
  '"pages"',
  '"web-api"',
  '"python"',
  '"rust-crates"',
  '"typescript"',
  '"rust-sdk"',
  '"server/api"',
  '"server/api/README"',
  '"plugins/sdk/python/workerd"',
  '"__proto__"',
  '"constructor"',
  "/",
  "//",
  "./",
  "../",
  ".",
  "_",
  "-",
  "<",
  "&",
  "é",
];

/** Page keys the manifest fuzzing asks about. */
const MANIFEST_KEYS = [
  "README",
  "server/api/README",
  "server/api/jobs",
  "server/api/schemas",
  "server/api",
  "plugins/sdk/python/README",
  "plugins/sdk/python/workerd",
  "plugins/sdk/python/workerd/types",
  "internals/crates/README",
  "internals/crates/bookclerk_media/README",
  "internals/crates/bookclerk_media/mp3",
  "contributing/ui/api",
  "__proto__",
  "constructor",
  "toString",
  "",
  "missing",
];

/** The kinds the manifest may name, written apart from generated.ts. */
const ORACLE_KINDS = ["typescript", "python", "rust-sdk", "web-api", "rust-crates"];

/**
 * Tells whether a value is a path the manifest may hold, written apart
 * from generated.ts: a string of bounded length whose segments pass
 * oracleDocKey.
 *
 * @param value - The value.
 * @returns True for a usable path.
 */
function oracleManifestPath(value: unknown): value is string {
  return (
    typeof value === "string" && value.length <= MAX_GENERATED_PATH_LENGTH && oracleDocKey(value)
  );
}

/**
 * Reads a manifest the way generated.ts should, written apart from it:
 * through property descriptors, by exact types, refusing the whole
 * document on the first fault.
 *
 * @param json - The file's text.
 * @returns The manifest, or null.
 */
function oracleManifest(json: string): GeneratedManifest | null {
  let document: unknown;
  try {
    document = JSON.parse(json);
  } catch {
    return null;
  }
  const record = (v: unknown): Record<string, unknown> | null =>
    typeof v === "object" && v !== null && !(v instanceof Array)
      ? Object.assign(Object.create(null), v)
      : null;
  const top = record(document);
  if (top === null || top["version"] !== 1) return null;
  const list = top["references"];
  if (!(list instanceof Array) || list.length > MAX_REFERENCES) return null;
  const references: GeneratedReference[] = [];
  const folders: string[] = [];
  for (const entry of list) {
    const r = record(entry);
    if (r === null) return null;
    const folder = r["folder"];
    const kind = r["kind"];
    const title = r["title"];
    const source = r["source"];
    const landing = r["landing"];
    const pages = r["pages"];
    if (!oracleManifestPath(folder) || folders.includes(folder)) return null;
    if (typeof kind !== "string" || !ORACLE_KINDS.includes(kind)) return null;
    if (typeof title !== "string" || title === "" || title.length > 200) return null;
    if (!oracleManifestPath(source) || source.split("/").includes("..")) return null;
    if (landing !== true && landing !== false) return null;
    if (!(pages instanceof Array)) return null;
    const keys: string[] = [];
    for (const page of pages) {
      if (!oracleManifestPath(page) || !page.startsWith(`${folder}/`) || keys.includes(page))
        return null;
      keys.push(page);
    }
    folders.push(folder);
    references.push({
      folder,
      kind: kind as GeneratedReference["kind"],
      title,
      source,
      landing,
      pages: keys,
    });
  }
  const rawSources = top["sources"] === undefined ? {} : record(top["sources"]);
  if (rawSources === null) return null;
  const sources: Record<string, string> = {};
  for (const key of Object.getOwnPropertyNames(rawSources)) {
    const value = rawSources[key];
    if (!oracleManifestPath(key) || !oracleManifestPath(value) || value.split("/").includes(".."))
      return null;
    sources[key] = value;
  }
  return { references, sources };
}

/**
 * Checks one parseGenerated run against the oracle, and the lookups built
 * on the manifest against plain derivations from the oracle's reading.
 *
 * @param json - The manifest's text.
 * @param context - What to print on failure.
 */
function checkManifest(json: string, context: string): void {
  const got = parseGenerated(json);
  const expected = oracleManifest(json);
  assert.deepEqual(got, expected, `${context}: ${JSON.stringify(json)}`);
  if (got === null || expected === null) {
    assert.equal(webApiPages(got), null, context);
    for (const key of MANIFEST_KEYS) {
      assert.equal(referenceOf(got, key), null, context);
      assert.equal(isGenerated(got, key), false, context);
      assert.equal(generatedSource(got, key), null, context);
    }
    return;
  }
  // The parsed manifest carries nothing but the fields read: no prototype
  // keys reach it through `sources`.
  assert.equal(Object.getPrototypeOf(got.sources), Object.prototype, context);
  for (const key of ["__proto__", "constructor", "toString"])
    assert.ok(
      !Object.hasOwn(got.sources, key) || Object.hasOwn(expected.sources, key),
      `${context}: ${key}`,
    );
  const web = expected.references.find((r) => r.kind === "web-api");
  assert.deepEqual(webApiPages(got), web === undefined ? null : webApiOf(web.folder), context);
  for (const key of MANIFEST_KEYS) {
    const owner: GeneratedReference | null =
      expected.references.find((r) => r.pages.includes(key)) ??
      expected.references.find((r) => r.landing && key === `${r.folder}/README`) ??
      null;
    assert.deepEqual(referenceOf(got, key), owner, `${context}: ${key}`);
    assert.equal(
      isGenerated(got, key),
      expected.references.some((r) => r.pages.includes(key)),
      `${context}: ${key}`,
    );
    // The source: the entry for the page or its nearest folder, else the owner's.
    const own = key.endsWith("/README") ? key.slice(0, -"/README".length) : key;
    let source: string | null = null;
    const parts = own.split("/");
    for (let n = parts.length; n >= 1 && source === null; n--) {
      const candidate = parts.slice(0, n).join("/");
      if (Object.hasOwn(expected.sources, candidate)) source = expected.sources[candidate] ?? null;
    }
    assert.equal(generatedSource(got, key), source ?? owner?.source ?? null, `${context}: ${key}`);
  }
  for (const reference of got.references) {
    const modules = referenceModules(reference);
    const depth = (k: string): number => k.slice(reference.folder.length + 1).split("/").length;
    const direct = reference.pages.filter((k) =>
      depth(k) === 1 ? !k.endsWith("/README") : depth(k) === 2 && k.endsWith("/README"),
    );
    assert.deepEqual(
      modules.map((m) => m.key),
      direct,
      `${context}: modules of ${reference.folder}`,
    );
    for (const m of modules) {
      assert.ok(oracleDocKey(m.title) && !m.title.includes("/"), `${context}: ${m.title}`);
      assert.ok(
        m.key === `${reference.folder}/${m.title}` ||
          m.key === `${reference.folder}/${m.title}/README`,
        context,
      );
    }
  }
}

test("parseGenerated agrees with the oracle on its seed corpus", () => {
  const seeds = corpus("generated");
  assert.ok(seeds.length >= 10);
  let read = 0;
  for (const seed of seeds) {
    checkManifest(seed, "seed");
    read += parseGenerated(seed)?.references.length ?? 0;
  }
  assert.ok(read >= 4, "the seeds hold valid references");
});

test("parseGenerated agrees with the oracle on mutated inputs", () => {
  const seeds = corpus("generated");
  const rand = prng(SEED ^ 0x9e);
  for (let i = 0; i < ITERATIONS; i++) {
    const json = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      MANIFEST_FRAGMENTS,
    );
    checkManifest(json, `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});

/** The Web API reference's pages, as the API layout fuzzing keys them. */
const API = webApiOf("api/web");

/** Fragments diagram-source mutations splice in: Mermaid arrows, brackets, directives and HTML-special text. */
const DIAGRAM_FRAGMENTS = [
  "-->",
  "---",
  "-.->",
  "==>",
  "--",
  "|",
  "[",
  "]",
  "(",
  ")",
  "{",
  "}",
  "((",
  "[(",
  ">",
  "<",
  "&",
  '"',
  "'",
  ":",
  ";",
  "\n",
  " ",
  "%%",
  "subgraph X",
  "end",
  "direction LR",
  "<br/>",
  "<b>",
  "<i>",
  "style A fill:#000",
  "classDef c fill:red",
  "url(",
  "url(#x)",
  "javascript:",
  "onload=",
  "<script>",
  "&amp;",
  "é",
  "\u0000",
  "[*]",
  "note right of A: x",
];

/** Fragments SVG mutations splice in: tags, attributes, references and the markup cleanSvg must refuse. */
const SVG_FRAGMENTS = [
  "<",
  ">",
  "/>",
  "</g>",
  "<g>",
  '"',
  "=",
  " ",
  "<style>",
  "</style>",
  "<script>",
  "<foreignObject>",
  '<a href="x">',
  ' onload="x"',
  ' href="#x"',
  ' xlink:href="x"',
  ' style="fill:red"',
  ' class="x"',
  ' data-x="y"',
  ' fill="url(#arrowhead)"',
  ' fill="url(http://x/)"',
  ' id="x y"',
  "&",
  "&amp;",
  "&#60;",
  "<!--",
  "-->",
  "<![CDATA[",
  "<svg>",
  "</svg>",
  "<text>",
  "</text>",
  "é",
  "\u0000",
];

/** Classes a drawn diagram may keep, written apart from diagram.ts's list. */
const CLASSES =
  /^(mono|xychart-(bar|line|line-shadow|dot|grid|label|axis-title|title|color-[0-9]{1,2}))$/;

/** Elements a drawn diagram may hold, written apart from diagram.ts's list. */
const SVG_ELEMENTS =
  /^(svg|g|defs|marker|path|polygon|polyline|line|rect|circle|ellipse|text|tspan)$/;

/**
 * Checks markup the docs page will embed as a diagram, independently of
 * diagram.ts: it splits on `<…>` runs and checks each tag and text, then
 * that elements nest, that the root is one `<svg>`, that no attribute can run
 * script, style, or load anything, that the only classes are `mono` and
 * the chart parts site.css colors, that
 * paints are the site's variables rather than literal colors, and that every
 * id and `url(#…)` carries the page prefix.
 *
 * @param svg - The markup.
 * @param prefix - The id prefix it was drawn with.
 * @param context - What to print on failure.
 */
function checkSvg(svg: string, prefix: string, context: string): void {
  const stack: string[] = [];
  let roots = 0;
  for (const part of svg.split(/(<[^<>]*>)/)) {
    if (!part.startsWith("<")) {
      assert.ok(
        !part.includes("<") && !part.includes(">"),
        `${context}: stray bracket in text ${JSON.stringify(part)}`,
      );
      assert.ok(
        !/&(?!(?:[a-zA-Z]+|#[0-9]+|#x[0-9a-fA-F]+);)/.test(part),
        `${context}: bare & in ${JSON.stringify(part)}`,
      );
      if (stack.length === 0) assert.equal(part.trim(), "", `${context}: text outside the svg`);
      continue;
    }
    const end = /^<\/([^\s>]+)>$/.exec(part);
    if (end !== null) {
      assert.equal(stack.pop(), end[1], `${context}: unbalanced ${part}`);
      continue;
    }
    const tag = /^<([^\s/>]+)((?: [^\s=]+="[^"]*")*)( \/)?>$/.exec(part);
    assert.ok(tag !== null, `${context}: malformed tag ${part}`);
    const [, name = "", attrs = "", self] = tag;
    assert.match(name, SVG_ELEMENTS, `${context}: element ${name}`);
    if (stack.length === 0) {
      roots++;
      assert.equal(name, "svg", context);
    }
    for (const [, key = "", value = ""] of attrs.matchAll(/ ([^\s=]+)="([^"]*)"/g)) {
      const lower = key.toLowerCase();
      assert.ok(
        !lower.startsWith("on") &&
          !lower.includes("href") &&
          !["style", "src"].includes(lower) &&
          !lower.startsWith("data-"),
        `${context}: attribute ${key}`,
      );
      if (lower === "class")
        for (const name of value.split(" "))
          assert.match(name, CLASSES, `${context}: class ${value}`);
      if (lower === "fill" || lower === "stroke")
        assert.ok(
          value === "none" || value.startsWith("var(--") || value.startsWith(`url(#${prefix}-`),
          `${context}: literal paint ${key}="${value}"`,
        );
      assert.ok(
        !/&(?!(?:[a-zA-Z]+|#[0-9]+|#x[0-9a-fA-F]+);)/.test(value),
        `${context}: bare & in ${key}`,
      );
      if (lower === "id") assert.ok(value.startsWith(`${prefix}-`), `${context}: id ${value}`);
      for (const ref of value.matchAll(/url\s*\(([^)]*)\)?/gi))
        assert.ok(
          (ref[1] ?? "").startsWith(`#${prefix}-`) && ref[0].endsWith(")"),
          `${context}: reference ${ref[0]}`,
        );
      assert.ok(!value.includes("\\"), `${context}: escape in ${key}`);
      assert.ok(
        !/javascript:|@import|https?:/i.test(value) || lower === "xmlns",
        `${context}: ${key}="${value}"`,
      );
    }
    if (self === undefined) stack.push(name);
  }
  assert.deepEqual(stack, [], `${context}: unclosed elements`);
  assert.equal(roots, 1, `${context}: one root`);
}

/** Mutated diagram sources drawn per run: each layout takes milliseconds, so fewer than the other targets. */
const DIAGRAM_ITERATIONS = Math.max(1, Math.floor(ITERATIONS / 40));

test("diagram draws its seed corpus as clean SVG, or leaves it as code", () => {
  const seeds = corpus("diagram");
  assert.ok(seeds.length >= 10);
  let drawn = 0;
  for (const seed of seeds) {
    const one = diagram(seed, "seed");
    if (one === null) continue;
    drawn++;
    checkSvg(one.svg, "seed", JSON.stringify(seed.slice(0, 40)));
  }
  // Everything but the unsupported type and the stylesheet injection draws.
  assert.equal(drawn, seeds.length - 2);
});

test("diagram keeps mutated sources clean or leaves them as code", () => {
  const seeds = corpus("diagram");
  const rand = prng(SEED);
  for (let i = 0; i < DIAGRAM_ITERATIONS; i++) {
    const source = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      DIAGRAM_FRAGMENTS,
    );
    const drawn = diagram(source, "f");
    if (drawn !== null)
      checkSvg(drawn.svg, "f", `FUZZ_SEED=${SEED} iteration ${i}: ${JSON.stringify(source)}`);
  }
});

test("cleanSvg passes only clean markup on mutated renderer output", () => {
  // The renderer's own SVG, before cleaning: its <style>, font import,
  // classes, data-* attributes and inline style are what cleanSvg sees.
  // Every seed the site draws must come through cleanSvg from raw output.
  const svgs = corpus("diagram").flatMap((seed) => {
    let svg: string;
    try {
      svg = renderMermaidSVG(seed, { transparent: true });
    } catch {
      return [];
    }
    if (diagram(seed, "c") !== null) assert.notEqual(cleanSvg(svg, "c"), null, svg.slice(0, 200));
    return [svg];
  });
  assert.ok(svgs.length >= 10);
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const input = mutate(svgs[Math.floor(rand() * svgs.length)] ?? "", svgs, rand, SVG_FRAGMENTS);
    const out = cleanSvg(input, "c");
    if (out !== null)
      checkSvg(
        out,
        "c",
        `FUZZ_SEED=${SEED} iteration ${i}: ${JSON.stringify(input.slice(0, 2000))}`,
      );
  }
});

/** Fragments Web API page mutations splice in: headings, code spans, methods, quotes, lists, tables and HTML. */
const API_FRAGMENTS = [
  "\n",
  "\n\n",
  "## ",
  "### ",
  "#",
  "`",
  "``",
  "> ",
  "- ",
  "1. ",
  "    ",
  "|",
  " | ",
  "| --- |",
  "| Status |",
  "GET ",
  "POST ",
  "get ",
  "/api/",
  "{id}",
  " ",
  "Example request",
  "Example response",
  "Responses",
  "Status `",
  "`: ",
  "Status `200`: Done.\n\n",
  "Status `404`:",
  "200",
  "4XX",
  "default",
  "```",
  "```json\n",
  "```console\n",
  "```powershell\n",
  "```python\n",
  "```javascript\n",
  "```rust\n",
  "$ curl ",
  "Invoke-RestMethod ",
  "`\n",
  "- `",
  "  - `",
  "` (path) *",
  "` (query) *",
  "*, **required**",
  "* — ",
  "` — ",
  "Body: ",
  " No body.",
  "*",
  "**",
  "---",
  "===",
  "<",
  ">",
  "&",
  '"',
  "<section>",
  "</div>",
  "é",
  "\u0000",
];

/** Elements that never take a closing tag. */
const VOID_ELEMENTS = /^(br|hr|img|input|wbr|col|meta|link|source)$/;

/**
 * Checks a rendered Web API page against an oracle that does not use
 * api-reference.ts: the HTML nests properly, every operation section is
 * labelled by a heading on the page that carries one badge for an HTTP
 * method, every example response panel has a unique id and a caption
 * marking its status, and the visible text is the same as the page
 * rendered without the layout, apart from the badges.
 *
 * @param source - The Markdown.
 * @param context - What to print when a check fails.
 */
function checkApiPage(source: string, context: string): void {
  const laid = renderDoc(source, "api/web/fuzz", {
    blobBase: "https://example.invalid/",
    api: API,
  }).html;
  const plain = renderDoc(source, "guide/fuzz", { blobBase: "https://example.invalid/" }).html;
  assert.ok(!/<script/i.test(laid), `script element: ${context}`);

  checkNesting(laid, context);

  const ids = new Set([...laid.matchAll(/ id="([^"]*)"/g)].map((m) => m[1]));
  const sections = [
    ...laid.matchAll(
      /<section class="api-op" aria-labelledby="([^"]*)">\n<div class="heading-wrapper level-h2"><h2 id="([^"]*)" class="api-op-title"><span class="api-method api-method-([a-z]+)">([A-Z]+)<\/span> <code>/g,
    ),
  ];
  assert.equal(
    sections.length,
    (laid.match(/<section/g) ?? []).length,
    `section without its heading: ${context}`,
  );
  for (const [, labelled, id, lower, method] of sections) {
    assert.equal(labelled, id, context);
    assert.ok(ids.has(id), context);
    assert.ok((HTTP_METHODS as readonly string[]).includes(method ?? ""), context);
    assert.equal(lower, method?.toLowerCase(), context);
  }
  // Response panels: unique ids, each naming a status its caption marks.
  const panels = [
    ...laid.matchAll(
      /<div class="api-response" id="([^"]*)" data-status="([^"]*)">\n<p class="api-response-status"><span class="api-response-code"><span class="visually-hidden">Status <\/span><span class="api-status[^"]*">([^<]*)<\/span>:<\/span>/g,
    ),
  ];
  assert.equal(
    panels.length,
    (laid.match(/<div class="api-response"/g) ?? []).length,
    `panel without its caption: ${context}`,
  );
  const panelIds = panels.map((m) => m[1]);
  assert.equal(new Set(panelIds).size, panelIds.length, `duplicate panel id: ${context}`);
  for (const [, , status, shown] of panels) {
    assert.equal(status, shown, context);
    assert.match(status ?? "", /^(?:[1-5]\d\d|[1-5]XX|default)$/i, context);
  }
  assert.ok(
    !laid.includes('<div class="api-response"') || laid.includes('<div class="api-responses">'),
    `panel outside a responses card: ${context}`,
  );
  // Request panels: unique ids, each naming a language, each holding one code block.
  const requests = [
    ...laid.matchAll(
      /<div class="api-request" id="([^"]*)" data-lang="([^"]*)" data-label="([^"]*)">\n<div class="code/g,
    ),
  ];
  assert.equal(
    requests.length,
    (laid.match(/<div class="api-request"/g) ?? []).length,
    `request panel without its code block: ${context}`,
  );
  const requestIds = requests.map((m) => m[1]);
  assert.equal(new Set(requestIds).size, requestIds.length, `duplicate request id: ${context}`);
  for (const [, id, lang, label] of requests) {
    assert.ok(id?.endsWith(`-request-${lang}`), context);
    assert.ok((lang ?? "") !== "" && (label ?? "") !== "", context);
  }
  assert.ok(
    !laid.includes('<div class="api-request"') || laid.includes('<div class="api-requests">'),
    `request panel outside a requests card: ${context}`,
  );
  // Property rows: each has a head, and a folded list has its summary.
  const props = (laid.match(/<li class="api-prop[^"]*">/g) ?? []).length;
  const heads = (laid.match(/<span class="api-prop-head">/g) ?? []).length;
  assert.equal(props, heads, `property row without its head: ${context}`);
  assert.ok(
    props === 0 || laid.includes('<ul class="api-props">'),
    `property row outside a property list: ${context}`,
  );
  // A fold's summary is the whole row (head, description, count) and its
  // list follows the summary.
  const folds = (laid.match(/<details class="api-prop-nested"/g) ?? []).length;
  assert.equal(
    folds,
    (
      laid.match(
        /<details class="api-prop-nested"><summary><span class="api-prop-head">[^]*?<span class="api-prop-count">\d+ fields?<\/span><\/summary>\n<ul class="api-props">/g,
      ) ?? []
    ).length,
    `fold without its summary and list: ${context}`,
  );
  assert.equal(
    folds,
    (laid.match(/<\/summary>/g) ?? []).length,
    `summary outside a fold: ${context}`,
  );
  const badges = (laid.match(/<span class="api-method /g) ?? []).length;
  assert.equal(badges, sections.length, `badge outside an operation heading: ${context}`);

  // Same characters as the page without the layout: the badge's method
  // was part of the heading's code span there. Splitting on tags keeps
  // the text runs (even indices) and the tags before them (odd ones).
  const chars = (html: string): string => {
    const parts = html.split(/(<[^>]*>)/);
    const text = parts.filter(
      (_part, i) => i % 2 === 0 && !(parts[i - 1] ?? "").startsWith('<span class="api-method '),
    );
    return [...text.join("").replace(/\s/g, "")].sort().join("");
  };
  const methods = sections.map((m) => m[4] ?? "").join("");
  // Property rows drop the Markdown's punctuation around a parameter's
  // location (`(path)`), before `required` (`,`) and before a description
  // (`—`), and a fold adds its summary (`3 fields`); nothing else changes.
  const count = (re: RegExp): number => (laid.match(re) ?? []).length;
  const dropped =
    "()".repeat(count(/<span class="api-prop-in">/g)) +
    ",".repeat(count(/<span class="api-prop-required">/g)) +
    "—".repeat(count(/<span class="api-prop-desc">/g));
  const added = [...laid.matchAll(/<span class="api-prop-count">(\d+ fields?)<\/span>/g)]
    .map((m) => m[1])
    .join("");
  assert.equal(chars(laid + methods + dropped), chars(plain + added), `text changed: ${context}`);
}

/** Fragments Web API index mutations splice in, on top of {@link API_FRAGMENTS}: links, group headings and the Quick start. */
const INDEX_FRAGMENTS = [
  ...API_FRAGMENTS,
  "Quick start",
  "## Quick start\n\n",
  "### [",
  "[",
  "]",
  "](jobs.md)",
  "](x.md#a)",
  "[`GET /x`](x.md)",
  "(deprecated)",
  "<aside>",
  "</section>",
];

/**
 * Checks a rendered Web API index against an oracle that does not use
 * api-reference.ts: the HTML nests properly, every card and the Quick
 * start aside are labelled by their own heading, every badge names a known
 * method, and the visible text is the same as the page rendered without
 * the layout (a badge and its path spell out the code span they replace).
 *
 * @param source - The Markdown.
 * @param context - What to print when a check fails.
 */
function checkApiIndex(source: string, context: string): void {
  const laid = renderDoc(source, "api/web/README", {
    blobBase: "https://example.invalid/",
    api: API,
  }).html;
  const plain = renderDoc(source, "guide/fuzz", { blobBase: "https://example.invalid/" }).html;
  assert.ok(!/<script/i.test(laid), `script element: ${context}`);
  checkNesting(laid, context);

  const ids = new Set([...laid.matchAll(/ id="([^"]*)"/g)].map((m) => m[1]));
  // A heading whose text gives no id (an empty link) gets no self-link, so
  // no wrapper either.
  const wrapped = [
    ...laid.matchAll(
      /<section class="api-group" aria-labelledby="([^"]*)">\n(<div class="heading-wrapper level-h3">)?<h3 id="([^"]*)"><a /g,
    ),
  ];
  assert.equal(
    wrapped.length,
    (laid.match(/<section/g) ?? []).length,
    `card without its heading: ${context}`,
  );
  for (const [, , wrapper, id] of wrapped)
    assert.equal(wrapper !== undefined, id !== "", `self-link wrapper: ${context}`);
  const cards = wrapped.map(([all, labelled, , id]) => [all, labelled, id] as const);
  const asides = [
    ...laid.matchAll(
      /<aside class="api-intro-side" aria-labelledby="([^"]*)">\n<div class="heading-wrapper level-h2"><h2 id="([^"]*)">Quick start<\/h2>/g,
    ),
  ];
  assert.equal(
    asides.length,
    (laid.match(/<aside/g) ?? []).length,
    `aside without its heading: ${context}`,
  );
  assert.ok(asides.length <= 1, context);
  for (const [, labelled, id] of [...cards, ...asides]) {
    assert.equal(labelled, id, context);
    assert.ok(ids.has(id), context);
  }
  for (const [, lower, method] of laid.matchAll(
    /<span class="api-method api-method-([a-z]+)">([^<]*)<\/span>/g,
  )) {
    assert.ok((HTTP_METHODS as readonly string[]).includes(method ?? ""), context);
    assert.equal(lower, method?.toLowerCase(), context);
  }
  const chars = (html: string): string =>
    [
      ...html
        .split(/<[^>]*>/)
        .join("")
        .replace(/\s/g, ""),
    ]
      .sort()
      .join("");
  assert.equal(chars(laid), chars(plain), `text changed: ${context}`);
}

/**
 * Checks that every element in some HTML is closed, in order.
 *
 * @param html - The HTML.
 * @param context - What to print when the check fails.
 */
function checkNesting(html: string, context: string): void {
  const stack: string[] = [];
  for (const [tag, close, name] of html.matchAll(/<(\/?)([a-zA-Z][a-zA-Z0-9]*)\b[^>]*>/g)) {
    const element = (name ?? "").toLowerCase();
    if (VOID_ELEMENTS.test(element) || tag.endsWith("/>")) continue;
    if (close === "") stack.push(element);
    else assert.equal(stack.pop(), element, `misnested </${element}>: ${context}`);
  }
  assert.deepEqual(stack, [], `unclosed elements: ${context}`);
}

/** Mutated Web API pages checked per run; each renders twice, highlighting included. */
const API_ITERATIONS = Math.max(1, Math.floor(ITERATIONS / 40));

test("the Web API layout keeps its seed corpus well formed and complete", () => {
  const seeds = corpus("api_reference");
  assert.ok(seeds.length >= 10);
  for (const seed of seeds) checkApiPage(seed, JSON.stringify(seed.slice(0, 60)));
});

test("the Web API layout keeps mutated pages well formed and complete", () => {
  const seeds = corpus("api_reference");
  const rand = prng(SEED);
  for (let i = 0; i < API_ITERATIONS; i++) {
    const source = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      API_FRAGMENTS,
    );
    checkApiPage(source, `FUZZ_SEED=${SEED} iteration ${i}: ${JSON.stringify(source)}`);
  }
});

test("the Web API index layout keeps its seed corpus well formed and complete", () => {
  const seeds = corpus("api_index");
  assert.ok(seeds.length >= 5);
  for (const seed of seeds) checkApiIndex(seed, JSON.stringify(seed.slice(0, 60)));
});

test("the Web API index layout keeps mutated pages well formed and complete", () => {
  const seeds = corpus("api_index");
  const rand = prng(SEED);
  for (let i = 0; i < API_ITERATIONS; i++) {
    const source = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      INDEX_FRAGMENTS,
    );
    checkApiIndex(source, `FUZZ_SEED=${SEED} iteration ${i}: ${JSON.stringify(source)}`);
  }
});

/** Fragments path mutations splice in: separators, extensions, version prefixes and characters a URL path should not carry. */
const PATH_FRAGMENTS = [
  "/docs/v/",
  "0123abc",
  "d0be91e84e1bebc5c0794acc105b07f8cf78c807",
  "/",
  "//",
  ".",
  "..",
  "/..",
  ".html",
  "search-index.json",
  "index.html",
  "index",
  "/index",
  "index.md",
  "README.md",
  ".md",
  "/docs",
  "/docs/",
  "v/",
  "/v/main/",
  "/v/v0.2.0/",
  "main",
  "v0.2.0",
  "README",
  "download",
  "%2F",
  "?",
  "#",
  "\\",
  " ",
  "\u0000",
  "é",
];

/** The website pages the redirect fuzzing serves, as the shell lists them. */
const FUZZ_PAGES = [
  "/",
  "/download",
  "/developers",
  "/principles",
  "/privacy",
  "/security",
  "/sitemap",
];

/** The origin the render addresses are fuzzed against. */
const FUZZ_ORIGIN = "https://bookclerk.app";

/** Docs versions the redirect fuzzing serves, the default first. */
const FUZZ_VERSIONS = [
  { ref: "v0.2.0", label: "v0.2.0 (latest)", base: "/docs/" },
  { ref: "main", label: "Development (main)", base: "/docs/v/main/" },
];

/**
 * Where a website path should move, computed independently of worker.ts by
 * spelling out every alternate form of every page: `/index.html` for the
 * home page, and the slash and `.html` forms of each other page.
 *
 * @param path - The request path.
 * @param pages - The website's pages.
 * @returns The page the path moves to, or null.
 */
function oracleSiteLocation(path: string, pages: readonly string[]): string | null {
  for (const page of pages) {
    const spellings = page === "/" ? ["/index.html"] : [`${page}/`, `${page}.html`];
    if (spellings.includes(path)) return page;
  }
  return null;
}

/** Published commits the snapshot fuzzing lists; two share their first seven digits, and the eighth. */
const FUZZ_COMMITS = [
  "0123456789abcdef0123456789abcdef01234567",
  "0123456701234567012345670123456701234567",
  "abcdef0abcdef0abcdef0abcdef0abcdef0abcde",
];

/**
 * Checks which published commit a docs path's `<ref>` finds against a plain
 * reading of the rule: the only listed id it is the start of.
 *
 * @param path - The request path.
 * @param context - What to print on a failure.
 */
function checkPublishedCommit(path: string, context: string): void {
  const ref = path.split("/")[3] ?? "";
  const list = `${FUZZ_COMMITS.join("\n")}\n`;
  // The ref as given, and each start of a listed id as long as it is.
  for (const name of [ref, ...FUZZ_COMMITS.map((c) => c.slice(0, ref.length))]) {
    const starts = FUZZ_COMMITS.filter((c) => c.slice(0, name.length) === name);
    const want = name.length >= 7 && starts.length === 1 ? starts[0] : null;
    assert.equal(publishedCommit(list, name), want, `${context}: ${name}`);
  }
}

/**
 * Checks one path against both redirect parsers: the website's against its
 * oracle, the docs' for canonical, same-origin, single-hop targets and keys
 * that cannot leave the docs tree.
 *
 * @param path - The request path.
 * @param context - What to print on a failure.
 */
function checkRedirects(path: string, context: string): void {
  const site = sitePageLocation(path, FUZZ_PAGES);
  assert.equal(site, oracleSiteLocation(path, FUZZ_PAGES), context);
  assert.notEqual(site, path, context);
  if (path !== "/docs" && !path.startsWith("/docs/")) return;
  checkPublishedCommit(path, context);
  const target = docsTarget(path, FUZZ_VERSIONS);
  if (target.kind === "redirect") {
    const { location } = target;
    assert.ok(location === "/docs" || location.startsWith("/docs/"), `${context}: ${location}`);
    assert.ok(
      !location.endsWith("/") && !location.includes("//") && !/[?#\\\s]/.test(location),
      `${context}: ${location}`,
    );
    assert.notEqual(location, path, context);
    assert.notEqual(
      docsTarget(location, FUZZ_VERSIONS).kind,
      "redirect",
      `${context}: ${location} redirects again`,
    );
    return;
  }
  // The version a `/docs/v/<name>/` path may name, worked out without
  // docsTarget: one the site was built with, else any commit id.
  const named = path.startsWith("/docs/v/") ? (path.split("/")[3] ?? "") : null;
  const listed = FUZZ_VERSIONS.find((v) => v.ref === named);
  if (target.kind === "missing") {
    // A path made of plain segments under a commit id always names something.
    const rest = named === null ? null : path.slice(`/docs/v/${named}`.length);
    if (named !== null && rest !== null && listed === undefined && /^[0-9a-f]{7,40}$/.test(named))
      assert.doesNotMatch(rest, /^(?:\/[A-Za-z0-9_-][A-Za-z0-9._-]*)*\/?$/, context);
    return;
  }
  const { version } = target;
  if (FUZZ_VERSIONS.includes(version)) {
    // Only the default version is served without a prefix.
    assert.equal(version, named === null ? FUZZ_VERSIONS[0] : listed, context);
  } else {
    // A snapshot: the commit id the path names, served under that id.
    assert.equal(version.ref, named, context);
    assert.equal(listed, undefined, context);
    assert.match(version.ref, /^[0-9a-f]{7,40}$/, context);
    assert.equal(version.base, `/docs/v/${version.ref}/`, context);
  }
  assert.ok(path === version.base.slice(0, -1) || path.startsWith(version.base), context);
  // The render request for the page keeps its path and format, whatever the
  // commit and deploy it is addressed by.
  for (const format of target.kind === "search" ? [null] : (["html", "md"] as const)) {
    const address = new URL(renderAddress(FUZZ_ORIGIN, path, format, version.ref, "0f"));
    assert.equal(address.origin, FUZZ_ORIGIN, context);
    assert.equal(address.pathname, path, context);
    assert.equal(renderFormat(address), format, context);
    assert.deepEqual(docsTarget(address.pathname, FUZZ_VERSIONS), target, context);
  }
  if (target.kind === "search") {
    // Only the index's own name at a version's root.
    assert.equal(path, `${target.version.base}${SEARCH_INDEX}`, context);
  } else {
    for (const key of target.keys) {
      for (const segment of key.split("/")) {
        assert.ok(
          !segment.startsWith(".") && /^[A-Za-z0-9._-]*$/.test(segment),
          `${context}: key ${key}`,
        );
      }
    }
  }
}

test("the site and docs redirects keep their seed corpus canonical", () => {
  const seeds = corpus("site_redirects");
  assert.ok(seeds.length >= 10);
  for (const seed of seeds) checkRedirects(seed, JSON.stringify(seed));
});

test("the site and docs redirects keep mutated paths canonical", () => {
  const seeds = corpus("site_redirects");
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const path = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      PATH_FRAGMENTS,
    );
    checkRedirects(path, `FUZZ_SEED=${SEED} iteration ${i}: ${JSON.stringify(path)}`);
  }
});

/** The origin the IndexNow readers are fuzzed against. */
const INDEXNOW_ORIGIN = "https://bookclerk.app";

/** Fragments sitemap mutations splice in: its tags, entities, dates and other URLs. */
const SITEMAP_FRAGMENTS = [
  "<url>",
  "</url>",
  "<sitemap>",
  "</sitemap>",
  "<loc>",
  "</loc>",
  "<lastmod>",
  "</lastmod>",
  "<urlset>",
  "<sitemapindex>",
  "&amp;",
  "&lt;",
  "&#39;",
  "&nbsp;",
  "&",
  ";",
  "https://bookclerk.app/",
  "https://example.com/",
  "http://bookclerk.app/",
  "?q=1",
  "#x",
  "2026-10-29",
  "2026-02-30",
  " ",
  "\n",
  "\u00a0",
  "\u3000",
  "<",
  ">",
  "/",
];

/** Fragments snapshot mutations splice in: its keys, values and JSON syntax. */
const SNAPSHOT_FRAGMENTS = [
  '"version"',
  '"urls"',
  '"fp"',
  '"sent"',
  '"https://bookclerk.app/x"',
  '"https://example.com/"',
  '"2026-10-29"',
  '"2026-02-30"',
  '"__proto__"',
  "1",
  "2",
  "null",
  "[]",
  "{}",
  ",",
  ":",
  "{",
  "}",
  '"',
  '""',
];

/**
 * Tells whether a character is JavaScript's `\s`, listed by hand.
 *
 * @param ch - One UTF-16 code unit.
 * @returns True for white space and line terminators.
 */
function oracleSpace(ch: string): boolean {
  return (
    "\t\n\v\f\r \u00a0\u1680\u2028\u2029\u202f\u205f\u3000\ufeff".includes(ch) ||
    (ch >= "\u2000" && ch <= "\u200a")
  );
}

/**
 * Decodes the five entities escapeHtml writes, scanning by hand.
 *
 * @param text - Element text.
 * @returns The text, or null when an `&` starts anything else.
 */
function oracleEntities(text: string): string | null {
  const names: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', "#39": "'" };
  let out = "";
  let at = 0;
  while (at < text.length) {
    const amp = text.indexOf("&", at);
    if (amp === -1) return out + text.slice(at);
    const semi = text.indexOf(";", amp);
    if (semi === -1) return null;
    const value = names[text.slice(amp + 1, semi)];
    if (value === undefined || !Object.hasOwn(names, text.slice(amp + 1, semi))) return null;
    out += text.slice(at, amp) + value;
    at = semi + 1;
  }
  return out;
}

/**
 * Checks a URL the way the readers must, written apart from indexnow.ts.
 *
 * @param text - The candidate.
 * @returns True for a URL on INDEXNOW_ORIGIN in normal form with no query,
 *   fragment or credentials.
 */
function oracleSiteUrl(text: string): boolean {
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return false;
  }
  return (
    url.href === text &&
    url.protocol === "https:" &&
    url.host === "bookclerk.app" &&
    !text.includes("?") &&
    !text.includes("#") &&
    !text.includes("@")
  );
}

/**
 * Checks a date with the last-updated oracle.
 *
 * @param value - The candidate.
 * @returns The date, or null.
 */
function oracleDate(value: unknown): string | null {
  return oraclePageDate(JSON.stringify({ version: 1, pages: { d: value } }), "d");
}

/**
 * Reads a sitemap by scanning it by hand: the entries the reader must
 * return, or null when it must refuse the document.
 *
 * @param xml - The document.
 * @returns The expected result.
 */
function oracleSitemap(
  xml: string,
): { kind: string; entries: { url: string; lastmod: string | null }[] } | null {
  if (xml.length > MAX_DOCUMENT_BYTES) return null;
  const index = xml.includes("<sitemapindex");
  if (index === xml.includes("<urlset")) return null;
  const want = index ? "sitemap" : "url";
  const entries: { url: string; lastmod: string | null }[] = [];
  /** Skips white space from `at`. */
  const skip = (at: number): number => {
    let i = at;
    while (i < xml.length && oracleSpace(xml[i] ?? "")) i++;
    return i;
  };
  /** Reads `<tag>text</tag>` at `at`: the text and the end, or null. */
  const element = (at: number, tag: string): { text: string; end: number } | null => {
    if (!xml.startsWith(`<${tag}>`, at)) return null;
    const from = at + tag.length + 2;
    const lt = xml.indexOf("<", from);
    if (lt === -1 || !xml.startsWith(`</${tag}>`, lt)) return null;
    return { text: xml.slice(from, lt), end: lt + tag.length + 3 };
  };
  let at = 0;
  while (at < xml.length) {
    const name = xml.startsWith("<url>", at)
      ? "url"
      : xml.startsWith("<sitemap>", at)
        ? "sitemap"
        : "";
    if (name === "") {
      at++;
      continue;
    }
    const loc = element(skip(at + name.length + 2), "loc");
    if (loc === null) {
      at++;
      continue;
    }
    const afterLoc = skip(loc.end);
    const lastmod = element(afterLoc, "lastmod");
    let end = -1;
    let date: string | undefined;
    if (lastmod !== null && xml.startsWith(`</${name}>`, skip(lastmod.end))) {
      end = skip(lastmod.end) + name.length + 3;
      date = lastmod.text;
    } else if (xml.startsWith(`</${name}>`, afterLoc)) {
      end = afterLoc + name.length + 3;
    }
    if (end === -1) {
      at++;
      continue;
    }
    if (entries.length >= MAX_SITEMAP_ENTRIES) break;
    if (name !== want) return null;
    const decoded = oracleEntities(loc.text);
    if (decoded !== null && oracleSiteUrl(decoded))
      entries.push({ url: decoded, lastmod: date === undefined ? null : oracleDate(date) });
    at = end;
  }
  return { kind: index ? "index" : "urlset", entries };
}

/**
 * Checks one readSitemap run against the oracle.
 *
 * @param xml - The document.
 * @param context - What to print on failure.
 */
function checkSitemap(xml: string, context: string): void {
  assert.deepEqual(
    readSitemap(xml, INDEXNOW_ORIGIN),
    oracleSitemap(xml),
    `${context}: ${JSON.stringify(xml)}`,
  );
}

test("readSitemap agrees with the oracle on its seed corpus", () => {
  const seeds = corpus("indexnow_sitemap");
  assert.ok(seeds.length >= 10);
  let read = 0;
  for (const seed of seeds) {
    checkSitemap(seed, "seed");
    read += readSitemap(seed, INDEXNOW_ORIGIN)?.entries.length ?? 0;
  }
  assert.ok(read >= 10, "the seeds hold entries");
});

test("readSitemap agrees with the oracle on mutated inputs", () => {
  const seeds = corpus("indexnow_sitemap");
  const rand = prng(SEED ^ 0x1d);
  for (let i = 0; i < ITERATIONS; i++) {
    const xml = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      SITEMAP_FRAGMENTS,
    );
    checkSitemap(xml, `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});

/**
 * Reads a snapshot apart from indexnow.ts: the entries the reader must keep,
 * or null when it must refuse the document.
 *
 * @param json - The document.
 * @returns URL → entry, as plain pairs.
 */
function oracleSnapshot(json: string): [string, { fp: string; sent: string }][] | null {
  if (json.length > MAX_DOCUMENT_BYTES) return null;
  let document: unknown;
  try {
    document = JSON.parse(json);
  } catch {
    return null;
  }
  const isObject = (v: unknown): v is object =>
    typeof v === "object" && v !== null && !(v instanceof Array);
  if (!isObject(document)) return null;
  const version = Object.getOwnPropertyDescriptor(document, "version")?.value;
  const urls = Object.getOwnPropertyDescriptor(document, "urls")?.value;
  if (version !== 1 || !isObject(urls)) return null;
  const out: [string, { fp: string; sent: string }][] = [];
  for (const name of Object.getOwnPropertyNames(urls)) {
    const value: unknown = Object.getOwnPropertyDescriptor(urls, name)?.value;
    if (!oracleSiteUrl(name) || !isObject(value)) continue;
    const fp: unknown = Object.getOwnPropertyDescriptor(value, "fp")?.value;
    const sent = oracleDate(Object.getOwnPropertyDescriptor(value, "sent")?.value);
    if (typeof fp !== "string" || fp.length === 0 || fp.length > 128 || sent === null) continue;
    out.push([name, { fp, sent }]);
  }
  return out;
}

/**
 * Checks one readSnapshot run against the oracle.
 *
 * @param json - The document.
 * @param context - What to print on failure.
 */
function checkSnapshot(json: string, context: string): void {
  const got = readSnapshot(json, INDEXNOW_ORIGIN);
  assert.deepEqual(
    got === null ? null : [...got],
    oracleSnapshot(json),
    `${context}: ${JSON.stringify(json)}`,
  );
}

test("readSnapshot agrees with the oracle on its seed corpus", () => {
  const seeds = corpus("indexnow_snapshot");
  assert.ok(seeds.length >= 8);
  let kept = 0;
  for (const seed of seeds) {
    checkSnapshot(seed, "seed");
    kept += readSnapshot(seed, INDEXNOW_ORIGIN)?.size ?? 0;
  }
  assert.ok(kept >= 5, "the seeds hold entries");
});

test("readSnapshot agrees with the oracle on mutated inputs", () => {
  const seeds = corpus("indexnow_snapshot");
  const rand = prng(SEED ^ 0x5a);
  for (let i = 0; i < ITERATIONS; i++) {
    const json = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      SNAPSHOT_FRAGMENTS,
    );
    checkSnapshot(json, `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});

/** Fragments artifact-listing mutations splice in: its keys, values near the accepted ones and JSON syntax. */
const ARTIFACT_FRAGMENTS = [
  '"artifacts"',
  '"name"',
  '"expired"',
  '"workflow_run"',
  '"id"',
  '"head_branch"',
  '"indexnow-snapshot"',
  '"main"',
  '"__proto__"',
  "false",
  "true",
  "null",
  "0",
  "-1",
  "1.5",
  "1e3",
  "9007199254740993",
  "[]",
  "{}",
  ",",
  ":",
];

/**
 * Picks the snapshot run apart from indexnow.ts, walking own properties
 * through their descriptors.
 *
 * @param json - The listing.
 * @param branch - The branch the run must be on.
 * @returns The run id as decimal digits, or null.
 */
function oracleSnapshotRun(json: string, branch: string): string | null {
  if (json.length > MAX_DOCUMENT_BYTES) return null;
  let document: unknown;
  try {
    document = JSON.parse(json);
  } catch {
    return null;
  }
  const isObject = (v: unknown): v is object =>
    typeof v === "object" && v !== null && !(v instanceof Array);
  const own = (v: object, key: string): unknown => Object.getOwnPropertyDescriptor(v, key)?.value;
  if (!isObject(document)) return null;
  const artifacts = own(document, "artifacts");
  if (!(artifacts instanceof Array)) return null;
  for (let i = 0; i < artifacts.length; i++) {
    const artifact: unknown = artifacts[i];
    if (!isObject(artifact)) continue;
    if (own(artifact, "name") !== "indexnow-snapshot" || own(artifact, "expired") !== false)
      continue;
    const run = own(artifact, "workflow_run");
    if (!isObject(run) || own(run, "head_branch") !== branch) continue;
    const id = own(run, "id");
    if (typeof id !== "number" || id % 1 !== 0 || id < 1 || id > 9007199254740991) continue;
    return id.toFixed(0);
  }
  return null;
}

/**
 * Checks one previousSnapshotRun call against the oracle, on two branches.
 *
 * @param json - The listing.
 * @param context - What to print on failure.
 */
function checkSnapshotRun(json: string, context: string): void {
  for (const branch of ["main", "feature"]) {
    const got = previousSnapshotRun(json, branch);
    assert.equal(
      got,
      oracleSnapshotRun(json, branch),
      `${context} (${branch}): ${JSON.stringify(json)}`,
    );
    if (got !== null) assert.match(got, /^[1-9][0-9]*$/);
  }
}

test("previousSnapshotRun agrees with the oracle on its seed corpus", () => {
  const seeds = corpus("indexnow_artifacts");
  assert.ok(seeds.length >= 10);
  const picked = seeds.map((seed) => {
    checkSnapshotRun(seed, "seed");
    return previousSnapshotRun(seed, "main");
  });
  assert.deepEqual(picked, ["44382403592", null, "8", "7", null, "12", "5", null, null, null]);
});

test("previousSnapshotRun agrees with the oracle on mutated inputs", () => {
  const seeds = corpus("indexnow_artifacts");
  const rand = prng(SEED ^ 0xa7);
  for (let i = 0; i < ITERATIONS; i++) {
    const json = mutate(
      seeds[Math.floor(rand() * seeds.length)] ?? "",
      seeds,
      rand,
      ARTIFACT_FRAGMENTS,
    );
    checkSnapshotRun(json, `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});
