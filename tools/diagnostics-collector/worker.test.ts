// Error handling of the authenticated routes: a failed upstream call comes
// back as JSON naming the stage, never as Cloudflare's opaque error 1101.
// Also the /report filter that passes over reports an issue already lists.
// Also the ingest cursor the Action stores and pulls from, and robots.txt.

import assert from "node:assert/strict";
import { afterEach, describe, it } from "vitest";
import type { Env } from "./env.ts";
import { createD1 } from "./test-support/d1.ts";
import { linkBySignature, matchClosedBySignature } from "./dashboard/db.ts";
import { admit, PENDING_BATCH } from "./ingest-queue.ts";
import { reportIdOf } from "./dashboard/report-ids.ts";
import { markDeleted, storeAccess } from "./report-access.ts";
import { MAX_SUBMIT_BYTES } from "./submit.ts";
import worker, {
  UpstreamError,
  reconcileQueue,
  type CursorAnswer,
  type ErrorAnswer,
  type ReportAnswer,
} from "./worker.ts";

const KEY = "k".repeat(32);
/** Execution context: background work is not awaited by these tests. */
const CTX = { waitUntil(): void {} };
const ENV: Env = {
  REPORT_API_KEY: KEY,
  B2_KEY_ID: "id",
  B2_APPLICATION_KEY: "secret-application-key",
  B2_BUCKET_ID: "bucket",
};
const realFetch = globalThis.fetch;
const realError = console.error;

afterEach(() => {
  globalThis.fetch = realFetch;
  console.error = realError;
});

/**
 * Replaces fetch with a router over URL substrings.
 *
 * @param routes - Substring to response.
 */
function stubFetch(routes: Record<string, () => Response>): void {
  globalThis.fetch = async (input: RequestInfo | URL): Promise<Response> => {
    const url = String(input);
    for (const [part, respond] of Object.entries(routes)) {
      if (url.includes(part)) return respond();
    }
    throw new Error(`unexpected fetch ${url}`);
  };
}

/**
 * A `GET /report` request from the start.
 *
 * @param headers - Request headers.
 * @returns The request.
 */
function report(headers: Record<string, string> = {}): Request {
  return new Request("https://collector.test/report?since=0", { headers });
}

describe("robots.txt", () => {
  it("blocks every crawler and refuses every content signal", async () => {
    stubFetch({});
    const res = await worker.fetch(new Request("https://collector.test/robots.txt"), ENV, CTX);
    assert.equal(res.status, 200);
    assert.equal(res.headers.get("Content-Type"), "text/plain; charset=utf-8");
    const body = await res.text();
    assert.match(
      body,
      /^User-agent: \*\nContent-Signal: search=no, ai-input=no, ai-train=no, use=immediate\nDisallow: \/$/m,
    );
    assert.equal(body.match(/^User-agent:/gim)?.length, 1, "exactly one user-agent group");
    assert.ok(body.startsWith("# As a condition of accessing this website"));

    const head = await worker.fetch(
      new Request("https://collector.test/robots.txt", { method: "HEAD" }),
      ENV,
      CTX,
    );
    assert.equal(head.status, 200);
    assert.equal(await head.text(), "");
  });
});

describe("report key", () => {
  /** Every route the ingest Action opens with the report key. */
  const KEYED: ReadonlyArray<readonly [string, string]> = [
    ["GET", "/report?since=0"],
    ["POST", "/report/cursor"],
    ["POST", "/issues/notify"],
    ["POST", "/issues/attach"],
    ["GET", "/issues/summaries"],
    ["POST", "/issues/summary"],
    ["POST", "/triage"],
  ];

  /**
   * Calls a key-guarded route whose handler has nothing to work with, so a
   * call the guard lets through never answers 401.
   *
   * @param route - Method and path.
   * @param key - The Worker's configured key; undefined for none.
   * @param headers - The caller's headers.
   * @returns The answer.
   */
  async function ask(
    [method, path]: readonly [string, string],
    key: string | undefined,
    headers: Record<string, string>,
  ): Promise<Response> {
    console.error = () => {};
    stubFetch({ "": () => new Response("{}", { status: 503 }) });
    const request = new Request(`https://collector.test${path}`, {
      method,
      headers,
      body: method === "POST" ? "{}" : null,
    });
    return worker.fetch(request, key === undefined ? {} : { REPORT_API_KEY: key }, CTX);
  }

  it("refuses a missing or wrong key on every route that needs one", async () => {
    for (const route of KEYED) {
      for (const headers of [
        {},
        { authorization: "" },
        { authorization: "Bearer " },
        { authorization: KEY },
        { authorization: `Basic ${KEY}` },
        { authorization: `Bearer ${"x".repeat(KEY.length)}` },
        { authorization: `Bearer ${KEY.slice(1)}` },
        { authorization: `Bearer ${KEY}k` },
        { authorization: `Bearer ${KEY.slice(1)}x` },
        { "x-bookclerk-report-key": "" },
        { "x-bookclerk-report-key": "x".repeat(KEY.length) },
        { "x-bookclerk-report-key": `Bearer ${KEY}` },
      ] as Record<string, string>[]) {
        const res = await ask(route, KEY, headers);
        const label = `${route.join(" ")} ${JSON.stringify(headers)}`;
        assert.equal(res.status, 401, label);
        assert.deepEqual(await res.json(), { error: "unauthorized" }, label);
      }
    }
  });

  it("refuses everyone while the configured key is missing, empty or short", async () => {
    for (const route of KEYED) {
      for (const key of [undefined, "", " ", "k", "k".repeat(15)]) {
        // The empty headers would equal an empty key, and the others match a
        // short one exactly.
        for (const headers of [
          {},
          { authorization: `Bearer ${key ?? ""}` },
          { "x-bookclerk-report-key": key ?? "" },
        ] as Record<string, string>[]) {
          const res = await ask(route, key, headers);
          const label = `${route.join(" ")} ${JSON.stringify([key, headers])}`;
          assert.equal(res.status, 401, label);
        }
      }
    }
  });

  it("opens every route to the key in either header, from 16 characters", async () => {
    for (const route of KEYED) {
      for (const key of [KEY, "k".repeat(16)]) {
        for (const headers of [
          { authorization: `Bearer ${key}` },
          { authorization: `bearer ${key}` },
          { "x-bookclerk-report-key": key },
        ] as Record<string, string>[]) {
          const res = await ask(route, key, headers);
          assert.notEqual(res.status, 401, `${route.join(" ")} ${JSON.stringify(headers)}`);
        }
      }
    }
  });
});

