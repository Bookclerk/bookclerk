// Open Library dump lines: seed corpus replay and seeded mutation fuzzing.
//
// The monthly dump is bytes the catalog did not produce, so parseDumpLine is
// an untrusted-input boundary (fuzzing ADR decision 6). Every line must
// yield a record or a skip reason without throwing, and every record is
// checked against an independent reading: the id matches the line's key,
// strings and lists stay inside their caps, every identifier is valid
// and already in its one normalized spelling, and a description keeps the
// raw text's characters (spacing and control characters aside) and is
// dropped rather than cut. changedSince reads the same line's date before
// it is parsed; its oracle splits the line and compares the numbers.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { normalize } from "./identifiers.ts";
import { editionData } from "./records.ts";
import {
  changedSince,
  MAX_DESCRIPTION,
  MAX_ITEMS,
  MAX_TEXT,
  parseDumpLine,
  type DumpRecord,
} from "./ol-dump.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "\t",
  '"',
  "{",
  "}",
  "[",
  "]",
  ",",
  '"isbn_13": ["9780306406157"]',
  '"isbn_10": ["0306406152", "bad"]',
  '"works": [{"key": "/works/OL1W"}]',
  '"authors": [{"key": "/authors/OL2A"}, {"author": {"key": "/authors/OL3A"}}]',
  '"physical_format": "Audio CD"',
  '"physical_format": "Mass Market Paperback"',
  '"physical_format": "Library Binding"',
  '"physical_format": "Paperback / Hardcover"',
  '"series": ["Discworld ;", "12"]',
  '"alternate_names": ["Mark Twain", 7]',
  '"number_of_pages": -1',
  '"description": {"type": "/type/text", "value": "A\\r\\n\\u0007B"}',
  '"description": "  "',
  `"description": "${"y".repeat(9000)}"`,
  '"title": null',
  "/type/edition",
  "/type/redirect",
  "/books/OL0M",
  "\ud800",
  "x".repeat(3000),
];

/** Complete binding labels accepted after case, whitespace and hyphen folding. */
const BINDINGS = new Map([
  ...[
    "paperback",
    "mass market paperback",
    "trade paperback",
    "perfect paperback",
    "soft cover",
    "softcover",
    "soft back",
    "softback",
  ].map((s) => [s, "paperback"] as const),
  ...["hard cover", "hardcover", "hard back", "hardback"].map((s) => [s, "hardcover"] as const),
  ...[
    "library bound",
    "library binding",
    "school & library bound",
    "school & library binding",
    "school and library bound",
    "school and library binding",
    "prebound",
    "pre bound",
  ].map((s) => [s, "library"] as const),
]);

/**
 * Checks one parse against the independent reading.
 *
 * @param line - Input line.
 * @param label - Name for failure messages.
 */
