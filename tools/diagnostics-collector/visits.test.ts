// Daily totals of visits (visits.ts): what is counted, the per-site daily
// limit, retention, the private entrypoint and the Visits page's figures.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { all } from "./dashboard/db.ts";
import { visitsPage } from "./dashboard/pages.ts";
import { DemoRuns } from "./demo-runs.ts";
import type { Env } from "./env.ts";
import { createD1 } from "./test-support/d1.ts";
import {
  countedLanguage,
  pruneVisits,
  recordVisit,
  VISIT_DAILY_LIMITS,
  VISIT_RETENTION_DAYS,
  visitStats,
  type Visit,
} from "./visits.ts";
import worker from "./worker.ts";

const DAY_MS = 86_400_000;
/** 2026-12-30 12:00 UTC. */
const NOW = Date.UTC(2026, 11, 30, 12);

/**
 * A visit.
 *
 * @param country - Country code.
 * @param language - Language code.
 * @param site - The site.
 * @returns The visit.
 */
const visit = (country: string, language: string, site: Visit["site"] = "website"): Visit => ({
  site,
  country,
  language,
});

/**
 * Every stored total.
 *
 * @param db - Database.
 * @returns Rows as `day site kind value count`, sorted.
 */
async function totals(db: D1Database): Promise<string[]> {
  const rows = await all(db, "SELECT day, site, kind, value, count FROM visits");
  return rows.map((r) => `${r.day} ${r.site} ${r.kind} ${r.value} ${r.count}`).sort();
}

/**
 * The private entrypoint over a database.
 *
 * @param env - Its bindings.
 * @returns The entrypoint.
 */
const entrypoint = (env: Partial<Env>): DemoRuns =>
  new DemoRuns(
    { waitUntil: () => {}, passThroughOnException: () => {} } as unknown as ExecutionContext,
    env as Env,
  );

describe("visit totals", () => {
  it("counts the first language as the translation it would read", () => {
    const cases: Array<[unknown, string]> = [
      ["de-AT", "de"],
      ["UK-ua", "uk"],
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
      ["UND-BR", "und"],
      ["en-x-jane-doe", "en"],
      ["x-jane-doe", "und"],
      ["janedoe", "und"],
      ["*", "und"],
      ["", "und"],
      [null, "und"],
      [7, "und"],
    ];
    for (const [tag, want] of cases) assert.equal(countedLanguage(tag), want, String(tag));
  });

  it("adds up each UTC day and site apart, with country and language in separate rows", async () => {
    const db = createD1();
    assert.equal(await recordVisit(db, visit("BR", "pt-BR"), NOW), true);
    assert.equal(await recordVisit(db, visit("BR", "en"), NOW), true);
    assert.equal(await recordVisit(db, visit("DE", "en", "demo"), NOW), true);
    assert.equal(await recordVisit(db, visit("XX", "und"), NOW + DAY_MS), true);
    assert.deepEqual(await totals(db), [
      "2026-12-30 demo country DE 1",
      "2026-12-30 demo language en 1",
      "2026-12-30 website country BR 2",
      "2026-12-30 website language en 1",
      "2026-12-30 website language pt-BR 1",
      "2026-12-31 website country XX 1",
      "2026-12-31 website language und 1",
    ]);
  });

  it("stops at a site's daily limit without holding up the next day or another site", async () => {
    const db = createD1();
    const limit = VISIT_DAILY_LIMITS.reports;
    await recordVisit(db, visit("DE", "de", "reports"), NOW);
    await db
      .prepare("UPDATE visits SET count = ?")
      .bind(limit - 1)
      .run();
    assert.equal(await recordVisit(db, visit("FR", "fr", "reports"), NOW), true);
    // Refused by the database, then by the isolate's memory of that.
    assert.equal(await recordVisit(db, visit("FR", "fr", "reports"), NOW), false);
    assert.equal(await recordVisit(db, visit("FR", "fr", "reports"), NOW), false);
    assert.deepEqual(await totals(db), [
      `2026-12-30 reports country DE ${limit - 1}`,
      "2026-12-30 reports country FR 1",
      `2026-12-30 reports language de ${limit - 1}`,
      "2026-12-30 reports language fr 1",
    ]);
    assert.equal(await recordVisit(db, visit("FR", "fr", "demo"), NOW), true);
    assert.equal(await recordVisit(db, visit("FR", "fr", "reports"), NOW + DAY_MS), true);
  });

  it("deletes totals past their retention", async () => {
    const db = createD1();
    const old = NOW - VISIT_RETENTION_DAYS * DAY_MS;
    await recordVisit(db, visit("DE", "de"), old - DAY_MS);
    await recordVisit(db, visit("FR", "fr"), old);
    await pruneVisits(db, NOW);
    assert.deepEqual(
      (await totals(db)).map((r) => r.slice(11)),
      ["website country FR 1", "website language fr 1"],
    );
  });

  it("counts visits from the private entrypoint and drops what it can't use", async () => {
    const db = createD1();
    const link = entrypoint({ DASHBOARD_DB: db });
    assert.equal(await link.visit({ site: "website", country: "DE", language: "de-AT" }), true);
    assert.equal(await link.visit({ site: "elsewhere", country: "DE", language: "de" }), false);
    assert.deepEqual(
      (await totals(db)).map((r) => r.slice(11)),
      ["website country DE 1", "website language de 1"],
    );
    assert.equal(
      await entrypoint({}).visit({ site: "website", country: "DE", language: "de" }),
      false,
    );
    const broken = {
      prepare: () => {
        throw new Error("no such table");
      },
    } as unknown as D1Database;
    assert.equal(
      await entrypoint({ DASHBOARD_DB: broken }).visit({
        site: "website",
        country: "DE",
        language: "de",
      }),
      false,
    );
  });

  it("counts arrivals on the report lookup page only", async () => {
    const db = createD1();
    const headers = {
      "Sec-Fetch-Mode": "navigate",
      "Sec-Fetch-Dest": "document",
      "Sec-Fetch-Site": "cross-site",
      "Accept-Language": "fr-CA,fr;q=0.8",
    };
    for (const path of ["/lookup", "/health", "/"]) {
      const later: Promise<unknown>[] = [];
      await worker.fetch(
        new Request(`https://diagnostics.example.org${path}`, { headers }),
        { DASHBOARD_DB: db } as unknown as Env,
        { waitUntil: (work: Promise<unknown>) => void later.push(work) } as never,
      );
      await Promise.all(later);
    }
    assert.deepEqual(
      (await totals(db)).map((r) => r.slice(11)),
      ["reports country XX 1", "reports language fr 1"],
    );
  });
});