describe("worker errors", () => {
  it("names the failed B2 stage to a caller with the report key", async () => {
    const logged: string[] = [];
    console.error = (line: string) => logged.push(line);
    stubFetch({
      "releases/latest": () => new Response("{}", { status: 404 }),
      b2_authorize_account: () =>
        Response.json({
          apiUrl: "https://b2.test",
          downloadUrl: "https://d.test",
          authorizationToken: "t",
        }),
      b2_list_file_names: () =>
        Response.json({ code: "unauthorized", message: "no listFiles" }, { status: 401 }),
    });
    const res = await worker.fetch(report({ authorization: `Bearer ${KEY}` }), ENV, CTX);
    assert.equal(res.status, 502);
    assert.deepEqual(await res.json(), {
      error: "upstream failed",
      detail: "b2 list failed: HTTP 401: unauthorized",
    });
    assert.equal(logged.length, 1);
    assert.ok(logged[0] !== undefined && !logged[0].includes(ENV.B2_APPLICATION_KEY ?? ""));
  });

  it("names a rate-limited GitHub lookup", async () => {
    console.error = () => {};
    stubFetch({ "releases/latest": () => new Response("{}", { status: 403 }) });
    const env = { ...ENV, GITHUB_REPOSITORY: "Bookclerk/bookclerk" };
    const res = await worker.fetch(report({ authorization: `Bearer ${KEY}` }), env, CTX);
    assert.equal(res.status, 502);
    assert.equal((await res.json<ErrorAnswer>()).detail, "github releases/latest failed: HTTP 403");
  });

  it("names the stage when the request itself fails", async () => {
    const logged: string[] = [];
    console.error = (line: string) => logged.push(line);
    globalThis.fetch = async (input: RequestInfo | URL): Promise<Response> => {
      throw new TypeError(`connect failed for ${input} with ${ENV.B2_APPLICATION_KEY}`);
    };
    const res = await worker.fetch(report({ authorization: `Bearer ${KEY}` }), ENV, CTX);
    assert.equal(res.status, 502);
    assert.equal((await res.json<ErrorAnswer>()).detail, "b2 authorize failed");
    assert.ok(logged[0] !== undefined && !logged[0].includes(ENV.B2_APPLICATION_KEY ?? ""));
  });

  it("stops reading an oversized B2 error body", async () => {
    console.error = () => {};
    let pulled = 0;
    let cancelled = false;
    const chunk = new TextEncoder().encode(`{"code":"unauthorized","pad":"${"x".repeat(2048)}`);
    const body = new ReadableStream({
      pull(controller) {
        pulled += 1;
        controller.enqueue(chunk);
      },
      cancel() {
        cancelled = true;
      },
    });
    stubFetch({ b2_authorize_account: () => new Response(body, { status: 401 }) });
    const res = await worker.fetch(report({ authorization: `Bearer ${KEY}` }), ENV, CTX);
    assert.equal(res.status, 502);
    assert.equal((await res.json<ErrorAnswer>()).detail, "b2 authorize failed: HTTP 401");
    assert.ok(cancelled, "the rest of the body is cancelled");
    assert.ok(pulled <= 4, `read ${pulled} chunks`);
  });

  it("keeps B2 codes that are not short identifiers out of the detail", () => {
    assert.equal(new UpstreamError("b2 list", 400, "<b>x</b>").message, "b2 list failed: HTTP 400");
  });

  it("gives /submit callers no upstream detail", async () => {
    console.error = () => {};
    stubFetch({ b2_authorize_account: () => new Response("{}", { status: 503 }) });
    const body = JSON.stringify({ version: "0.1.0", trigger: "test", os: "linux", events: [] });
    const res = await worker.fetch(
      new Request("https://collector.test/submit", {
        method: "POST",
        body,
        headers: { "content-type": "application/json" },
      }),
      ENV,
      CTX,
    );
    assert.equal(res.status, 502);
    assert.deepEqual(await res.json(), { error: "upstream failed" });
  });

  it("stops reading a /submit body that streams past the cap", async () => {
    // No Content-Length: a chunked upload declares nothing, so the size is
    // only known by counting what arrives.
    let pulled = 0;
    let cancelled = false;
    const chunk = new TextEncoder().encode(" ".repeat(64 * 1024));
    const body = new ReadableStream({
      pull(controller) {
        pulled += 1;
        controller.enqueue(chunk);
      },
      cancel() {
        cancelled = true;
      },
    });
    let upstream = false;
    globalThis.fetch = async (): Promise<Response> => {
      upstream = true;
      return new Response("{}", { status: 500 });
    };
    const request = new Request("https://collector.test/submit", {
      method: "POST",
      body,
      headers: { "content-type": "application/json" },
      duplex: "half",
    } as RequestInit);
    assert.equal(request.headers.get("content-length"), null);
    const res = await worker.fetch(request, ENV, CTX);
    assert.equal(res.status, 413);
    assert.deepEqual(await res.json(), { error: "payload too large" });
    assert.ok(cancelled, "the rest of the body is cancelled");
    assert.ok(pulled <= MAX_SUBMIT_BYTES / chunk.length + 2, `read ${pulled} chunks`);
    assert.ok(!upstream, "nothing reaches B2");
  });

  it("refuses a /submit body whose Content-Length understates it", async () => {
    const res = await worker.fetch(
      new Request("https://collector.test/submit", {
        method: "POST",
        body: " ".repeat(MAX_SUBMIT_BYTES + 1),
        headers: { "content-type": "application/json", "content-length": "2" },
      }),
      ENV,
      CTX,
    );
    assert.equal(res.status, 413);
  });

  it("still refuses /report without the key", async () => {
    const res = await worker.fetch(report(), ENV, CTX);
    assert.equal(res.status, 401);
  });
});