function check(line: string, label: string): void {
  const result = parseDumpLine(line);
  if (!result.ok) return;
  const record: DumpRecord = result.record;
  const key = line.split("\t")[1] ?? "";
  assert.equal(key.slice(key.lastIndexOf("/") + 1), record.olid, `${label}: id matches the key`);
  const letter = { "/books/": "M", "/works/": "W", "/authors/": "A" }[
    key.slice(0, key.lastIndexOf("/") + 1)
  ];
  assert.equal(record.olid.slice(-1), letter, `${label}: id letter matches its path`);
  const texts: string[] = [];
  const lists: (readonly unknown[])[] = [];
  switch (record.type) {
    case "edition": {
      const binding = BINDINGS.get(
        record.physicalFormat
          ?.toLowerCase()
          .split(/[-\s]+/)
          .join(" ") ?? "",
      );
      const data = editionData(record, undefined, []);
      assert.equal(data.binding, binding, label);
      if (binding) assert.equal(data.media, "print", label);
      texts.push(
        record.title,
        ...record.publishers,
        ...record.series,
        record.subtitle ?? "",
        record.publishDate ?? "",
        record.physicalFormat ?? "",
      );
      lists.push(
        record.publishers,
        record.works,
        record.authors,
        record.series,
        record.languages,
        record.covers,
        record.identifiers,
      );
      for (const id of record.identifiers) {
        assert.deepEqual(
          normalize(id.scheme, id.value),
          id,
          `${label}: ${id.scheme} ${id.value} is normalized`,
        );
      }
      assert.deepEqual(
        record.identifiers[0],
        { scheme: "olid", value: record.olid },
        `${label}: own id first`,
      );
      for (const w of record.works) assert.match(w, /^OL[1-9]\d*W$/, label);
      for (const a of record.authors) assert.match(a, /^OL[1-9]\d*A$/, label);
      if (record.pages !== undefined)
        assert.ok(Number.isInteger(record.pages) && record.pages > 0, label);
      break;
    }
    case "work":
      texts.push(record.title, ...record.subjects);
      lists.push(record.authors, record.subjects);
      if (record.coverId !== undefined) {
        assert.ok(
          Number.isInteger(record.coverId) && record.coverId > 0 && record.coverId <= 2147483647,
          label,
        );
      }
      break;
    case "author":
      texts.push(record.name, ...record.alternateNames);
      lists.push(record.alternateNames);
      break;
    case "redirect":
      assert.notEqual(record.target, record.olid, label);
      assert.equal(
        record.target.slice(-1),
        record.olid.slice(-1),
        `${label}: redirect keeps the kind`,
      );
      break;
    case "delete":
      break;
  }
  if (record.type === "edition" || record.type === "work") checkDescription(line, record, label);
  for (const t of texts) {
    assert.ok(t.length <= MAX_TEXT, `${label}: text within cap`);
    assert.equal(t, t.trim(), `${label}: text trimmed`);
    const lastCode = t.charCodeAt(t.length - 1);
    assert.ok(
      !(lastCode >= 0xd800 && lastCode <= 0xdbff) || t.length < MAX_TEXT,
      `${label}: no cut surrogate`,
    );
  }
  for (const l of lists) {
    assert.ok(l.length <= MAX_ITEMS, `${label}: list within cap`);
    assert.equal(
      new Set(l.map((v) => JSON.stringify(v))).size,
      l.length,
      `${label}: no duplicates`,
    );
  }
}

/**
 * Its characters other than whitespace and control characters.
 *
 * @param s - Text.
 * @returns What is left.
 */
function squash(s: string): string {
  return s.replace(/[\s\u0000-\u001f\u007f]/g, "");
}

/**
 * Checks a record's description against the raw one in the line's JSON.
 *
 * @param line - Input line.
 * @param record - What the parser made of it.
 * @param label - Name for failure messages.
 */
function checkDescription(
  line: string,
  record: { readonly description?: string },
  label: string,
): void {
  const json = JSON.parse(line.split("\t")[4] ?? "") as { description?: unknown };
  const d = json.description;
  const raw =
    typeof d === "object" && d !== null && !Array.isArray(d) ? (d as { value?: unknown }).value : d;
  if (record.description === undefined) {
    if (typeof raw === "string")
      assert.ok(
        squash(raw) === "" || raw.length > MAX_DESCRIPTION,
        `${label}: kept unless empty or long`,
      );
    return;
  }
  const kept = record.description;
  assert.equal(typeof raw, "string", label);
  assert.equal(squash(kept), squash(raw as string), `${label}: description keeps its text`);
  assert.ok(kept.length <= MAX_DESCRIPTION, `${label}: description within cap`);
  assert.equal(kept, kept.trim(), `${label}: description trimmed`);
  assert.ok(!/[\u0000-\u0008\u000b-\u001f\u007f]|\n\n\n/.test(kept), `${label}: plain lines`);
}

/** Days a line's date is compared with: before, among and after the corpus's. */
const DAYS = ["0000-01-01", "2010-04-13", "2026-12-15", "9999-12-31"];

/** The digits. */
const DIGITS = "0123456789";

