// Reports named by what tripped them (dashboard/signature.ts), and what
// happens to reports and issue links from before: the cron summarizes stored
// reports again, and a link keeps tracking the signature it was made under.

import assert from "node:assert/strict";
import { afterEach, describe, it, vi } from "vitest";
import { metered } from "./dashboard/budget.ts";
import {
  all,
  applyLinkAction,
  first,
  fixStatus,
  issuesTrackingSignature,
  linkBySignature,
  run,
  topSignatures,
} from "./dashboard/db.ts";
import { storedTriggerSummary, summarizeReport } from "./dashboard/signature.ts";
import {
  indexSubmitted,
  RESUMMARIZE_REPORTS,
  resummarizeSlice,
  storeIssue,
} from "./dashboard/sync.ts";
import { makeB2 } from "./test-support/b2.ts";
import { createD1 } from "./test-support/d1.ts";
import { seed } from "./test-support/fuzz.ts";

const NOW = Date.parse("2026-12-20T12:00:00Z");

/** Signature the old rules gave the reports below: their startup warning's. */
const OLD = "85f9ccfc051bab47";

/**
 * A report UUID.
 *
 * @param n - Which one.
 * @returns The UUID.
 */
const id = (n: number): string => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;

/**
 * An event.
 *
 * @param level - Level.
 * @param target - Target.
 * @param message - Message.
 * @param at - Milliseconds after the log's start.
 * @param fields - Fields.
 * @returns The event.
 */
function event(
  level: string,
  target: string,
  message: string,
  at = 0,
  fields: [string, string][] = [],
): Record<string, unknown> {
  return { ts_unix_ms: NOW + at, level, target, message, fields };
}

/** The startup warning every demo report opens with. */
const CGROUP = event("WARN", "jail", "no delegated cgroup");

/**
 * A slow response.
 *
 * @param route - Route template.
 * @param ms - Latency.
 * @param at - Milliseconds after the log's start.
 * @returns The event.
 */
const slow = (route: string, ms: number, at = 0): Record<string, unknown> =>
  event("WARN", "bookclerk::slow", "slow response", at, [
    ["route", route],
    ["latency_ms", String(ms)],
  ]);

/**
 * A stored slow-burst report.
 *
 * @param n - Which report.
 * @param events - Its events.
 * @returns The object `/submit` stores.
 */
function stored(
  n: number,
  events: unknown[] = [CGROUP, slow("/api/covers/{token}", 4100)],
): { report_id: string; received_at_unix_ms: number; payload: Record<string, unknown> } {
  return {
    report_id: id(n),
    received_at_unix_ms: NOW + n,
    payload: { trigger: "slow_burst", version: "1.2.0", os: "linux", events },
  };
}

/**
 * Indexes a report and puts its row back to how the old rules left it.
 *
 * @param db - Database.
 * @param n - Which report.
 */
async function seedOld(db: D1Database, n: number): Promise<void> {
  await indexSubmitted(db, stored(n), `diagnostics/1.2.0/${id(n)}.json`, 1000);
  await run(
    db,
    `UPDATE reports SET signature = ?, signature_label = 'jail · no delegated cgroup', route = '',
       title = NULL, tripped = NULL, summary_version = 1 WHERE report_id = ?`,
    OLD,
    id(n),
  );
}

/**
 * Files an open issue listing reports.
 *
 * @param db - Database.
 * @param number - Issue number.
 * @param reports - Which reports its body lists.
 */