describe("GET /report?unfiled=1", () => {
  const FILED = "11111111-1111-4111-8111-111111111111";
  const FRESH = "22222222-2222-4222-8222-222222222222";

  /**
   * Stubs B2 with one filed and one fresh report.
   *
   * @returns The D1 stand-in.
   */
  async function setup(): Promise<D1Database> {
    const db = createD1();
    await db
      .prepare("INSERT INTO report_issue (report_id, issue_number) VALUES (?, ?)")
      .bind(FILED, 400)
      .run();
    const files = [FILED, FRESH].map((id, i) => ({
      action: "upload",
      fileName: `diagnostics/0.0.0-synthetic/${id}.json`,
      fileId: `file-${id}`,
      uploadTimestamp: 1000 + i,
      contentLength: 2,
    }));
    stubFetch({
      b2_authorize_account: () =>
        Response.json({
          apiUrl: "https://b2.test",
          downloadUrl: "https://d.test",
          authorizationToken: "t",
        }),
      b2_list_file_names: () => Response.json({ files, nextFileName: null }),
      [`file-${FILED}`]: () => Response.json({ report_id: FILED }),
      [`file-${FRESH}`]: () => Response.json({ report_id: FRESH }),
    });
    return db;
  }

  /**
   * Pulls /report from the start with the given extra query.
   *
   * @param db - Database.
   * @param query - Extra query text.
   * @returns The answer.
   */
  async function pull(db: D1Database, query: string): Promise<ReportAnswer> {
    const req = new Request(`https://collector.test/report?since=0&baseline_version=${query}`, {
      headers: { authorization: `Bearer ${KEY}` },
    });
    return (await worker.fetch(req, { ...ENV, DASHBOARD_DB: db }, CTX)).json<ReportAnswer>();
  }

  it("skips reports an issue lists and still moves the cursor past them", async () => {
    const out = await pull(await setup(), "&unfiled=1");
    assert.deepEqual(
      out.reports.map((r) => r.report_id),
      [FRESH],
    );
    assert.equal(out.skipped_filed, 1);
    assert.equal(out.filed_filter, "on");
    assert.equal(out.next_since, 1001);
  });

  it("returns every report without the flag", async () => {
    const out = await pull(await setup(), "");
    assert.deepEqual(
      out.reports.map((r) => r.report_id),
      [FILED, FRESH],
    );
    assert.deepEqual(
      out.reports.map((r) => (r.triage_item as { report_id: string }).report_id),
      [FILED, FRESH],
      "each comes with its triage entry",
    );
    assert.equal(out.skipped_filed, 0);
    assert.equal(out.filed_filter, "off");
    assert.deepEqual(out.linked, []);
  });

  it("links a report whose signature an open issue tracks instead of returning it", async () => {
    const db = await setup();
    // FILED is indexed with a signature and tracked by open issue #400;
    // FRESH shares the signature on the same version line.
    await db
      .prepare(
        "INSERT INTO issues (number, title, state, kind, created_at, updated_at) VALUES (400, 't', 'open', 'triage', 1, 1)",
      )
      .run();
    for (const [id, version] of [
      [FILED, "0.0.0-synthetic"],
      [FRESH, "0.0.1"],
    ] as const) {
      await db
        .prepare(
          "INSERT INTO reports (report_id, object_key, received_at, version, signature) VALUES (?, ?, 1, ?, 'sig')",
        )
        .bind(id, `diagnostics/${version}/${id}.json`, version)
        .run();
    }
    let downloads = 0;
    const listing = globalThis.fetch;
    globalThis.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      if (String(input).includes("file-")) downloads += 1;
      return listing(input, init);
    };
    const out = await pull(db, "&unfiled=1");
    assert.deepEqual(out.reports, []);
    assert.deepEqual(out.linked, [{ report_id: FRESH, issue: 400, state: "open" }]);
    assert.equal(out.linked_signature, 1);
    assert.equal(out.next_since, 1001, "the cursor moves past a linked report");
    assert.equal(downloads, 0, "a linked report is not downloaded");
    const row = await db
      .prepare("SELECT source, linked_by FROM report_issue WHERE report_id = ?")
      .bind(FRESH)
      .first();
    assert.deepEqual(row, { source: "signature", linked_by: "ingest" });
    assert.deepEqual((await pull(db, "")).linked, [], "a force_full pull links nothing");
  });
});

