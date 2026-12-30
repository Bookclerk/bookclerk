import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { acceptedLanguages } from "../src/alerts.ts";
import { countedLanguage, countVisitor, pruneTotals, TOTALS_DAYS } from "../src/visitor-totals.ts";
import { createD1 } from "../test-support/d1.ts";

/** 2026-12-30T12:00:00Z. */
const NOW = 1_798_632_000;

/**
 * Every stored total.
 *
 * @param db - Database.
 * @returns Rows as `day kind value count`, sorted.
 */
async function totals(db: D1Database): Promise<string[]> {
  const { results } = await db.prepare("SELECT * FROM visitor_totals").all();
  return results.map((r) => `${r.day} ${r.kind} ${r.value} ${r.count}`).sort();
}

describe("visitor totals", () => {
  it("counts the first language as the translation it would read", () => {
    const cases: Array<[string | null, string]> = [
      ["de-AT,de;q=0.9,en;q=0.8", "de"],
      ["en;q=0.5,uk-UA", "uk"],
      ["pt-BR", "pt-BR"],
      ["pt", "pt-BR"],
      ["pt-PT", "pt-PT"],
      ["pt-AO", "pt-PT"],
      ["zh-CN", "zh-Hans"],
      ["zh", "zh-Hans"],
      ["zh-TW", "zh-Hant"],
      ["zh-Hant-HK", "zh-Hant"],
      ["fil-PH", "fil"],
      // Nothing a sender chose survives: unknown, private and odd tags.
      ["qqz", "und"],
      ["und", "und"],
      ["und-BR", "und"],
      ["en-x-jane-doe", "en"],
      ["x-jane-doe", "und"],
      ["janedoe", "und"],
      ["*", "und"],
      ["", "und"],
      [null, "und"],
    ];
    for (const [header, want] of cases)
      assert.equal(countedLanguage(acceptedLanguages(header)), want, String(header));
  });

  it("adds up each UTC day apart, with country and language in separate rows", async () => {
    const db = createD1();
    await countVisitor(db, { country: "BR", languages: ["pt-BR", "en"], now: NOW });
    await countVisitor(db, { country: "BR", languages: ["en-US"], now: NOW });
    await countVisitor(db, { country: null, languages: [], now: NOW + 86400 });
    assert.deepEqual(await totals(db), [
      "2026-12-30 country BR 2",
      "2026-12-30 language en 1",
      "2026-12-30 language pt-BR 1",
      "2026-12-31 country XX 1",
      "2026-12-31 language und 1",
    ]);
  });

  it("deletes totals past their retention", async () => {
    const db = createD1();
    const old = NOW - TOTALS_DAYS * 86400;
    await countVisitor(db, { country: "DE", languages: ["de"], now: old - 86400 });
    await countVisitor(db, { country: "FR", languages: ["fr"], now: old });
    await pruneTotals(db, NOW);
    assert.deepEqual(
      (await totals(db)).map((r) => r.slice(11)),
      ["country FR 1", "language fr 1"],
    );
  });

  it("never rejects when the database fails", async () => {
    const db = {
      prepare: () => {
        throw new Error("no such table");
      },
    } as unknown as D1Database;
    await countVisitor(db, { country: "DE", languages: ["de"], now: NOW });
  });
});