async function file(db: D1Database, number: number, reports: number[]): Promise<void> {
  await storeIssue(db, {
    number,
    title: `[diagnostics] issue ${number}`,
    state: "open",
    body: `<!-- bookclerk-diagnostics: workers-ai triage -->\n\n### Report IDs\n${reports.map((n) => `- \`${id(n)}\`\n`).join("")}`,
    created_at: new Date(NOW).toISOString(),
    updated_at: new Date(NOW).toISOString(),
  });
}

/**
 * Serves stored reports: every listing finds the object asked for.
 *
 * @param objects - Stored text by report number.
 * @returns The B2 stand-in.
 */
function serve(objects: Record<number, string>): ReturnType<typeof makeB2> {
  vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
    const { prefix } = JSON.parse(String(init.body)) as { prefix: string };
    const known = Object.keys(objects).some((n) => prefix.includes(id(Number(n))));
    return Response.json({
      files: known
        ? [{ action: "upload", fileName: prefix, fileId: prefix, uploadTimestamp: NOW }]
        : [],
      nextFileName: null,
    });
  });
  return makeB2(
    Object.fromEntries(
      Object.entries(objects).map(([n, text]) => [`diagnostics/1.2.0/${id(Number(n))}.json`, text]),
    ),
  );
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("what tripped a report", () => {
  it("names each trigger by its own events", async () => {
    const titles: Record<string, string> = {
      slow_burst: "3 slow responses, mostly /api/covers/{token} (2, up to 4.1 s)",
      warn_burst: "3 warnings: bookclerk_library::sync · retry <n> of the feed",
      error_burst: "3 errors: bookclerkd::api · request <n> timed out · /api/covers/{token}",
      crash: "Crash: bookclerk::panic · index out of bounds: the len is <n> but the index is <n>",
    };
    for (const [trigger, title] of Object.entries(titles)) {
      const got = await summarizeReport(JSON.parse(seed("signature", `${trigger}_mixed.json`)));
      assert.equal(got.title, title);
    }
  });

  it("names a failed job or command by its last error", async () => {
    const events = [
      event("ERROR", "a", "first"),
      event("ERROR", "bookclerkd::jobs", "job failed", 5),
      event("WARN", "b", "later", 6),
    ];
    const title = async (trigger: string): Promise<string> =>
      (await summarizeReport({ payload: { trigger, events } })).title;
    assert.equal(await title("job_failed"), "Job failed: bookclerkd::jobs · job failed");
    assert.equal(await title("cli_error"), "Command failed: bookclerkd::jobs · job failed");
    assert.equal(await title("cli_manual"), "a · first");
    assert.equal(await title("some_new_trigger"), "a · first");
  });

  it("counts only the burst that tripped, and lists the rest as context", async () => {
    const got = await summarizeReport({
      payload: {
        trigger: "slow_burst",
        events: [
          CGROUP,
          ...Array.from({ length: 5 }, () => slow("/api/old", 9000)),
          slow("/api/new", 700, 100_000),
          slow("/api/new", 800, 100_001),
        ],
      },
    });
    assert.equal(got.title, "2 slow responses on /api/new, up to 800 ms");
    assert.equal(got.route, "/api/new");
    assert.equal(got.tripped.otherWarnings, 6);
    assert.deepEqual(
      got.tripped.context.map((g) => [g.route, g.count]),
      [
        ["/api/old", 5],
        ["", 1],
      ],
    );
  });

  it("falls back to the first error, then warning, without an event of the trigger's kind", async () => {
    const got = await summarizeReport({
      payload: { trigger: "slow_burst", events: [CGROUP, event("ERROR", "a", "boom")] },
    });
    assert.equal(got.tripped.basis, "first");
    assert.equal(got.title, "a · boom");
    const none = await summarizeReport({ payload: { trigger: "slow_burst", events: [] } });
    assert.equal(none.title, "");
    assert.equal(none.signature, null);
  });

  it("tells jobs and panics with the same message apart", async () => {
    const signed = async (trigger: string, e: unknown): Promise<string | null> =>
      (await summarizeReport({ payload: { trigger, events: [e] } })).signature;
    const job = (error: string): Record<string, unknown> =>
      event("ERROR", "bookclerkd::jobs", "job failed", 0, [
        ["job_id", "j1"],
        ["error", error],
      ]);
    const panic = (file: string): Record<string, unknown> =>
      event("ERROR", "bookclerk::panic", "called `unwrap()` on a None value", 0, [
        ["location", file],
      ]);
    assert.notEqual(
      await signed("job_failed", job("no space left on device")),
      await signed("job_failed", job("token expired")),
    );
    assert.equal(
      await signed("job_failed", job("took 10 s")),
      await signed("job_failed", job("took 25 s")),
    );
    assert.notEqual(
      await signed("crash", panic("crates/a/src/lib.rs")),
      await signed("crash", panic("crates/b/src/lib.rs")),
    );
  });

  it("leaves out an event from before the clock was set back", async () => {
    const got = await summarizeReport({
      payload: {
        trigger: "slow_burst",
        events: [slow("/api/a", 600, 3_600_000), slow("/api/b", 700, 0), slow("/api/b", 800, 5)],
      },
    });
    assert.equal(got.title, "2 slow responses on /api/b, up to 800 ms");
  });

  it("breaks a tie by the time lost", async () => {
    const got = await summarizeReport({
      payload: { trigger: "slow_burst", events: [slow("/api/a", 600), slow("/api/b", 5000)] },
    });
    assert.equal(got.title, "2 slow responses, most often /api/b (1, up to 5.0 s)");
  });

  it("reads a damaged stored summary as none", () => {
    for (const raw of [null, "", "{", "[]", "3", '{"basis":"x","groups":[],"context":[]}'])
      assert.equal(storedTriggerSummary(raw), null);
  });
});

describe("summarizing stored reports again", () => {
  it("renames old reports while their issue keeps tracking the old signature", async () => {
    const db = createD1();
    await seedOld(db, 1);
    await file(db, 1312, [1]);
    const b2 = serve({ 1: JSON.stringify(stored(1)) });
    assert.equal(await resummarizeSlice(metered(db), b2), 1);
    assert.equal(await resummarizeSlice(metered(db), b2), 0, "nothing is left");

    const row = await first(db, "SELECT signature, title, route, summary_version FROM reports");
    const now = String(row?.signature);
    assert.notEqual(now, OLD);
    assert.equal(row?.title, "1 slow response on /api/covers/{token}, up to 4.1 s");
    assert.equal(row?.summary_version, 2);
    assert.deepEqual(await issuesTrackingSignature(db, OLD), [1312]);
    assert.deepEqual(await issuesTrackingSignature(db, now), []);
    assert.equal((await topSignatures(db, 0, {}, 5))[0]?.issue, null);

    // A linked report still counts as seen after the fix it was linked for.
    await run(
      db,
      `INSERT INTO issue_fix (issue_number, fixed_in, source, recorded_at, recorded_by) VALUES (1312, '1.2.0', 'manual', ?, 'octo-owner')`,
      NOW,
    );
    assert.equal((await fixStatus(db)).get(1312)?.after, 1);

    // Reading the issue again from GitHub keeps what the link tracks.
    await file(db, 1312, [1]);
    assert.deepEqual(await issuesTrackingSignature(db, OLD), [1312]);

    // A new slow report is not pulled into the issue; a new report of the
    // old failure is.
    await indexSubmitted(db, stored(2), "k2", 1000);
    await indexSubmitted(db, stored(3), "k3", 1000);
    await run(db, "UPDATE reports SET signature = ? WHERE report_id = ?", OLD, id(3));
    assert.deepEqual([...(await linkBySignature(db, [id(2), id(3)], NOW))], [[id(3), 1312]]);
  });

  it("moves the tracked signature on a merge, and drops it on a member's own link", async () => {
    const db = createD1();
    await seedOld(db, 1);
    await file(db, 1312, [1]);
    await file(db, 1400, []);
    await file(db, 1500, []);
    await resummarizeSlice(metered(db), serve({ 1: JSON.stringify(stored(1)) }));
    const now = String((await first(db, "SELECT signature FROM reports"))?.signature);
    await applyLinkAction(
      db,
      { action: "merge", issue: 1312, report: null, to: 1400 },
      "octo-owner",
      NOW,
    );
    assert.deepEqual(await issuesTrackingSignature(db, OLD), [1400]);
    await applyLinkAction(
      db,
      { action: "attach", issue: 1500, report: id(1), to: null },
      "octo-owner",
      NOW,
    );
    assert.deepEqual(await issuesTrackingSignature(db, OLD), []);
    assert.deepEqual(await issuesTrackingSignature(db, now), [1500]);
  });

  it("gives up on a missing or unreadable copy and retries a failed download", async () => {
    const db = createD1();
    for (const n of [1, 2, 3]) await seedOld(db, n);
    const b2 = serve({ 1: "{", 2: JSON.stringify(stored(2)) });
    const download = b2.downloadById;
    b2.downloadById = async (auth, key) => {
      if (key.includes(id(2))) throw new Error("b2 is down");
      return download(auth, key);
    };
    const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
    assert.equal(await resummarizeSlice(metered(db), b2), 2);
    quiet.mockRestore();
    assert.deepEqual(
      (
        await all(
          db,
          "SELECT report_id, summary_version, signature FROM reports ORDER BY report_id",
        )
      ).map((r) => [r.summary_version, r.signature]),
      [
        [2, OLD],
        [1, OLD],
        [2, OLD],
      ],
    );
  });

  it("takes a bounded slice in three database calls", async () => {
    const db = createD1();
    const objects: Record<number, string> = {};
    for (let n = 1; n <= RESUMMARIZE_REPORTS + 2; n++) {
      await seedOld(db, n);
      objects[n] = JSON.stringify(stored(n));
    }
    const b2 = serve(objects);
    const handle = metered(db);
    assert.equal(await resummarizeSlice(handle, b2), RESUMMARIZE_REPORTS);
    assert.equal(handle.budget.used, 3, "the lookup, one batch and the mutes");
    const busy = metered(db);
    for (let i = 0; i < 21; i++) await first(busy, "SELECT 1");
    assert.equal(await resummarizeSlice(busy, b2), 0, "waits after a busy sync");
    assert.equal(await resummarizeSlice(metered(db), b2), 2);
  });

  it("ends a version mute the renamed report reaches", async () => {
    const db = createD1();
    await seedOld(db, 1);
    const { signature } = await summarizeReport(stored(1));
    await run(
      db,
      "INSERT INTO signature_mutes (signature, reason, muted_by, muted_at, until, until_version) VALUES (?, 'x', 'octo-owner', 1, NULL, '1.2.0')",
      signature,
    );
    await resummarizeSlice(metered(db), serve({ 1: JSON.stringify(stored(1)) }));
    assert.equal(await first(db, "SELECT 1 AS hit FROM signature_mutes"), null);
  });

  it("finds its rows and tracked signatures through the indexes", async () => {
    const db = createD1();
    const plan = async (sql: string): Promise<string> =>
      (await all(db, `EXPLAIN QUERY PLAN ${sql}`)).map((r) => String(r.detail)).join("\n");
    assert.match(
      await plan(
        "SELECT report_id FROM reports WHERE summary_version = 1 ORDER BY received_at DESC LIMIT 5",
      ),
      /reports_resummarize/,
    );
    assert.match(
      await plan(
        "SELECT issue_number FROM report_issue ri WHERE ri.signature = 'x' AND ri.signature IS NOT NULL",
      ),
      /report_issue_signature/,
    );
  });
});