describe("GET /report?unfiled=1 against closed issues", () => {
  const OLD = "11111111-1111-4111-8111-111111111111";
  const NEW = "22222222-2222-4222-8222-222222222222";
  const SHA = "a".repeat(40);

  /**
   * Stubs B2 with one report a closed issue tracks and one fresh report of
   * the given version sharing its signature, and returns the D1 stand-in.
   * The closed issue #412 has its fix recorded as shipped in `fixedIn`
   * (null for no fix row).
   */
  async function setup(version: string, fixedIn: string | null): Promise<D1Database> {
    const db = createD1();
    await db
      .prepare(
        "INSERT INTO issues (number, title, state, kind, created_at, updated_at, closed_at) VALUES (412, 'Libro stalls', 'closed', 'triage', 1, 2, 2)",
      )
      .run();
    await db
      .prepare(
        "INSERT INTO report_issue (report_id, issue_number, source) VALUES (?, 412, 'filed')",
      )
      .bind(OLD)
      .run();
    if (fixedIn) {
      await db
        .prepare(
          "INSERT INTO issue_fix (issue_number, recorded_at, source, fixed_in, pr_number, merge_sha, recorded_by) VALUES (412, 3, 'release', ?, 418, ?, 'sync')",
        )
        .bind(fixedIn, SHA)
        .run();
    }
    for (const [id, v] of [
      [OLD, "0.9.0"],
      [NEW, version],
    ] as const) {
      await db
        .prepare(
          "INSERT INTO reports (report_id, object_key, received_at, version, signature) VALUES (?, ?, 1, ?, 'sig')",
        )
        .bind(id, `diagnostics/${v}/${id}.json`, v)
        .run();
    }
    const files = (
      [
        [OLD, "0.9.0"],
        [NEW, version],
      ] as const
    ).map(([id, v], i) => ({
      action: "upload",
      fileName: `diagnostics/${v}/${id}.json`,
      fileId: `file-${id}`,
      uploadTimestamp: 1000 + i,
      contentLength: 2,
    }));
    stubFetch({
      b2_authorize_account: () =>
        Response.json({
          apiUrl: "https://b2.test",
          downloadUrl: "https://d.test",
          authorizationToken: "t",
        }),
      b2_list_file_names: () => Response.json({ files, nextFileName: null }),
      [`file-${OLD}`]: () => Response.json({ report_id: OLD }),
      [`file-${NEW}`]: () => Response.json({ report_id: NEW }),
    });
    return db;
  }

  /**
   * Pulls /report from the start with the filed filter on.
   *
   * @param db - Database.
   * @returns The answer.
   */
  async function pull(db: D1Database): Promise<ReportAnswer> {
    const req = new Request("https://collector.test/report?since=0&baseline_version=&unfiled=1", {
      headers: { authorization: `Bearer ${KEY}` },
    });
    return (await worker.fetch(req, { ...ENV, DASHBOARD_DB: db }, CTX)).json<ReportAnswer>();
  }

  it("returns a report from the fixed version on as a regression of the closed issue", async () => {
    const db = await setup("0.9.3", "0.9.2");
    const out = await pull(db);
    assert.equal(out.regressions, 1);
    assert.deepEqual(
      out.reports.map((r) => [r.report_id, r.regression_of]),
      [[NEW, { issue: 412, fixed_in: "0.9.2", pr_number: 418, title: "Libro stalls" }]],
    );
    assert.deepEqual(out.linked, []);
    assert.equal(
      await db
        .prepare("SELECT COUNT(*) AS n FROM report_issue WHERE report_id = ?")
        .bind(NEW)
        .first<{ n: number }>()
        .then((r) => r?.n),
      0,
      "a regression is linked by the issue ingest files, not here",
    );
  });

  it("links a report from an older build to the closed issue quietly", async () => {
    const db = await setup("0.9.1", "0.9.2");
    const out = await pull(db);
    assert.equal(out.regressions, 0);
    assert.deepEqual(out.reports, []);
    assert.deepEqual(out.linked, [{ report_id: NEW, issue: 412, state: "closed" }]);
    const row = await db
      .prepare("SELECT source, linked_by FROM report_issue WHERE report_id = ?")
      .bind(NEW)
      .first();
    assert.deepEqual(row, { source: "signature", linked_by: "ingest" });
  });

  it("links to a closed issue without a fix only on the same version line", async () => {
    let out = await pull(await setup("0.9.7", null));
    assert.deepEqual(
      out.linked.map((l) => l.issue),
      [412],
    );
    assert.deepEqual(out.reports, []);
    out = await pull(await setup("0.10.0", null));
    assert.deepEqual(out.linked, []);
    assert.deepEqual(
      out.reports.map((r) => [r.report_id, r.regression_of]),
      [[NEW, null]],
      "a new line goes to triage",
    );
  });

  it("honors a member's exclusion from the closed issue", async () => {
    const db = await setup("0.9.3", "0.9.2");
    await db
      .prepare(
        "INSERT INTO report_issue (report_id, issue_number, source) VALUES (?, 412, 'excluded')",
      )
      .bind(NEW)
      .run();
    const out = await pull(db);
    assert.deepEqual(
      out.reports.map((r) => r.regression_of),
      [null],
    );
  });

  /** Adds a second closed issue tracking the same signature through a report of `version`. */
  async function closedIssue(
    db: D1Database,
    number: number,
    version: string,
    fixedIn: string | null,
  ): Promise<void> {
    const id = `${String(number).padStart(8, "0")}-0000-4000-8000-000000000000`;
    await db
      .prepare(
        "INSERT INTO issues (number, title, state, kind, created_at, updated_at, closed_at) VALUES (?, 'Again', 'closed', 'triage', 4, 5, 5)",
      )
      .bind(number)
      .run();
    await db
      .prepare(
        "INSERT INTO reports (report_id, object_key, received_at, version, signature) VALUES (?, ?, 2, ?, 'sig')",
      )
      .bind(id, `diagnostics/${version}/${id}.json`, version)
      .run();
    await db
      .prepare("INSERT INTO report_issue (report_id, issue_number, source) VALUES (?, ?, 'filed')")
      .bind(id, number)
      .run();
    if (fixedIn) {
      await db
        .prepare(
          "INSERT INTO issue_fix (issue_number, recorded_at, source, fixed_in, pr_number, merge_sha, recorded_by) VALUES (?, 6, 'release', ?, 430, ?, 'sync')",
        )
        .bind(number, fixedIn, SHA)
        .run();
    }
  }

  it("goes back to the closed issue with the newest fix", async () => {
    const db = await setup("0.9.9", "0.9.2");
    await closedIssue(db, 420, "0.9.3", "0.9.5");
    const out = await pull(db);
    assert.deepEqual(
      out.reports.map((r) => [
        r.regression_of?.issue,
        r.regression_of?.fixed_in,
        r.regression_of?.pr_number,
      ]),
      [[420, "0.9.5", 430]],
    );
    // Before the newer fix shipped, the older fix is the one that came back.
    const older = await setup("0.9.4", "0.9.2");
    await closedIssue(older, 420, "0.9.3", "0.9.5");
    assert.deepEqual(
      (await pull(older)).reports.map((r) => r.regression_of?.issue),
      [412],
    );
  });

  it("joins a closed regression issue on the line instead of filing another", async () => {
    // #420 was the regression issue for the 0.9 line and a member closed it
    // without a fix (not a regression after all); the next 0.9 report joins
    // it quietly rather than reopening the question with a new issue.
    const db = await setup("0.9.9", "0.9.2");
    await closedIssue(db, 420, "0.9.3", null);
    const out = await pull(db);
    assert.equal(out.regressions, 0);
    assert.deepEqual(out.reports, []);
    assert.deepEqual(out.linked, [{ report_id: NEW, issue: 420, state: "closed" }]);
    // A report from another line is still a regression of the fixed issue.
    const next = await setup("0.10.0", "0.9.2");
    await closedIssue(next, 420, "0.9.3", null);
    assert.deepEqual(
      (await pull(next)).reports.map((r) => r.regression_of?.issue),
      [412],
    );
  });
});