describe("Visits page", () => {
  const member = { userId: 1, login: "octo", role: "member", expiresAt: NOW + DAY_MS } as const;

  it("ranks countries and languages over the range", async () => {
    const db = createD1();
    await recordVisit(db, visit("DE", "de"), NOW);
    await recordVisit(db, visit("DE", "en", "demo"), NOW - DAY_MS);
    await recordVisit(db, visit("FR", "en"), NOW - 29 * DAY_MS);
    await recordVisit(db, visit("US", "en"), NOW - 30 * DAY_MS);
    const stats = await visitStats(db, NOW, 30);
    assert.deepEqual(
      stats.countries.map((r) => [r.value, r.total, r.sites.website, r.sites.demo]),
      [
        ["DE", 2, 1, 1],
        ["FR", 1, 1, 0],
      ],
    );
    assert.deepEqual(
      stats.languages.map((r) => [r.value, r.total]),
      [
        ["en", 2],
        ["de", 1],
      ],
    );
    assert.equal(stats.days.get("2026-12-30")?.website, 1);
    const page = String(visitsPage({ member, now: NOW, days: 30, stats }));
    assert.match(page, /Germany <span class="mono">DE<\/span>/);
    assert.match(page, /German <span class="mono">de<\/span>/);
    assert.match(page, /66\.7%/);
    assert.match(page, /Website, 30 days<\/h2><div class="v">2</);
    assert.match(page, /aria-current="page">Visits</);
  });

  it("adds up the long tail, names the unknown and says when a day was cut short", () => {
    const row = (value: string) => ({
      value,
      sites: { website: 1, demo: 0, "sign-in": 0, reports: 0 },
      total: 1,
    });
    const tail = Array.from({ length: 41 }, (_, i) => row(`A${String.fromCharCode(48 + i)}`));
    const page = String(
      visitsPage({
        member,
        now: NOW,
        days: 30,
        stats: {
          countries: [row("XX"), row("T1"), ...tail],
          languages: [],
          days: new Map([
            [
              "2026-12-30",
              { website: VISIT_DAILY_LIMITS.website, demo: 0, "sign-in": 0, reports: 0 },
            ],
          ]),
        },
      }),
    );
    assert.match(page, /Unknown <span class="mono">XX/);
    assert.match(page, /Tor network <span class="mono">T1/);
    assert.match(page, /3 more/);
    assert.match(page, /No visits counted in this range/);
    assert.match(page, /reached the daily limit of 2,000 on 1 day, so more came/);
  });
});