/** What the mutator splices into a date. */
const DATE_PARTS = [
  "\t",
  "\t\t",
  "T",
  ":",
  ".",
  "-",
  "0",
  "9",
  " ",
  "Z",
  "2026-12-15",
  "2026-02-30T",
  "T99:99",
  "T23:59:59.5",
  "\n",
  "\u0661",
];

/**
 * Whether a text has only some characters, and at least one.
 *
 * @param text - The text.
 * @param allowed - The characters.
 * @returns True when it does.
 */
function only(text: string, allowed: string): boolean {
  return text !== "" && Array.from(text).every((c) => allowed.includes(c));
}

/**
 * Whether a year, month and day are one of the calendar's.
 *
 * @param parts - The three numbers.
 * @returns True when they are.
 */
function realDay([year = 0, month = 0, day = 0]: readonly number[]): boolean {
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1] ?? 0;
  return day >= 1 && day <= days;
}

/**
 * Whether a text is a time of day: hours and minutes, then perhaps seconds
 * and a fraction of one.
 *
 * @param text - The text.
 * @returns True when it is.
 */
function isClock(text: string): boolean {
  const [clock = "", fraction, ...more] = text.split(".");
  const parts = clock.split(":");
  return (
    more.length === 0 &&
    (parts.length === 3 || (parts.length === 2 && fraction === undefined)) &&
    (fraction === undefined || only(fraction, DIGITS)) &&
    parts.every((p, i) => p.length === 2 && only(p, DIGITS) && Number(p) < (i === 0 ? 24 : 60))
  );
}

/**
 * Checks what a line's date says against an independent reading: a line is
 * passed over only when its fourth field is a real date before the day, with
 * or without a time of day.
 *
 * @param line - Input line.
 * @param label - Name for failure messages.
 */
function checkDate(line: string, label: string): void {
  const [date = "", ...time] = (line.split("\t")[3] ?? "").split("T");
  const parts = date.split("-");
  const dated =
    parts.map((part) => part.length).join() === "4,2,2" &&
    parts.every((part) => only(part, DIGITS)) &&
    realDay(parts.map(Number)) &&
    (time.length === 0 || (time.length === 1 && isClock(time[0] ?? "")));
  for (const day of DAYS) {
    const before = Number(parts.join("")) < Number(day.replaceAll("-", ""));
    assert.equal(changedSince(line, day), !(dated && before), `${label}: changed since ${day}`);
  }
}

describe("changedSince fuzz", () => {
  it("replays the seed corpus", () => {
    let passedOver = 0;
    for (const [name, text] of seeds("ol_dump")) {
      checkDate(text, name);
      if (!changedSince(text, "9999-12-31")) passedOver++;
    }
    assert.ok(passedOver > 0, "some seeds have a date");
  });

  it("counts a line whose date is none as changed", () => {
    const line = (date: string): string => `/type/work\t/works/OL1W\t1\t${date}\t{}`;
    for (const date of ["2026-02-28T10:00:00.123456", "2024-02-29", "2026-02-28T23:59"]) {
      assert.equal(changedSince(line(date), "2026-12-01"), false, date);
      checkDate(line(date), date);
    }
    for (const date of ["2026-02-29", "2026-13-01", "2026-02-28T24:00:00", "2026-02-28T10:60"]) {
      assert.equal(changedSince(line(date), "2026-12-01"), true, date);
      checkDate(line(date), date);
    }
  });

  it("survives seeded mutations of the line and of its date", () => {
    const corpus = seeds("ol_dump");
    for (let s = 1; s <= 3000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      checkDate(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
      const fields = text.split("\t");
      fields[3] = mutate(rand, fields[3] ?? "", DATE_PARTS);
      checkDate(fields.join("\t"), `${name} date seed ${s}`);
    }
  });
});

describe("parseDumpLine fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("ol_dump")) {
      const result = parseDumpLine(text);
      assert.ok(result.ok, `${name} parses`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("ol_dump");
    for (let s = 1; s <= 3000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