describe("GET /report?unfiled=1 against issues closed as duplicates", () => {
  const OLD = "11111111-1111-4111-8111-111111111111";
  const NEW = "22222222-2222-4222-8222-222222222222";

  /**
   * A database where a filed report of #1220 shares its signature with a
   * fresh report of `version`, and #1220 is closed as a duplicate of the
   * next issue given, that one of the one after it, and so on.
   */
  async function setup(
    version: string,
    issues: { number: number; state: string; duplicateOf?: number; kind?: string }[],
  ): Promise<D1Database> {
    const db = createD1();
    for (const i of issues)
      await db
        .prepare(
          "INSERT INTO issues (number, title, state, kind, created_at, updated_at, duplicate_of) VALUES (?, 'Slow', ?, ?, 1, 2, ?)",
        )
        .bind(i.number, i.state, i.kind ?? "triage", i.duplicateOf ?? null)
        .run();
    await db
      .prepare(
        "INSERT INTO report_issue (report_id, issue_number, source) VALUES (?, 1220, 'filed')",
      )
      .bind(OLD)
      .run();
    for (const [id, v] of [
      [OLD, "0.1.0"],
      [NEW, version],
    ] as const)
      await db
        .prepare(
          "INSERT INTO reports (report_id, object_key, received_at, version, signature) VALUES (?, ?, 1, ?, 'sig')",
        )
        .bind(id, `diagnostics/${v}/${id}.json`, v)
        .run();
    return db;
  }

  it("links a report to the open issue at the end of the duplicates", async () => {
    const one = await setup("0.1.0", [
      { number: 1220, state: "closed", duplicateOf: 1616 },
      { number: 1616, state: "open" },
    ]);
    assert.deepEqual([...(await linkBySignature(one, [NEW], 5))], [[NEW, 1616]]);
    assert.deepEqual(
      await one
        .prepare("SELECT issue_number, source FROM report_issue WHERE report_id = ?")
        .bind(NEW)
        .all()
        .then((r) => r.results),
      [{ issue_number: 1616, source: "signature" }],
    );
    const chain = await setup("0.1.0", [
      { number: 1220, state: "closed", duplicateOf: 1518 },
      { number: 1518, state: "closed", duplicateOf: 1616 },
      { number: 1616, state: "open" },
    ]);
    assert.deepEqual([...(await linkBySignature(chain, [NEW], 5))], [[NEW, 1616]]);
  });

  it("keeps the version line and a member's exclusion from the open issue", async () => {
    const issues = [
      { number: 1220, state: "closed", duplicateOf: 1616 },
      { number: 1616, state: "open" },
    ];
    const line = await setup("0.2.0", issues);
    assert.equal((await linkBySignature(line, [NEW], 5)).size, 0);
    const excluded = await setup("0.1.0", issues);
    await excluded
      .prepare(
        "INSERT INTO report_issue (report_id, issue_number, source) VALUES (?, 1616, 'excluded')",
      )
      .bind(NEW)
      .run();
    assert.equal((await linkBySignature(excluded, [NEW], 5)).size, 0);
    assert.equal(
      (await matchClosedBySignature(excluded, [NEW], 5)).linked.size,
      0,
      "nor does the closed duplicate take it",
    );
  });

  it("stays with a reopened issue, whatever it duplicated before", async () => {
    const db = await setup("0.1.0", [
      { number: 1220, state: "open", duplicateOf: 1616 },
      { number: 1616, state: "open" },
    ]);
    assert.deepEqual([...(await linkBySignature(db, [NEW], 5))], [[NEW, 1220]]);
  });

  it("goes back to the fixed issue a closed one duplicates", async () => {
    const issues = [
      { number: 1220, state: "closed", duplicateOf: 1616 },
      { number: 1616, state: "closed" },
    ];
    const fix =
      "INSERT INTO issue_fix (issue_number, recorded_at, source, fixed_in, recorded_by) VALUES (1616, 3, 'release', '0.1.2', 'sync')";
    const later = await setup("0.1.3", issues);
    await later.prepare(fix).run();
    assert.equal((await linkBySignature(later, [NEW], 5)).size, 0);
    const back = await matchClosedBySignature(later, [NEW], 5);
    assert.equal(back.regressions.get(NEW)?.issue, 1616);
    assert.equal(back.linked.size, 0);
    const older = await setup("0.1.1", issues);
    await older.prepare(fix).run();
    assert.deepEqual([...(await matchClosedBySignature(older, [NEW], 5)).linked], [[NEW, 1616]]);
  });

  it("stays with the closed issue when the other is unknown, the holding issue or a loop", async () => {
    for (const issues of [
      [{ number: 1220, state: "closed", duplicateOf: 99 }],
      [
        { number: 1220, state: "closed", duplicateOf: 1616 },
        { number: 1616, state: "open", kind: "fallback" },
      ],
      [
        { number: 1220, state: "closed", duplicateOf: 1616 },
        { number: 1616, state: "closed", duplicateOf: 1220 },
      ],
      [
        { number: 1220, state: "closed", duplicateOf: 1518 },
        { number: 1518, state: "closed", duplicateOf: 1616 },
        { number: 1616, state: "closed", duplicateOf: 1220 },
      ],
      [
        { number: 1220, state: "closed", duplicateOf: 1518 },
        { number: 1518, state: "closed", duplicateOf: 1616 },
        { number: 1616, state: "closed", duplicateOf: 1518 },
      ],
    ]) {
      const db = await setup("0.1.0", issues);
      assert.equal((await linkBySignature(db, [NEW], 5)).size, 0);
      assert.deepEqual([...(await matchClosedBySignature(db, [NEW], 5)).linked], [[NEW, 1220]]);
    }
  });
});

describe("queued ingestion", () => {
  it("resumes reconciliation by bucket name and admits the same file once", async () => {
    const db = createD1();
    const starts: unknown[] = [];
    const nextName = "diagnostics/2.0.0/page2";
    const file = {
      fileName: `diagnostics/2.0.0/${crypto.randomUUID()}.json`,
      fileId: "existing-id",
      action: "upload",
      contentLength: 100,
      uploadTimestamp: Date.now(),
    };
    globalThis.fetch = async (input, init) => {
      if (String(input).includes("b2_authorize_account"))
        return Response.json({ apiUrl: "https://b2.test", authorizationToken: "t" });
      assert.ok(String(input).includes("b2_list_file_names"));
      const request = JSON.parse(String(init?.body));
      starts.push(request.startFileName ?? null);
      assert.equal(request.maxFileCount, 100);
      return Response.json({
        files: [file],
        nextFileName: request.startFileName ? null : nextName,
      });
    };
    const ancient = {
      ...file,
      fileName: `diagnostics/2.0.0/${crypto.randomUUID()}.json`,
      fileId: "still-present",
      uploadTimestamp: 1,
    };
    await admit(db, [ancient], Date.now(), 1000);
    const env = { ...ENV, DASHBOARD_DB: db };
    const tasks: Promise<unknown>[] = [];
    const ctx = {
      waitUntil(task: Promise<unknown>) {
        tasks.push(task);
      },
    } as unknown as ExecutionContext;
    await worker.scheduled({} as ScheduledController, env, ctx);
    await Promise.all(tasks);
    await reconcileQueue(env, db);
    assert.deepEqual(starts, [null, nextName]);
    assert.equal(await db.prepare("SELECT COUNT(*) AS n FROM ingest_queue").first("n"), 2);
    assert.equal(
      await db
        .prepare("SELECT done FROM ingest_queue WHERE file_id = 'still-present'")
        .first("done"),
      0,
    );
  });

  it("passes over erased queue entries but retries transient download failures", async () => {
    const db = createD1();
    const env = { ...ENV, DASHBOARD_DB: db };
    const files = ["withdrawn", "available"].map((fileId) => ({
      fileName: `diagnostics/1.0.0/${crypto.randomUUID()}.json`,
      fileId,
      uploadTimestamp: Date.now(),
      contentLength: 20,
    }));
    await admit(db, files, Date.now(), 1000);
    let status = 503;
    stubFetch({
      b2_authorize_account: () =>
        Response.json({
          apiUrl: "https://b2.test",
          downloadUrl: "https://d.test",
          authorizationToken: "t",
        }),
      "fileId=withdrawn": () =>
        Response.json({ code: status === 400 ? "file_not_present" : "unavailable" }, { status }),
      "fileId=available": () => Response.json({ report_id: "remaining" }),
    });
    const pull = () =>
      worker.fetch(
        new Request("https://collector.test/report?queue=1&baseline_version=", {
          headers: { authorization: `Bearer ${KEY}` },
        }),
        env,
        CTX,
      );
    assert.equal((await pull()).status, 502);
    for (status of [404, 400]) {
      const res = await pull();
      assert.equal(res.status, 200);
      const answer = await res.json<ReportAnswer>();
      assert.equal(answer.examined, 2);
      assert.equal(answer.skipped_corrupt, 1);
      assert.deepEqual(
        answer.reports.map((r) => r.file_id),
        ["available"],
      );
      assert.ok(answer.queue_through);
    }
  });

  it("reads a bounded admission page, retries it until acknowledged, and never lists B2", async () => {
    const db = createD1();
    const env = { ...ENV, DASHBOARD_DB: db };
    const entries = Array.from({ length: PENDING_BATCH + 1 }, (_, i) => ({
      fileName: `diagnostics/1.0.0/${crypto.randomUUID()}.json`,
      fileId: `exact-${i}`,
      uploadTimestamp: Date.now() - i,
      contentLength: 10,
    }));
    await admit(db, entries, Date.now(), 1000);
    let downloads = 0;
    stubFetch({
      b2_authorize_account: () =>
        Response.json({
          apiUrl: "https://b2.test",
          downloadUrl: "https://d.test",
          authorizationToken: "t",
        }),
      b2_download_file_by_id: () => {
        downloads++;
        return Response.json({ report_id: "test" });
      },
    });
    const headers = { authorization: `Bearer ${KEY}` };
    const pull = async (): Promise<ReportAnswer> => {
      const res = await worker.fetch(
        new Request("https://collector.test/report?queue=1&unfiled=1&baseline_version=", {
          headers,
        }),
        env,
        CTX,
      );
      assert.equal(res.status, 200);
      return res.json<ReportAnswer>();
    };
    const first = await pull();
    assert.equal(first.count, PENDING_BATCH);
    assert.equal(first.examined, PENDING_BATCH);
    assert.equal(first.truncated, true);
    assert.equal(first.reports[0]?.file_id, "exact-0");
    assert.ok(first.queue_through);
    assert.equal((await pull()).queue_through, first.queue_through);
    // The sender withdraws the last delivered report while triage files the others.
    const terminal = entries[PENDING_BATCH - 1];
    assert.ok(terminal);
    const reportId = reportIdOf(terminal.fileName);
    assert.ok(reportId);
    await storeAccess(
      db,
      { report_id: reportId, object_key: terminal.fileName, created_at: Date.now() },
      "K7QM3XRDPW9TH2CF",
      3,
    );
    await markDeleted(db, reportId, Date.now());
    for (let attempt = 0; attempt < 2; attempt++) {
      const ack = await worker.fetch(
        new Request("https://collector.test/report/cursor?queue=1", {
          headers,
          method: "POST",
          body: JSON.stringify({ since: first.queue_through }),
        }),
        env,
        CTX,
      );
      assert.equal(ack.status, 200);
    }
    const last = await pull();
    assert.equal(last.count, 1);
    assert.equal(last.truncated, false);
    assert.equal(last.reports[0]?.file_id, `exact-${PENDING_BATCH}`);
    assert.equal(downloads, PENDING_BATCH * 2 + 1);
  });
});

describe("ingest cursor routes", () => {
  /**
   * Posts a cursor body with the report key.
   *
   * @param env - Worker bindings.
   * @param body - Request body.
   * @returns The answer.
   */
  function commit(env: Env, body: string): Promise<Response> {
    return worker.fetch(
      new Request("https://collector.test/report/cursor", {
        method: "POST",
        body,
        headers: { authorization: `Bearer ${KEY}`, "content-type": "application/json" },
      }),
      env,
      CTX,
    );
  }

  it("stores a later cursor, keeps it on an earlier one, and pulls from it", async () => {
    const env = { ...ENV, DASHBOARD_DB: createD1() };
    const later = { since: 1792831701483, after: "diagnostics/0.0.0-synthetic/b.json" };
    let res = await commit(env, JSON.stringify(later));
    assert.equal(res.status, 200);
    assert.deepEqual(await res.json<CursorAnswer>(), { ok: true, advanced: true, ...later });
    // A forced full pull ends earlier: the stored cursor stays.
    res = await commit(env, JSON.stringify({ since: 5, after: "" }));
    assert.deepEqual(await res.json<CursorAnswer>(), { ok: true, advanced: false, ...later });
    // Same time, later name: moves.
    res = await commit(
      env,
      JSON.stringify({ ...later, after: "diagnostics/0.0.0-synthetic/c.json" }),
    );
    assert.equal((await res.json<CursorAnswer>()).advanced, true);

    let listedFrom = false;
    stubFetch({
      b2_authorize_account: () =>
        Response.json({
          apiUrl: "https://b2.test",
          downloadUrl: "https://d.test",
          authorizationToken: "t",
        }),
      b2_list_file_names: () => {
        listedFrom = true;
        return Response.json({
          files: [
            {
              action: "upload",
              fileName: "diagnostics/0.0.0-synthetic/b.json",
              fileId: "1",
              uploadTimestamp: later.since,
            },
            {
              action: "upload",
              fileName: "diagnostics/0.0.0-synthetic/c.json",
              fileId: "2",
              uploadTimestamp: later.since,
            },
          ],
          nextFileName: null,
        });
      },
    });
    res = await worker.fetch(
      new Request("https://collector.test/report?cursor=stored&baseline_version=", {
        headers: { authorization: `Bearer ${KEY}` },
      }),
      env,
      CTX,
    );
    assert.equal(res.status, 200);
    const body = await res.json<ReportAnswer>();
    assert.ok(listedFrom);
    assert.equal(body.cursor_source, "stored");
    assert.equal(body.since, later.since);
    assert.equal(body.after, "diagnostics/0.0.0-synthetic/c.json");
    assert.equal(body.count, 0);
  });

  it("starts from the beginning with nothing stored, and an explicit since wins", async () => {
    const env = { ...ENV, DASHBOARD_DB: createD1() };
    await commit(env, JSON.stringify({ since: 99, after: "x" }));
    stubFetch({
      b2_authorize_account: () =>
        Response.json({
          apiUrl: "https://b2.test",
          downloadUrl: "https://d.test",
          authorizationToken: "t",
        }),
      b2_list_file_names: () => Response.json({ files: [], nextFileName: null }),
    });
    const get = (q: string, e: Env): Promise<Response> =>
      worker.fetch(
        new Request(`https://collector.test/report?${q}&baseline_version=`, {
          headers: { authorization: `Bearer ${KEY}` },
        }),
        e,
        CTX,
      );
    const fresh = await (
      await get("cursor=stored", { ...ENV, DASHBOARD_DB: createD1() })
    ).json<ReportAnswer>();
    assert.deepEqual([fresh.since, fresh.after, fresh.cursor_source], [0, "", "stored"]);
    const forced = await (await get("cursor=stored&since=0", env)).json<ReportAnswer>();
    assert.deepEqual([forced.since, forced.after, forced.cursor_source], [0, "", "query"]);
  });

  it("refuses a missing key, a malformed body and a missing database", async () => {
    const env = { ...ENV, DASHBOARD_DB: createD1() };
    const anon = await worker.fetch(
      new Request("https://collector.test/report/cursor", { method: "POST", body: '{"since":1}' }),
      env,
      CTX,
    );
    assert.equal(anon.status, 401);
    for (const bad of ['{"since":-1}', '{"since":1,"after":"a\\u0000"}', "x".repeat(2000), "[]"]) {
      assert.equal((await commit(env, bad)).status, 400, bad);
    }
    assert.equal((await commit(ENV, '{"since":1}')).status, 503);
    const stored = await worker.fetch(
      new Request("https://collector.test/report?cursor=stored", {
        headers: { authorization: `Bearer ${KEY}` },
      }),
      ENV,
      CTX,
    );
    assert.equal(stored.status, 503);
  });
});
