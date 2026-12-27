// Exercise the public submission route and its repair sweep against the migrated D1 database.
import assert from "node:assert/strict";
import { afterEach, it, vi } from "vitest";
import { createD1 } from "./test-support/d1.ts";
import type { Env } from "./env.ts";
import type { QueuedFile } from "./ingest-queue.ts";
import worker, { reconcileQueue, type ReportAnswer } from "./worker.ts";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** Hold the first uploads until every competing submission has reached B2. */
function stubBucket(simultaneous: number) {
  const objects = new Map<string, QueuedFile>();
  const bodies = new Map<string, string>();
  let release!: () => void;
  const uploaded = new Promise<void>((done) => {
    release = done;
  });
  vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    if (url.includes("b2_authorize_account"))
      return Response.json({
        apiUrl: "https://b2.test",
        downloadUrl: "https://b2.test",
        authorizationToken: "auth",
      });
    if (url.includes("b2_get_upload_url"))
      return Response.json({ uploadUrl: "https://b2.test/upload", authorizationToken: "up" });
    if (url.includes("b2_list_file_names")) {
      const files = [...objects.values()].sort((a, b) => a.fileName.localeCompare(b.fileName));
      return Response.json({
        files: files.map((f) => ({ ...f, action: "upload" })),
        nextFileName: null,
      });
    }
    if (url.includes("b2_download_file_by_id")) {
      const body = bodies.get(new URL(url).searchParams.get("fileId") ?? "");
      assert.ok(body);
      return new Response(body);
    }
    assert.equal(url, "https://b2.test/upload");
    const text = await new Response(init.body).text();
    const body = JSON.parse(text) as { report_id: string; received_at_unix_ms: number };
    const fileName = decodeURIComponent(new Headers(init.headers).get("X-Bz-File-Name") ?? "");
    assert.equal(fileName, `diagnostics/0.9.0/${body.report_id}.json`);
    const fileId = `version-${body.report_id}`;
    bodies.set(fileId, text);
    objects.set(body.report_id, {
      fileName,
      fileId,
      contentLength: new TextEncoder().encode(text).byteLength,
      uploadTimestamp: body.received_at_unix_ms,
    });
    if (objects.size >= simultaneous) release();
    await uploaded;
    return Response.json({ fileId });
  });
  return objects;
}

/** The foreground and sweep use separate allowances on the same D1 binding. */
function environment(db: D1Database): Env {
  return {
    DASHBOARD_DB: db,
    B2_KEY_ID: "id",
    B2_APPLICATION_KEY: "test-key",
    B2_BUCKET_ID: "bucket",
    INGEST_SUBMIT_DAILY_ROWS: "2",
    INGEST_REPAIR_DAILY_ROWS: "8",
  };
}

/** Wait for best-effort dashboard indexing as well as the synchronous queue and access writes. */
async function submit(env: Env) {
  const background: Promise<unknown>[] = [];
  const response = await worker.fetch(
    new Request("https://collector.test/submit", {
      method: "POST",
      body: JSON.stringify({
        version: "0.9.0",
        os: "linux",
        trigger: "cli_error",
        events: [],
        install_id: crypto.randomUUID(),
      }),
    }),
    env,
    {
      waitUntil: (p) => {
        background.push(p);
      },
    },
  );
  await Promise.all(background);
  const body = await response.json<{ report_id?: string; access_code?: string }>();
  return { status: response.status, body };
}

/** The exact reports that gained credentials or became visible on the dashboard. */
async function indexedAndAccessible(db: D1Database) {
  const reports = await db
    .prepare("SELECT report_id FROM reports ORDER BY report_id")
    .all<{ report_id: string }>();
  const access = await db
    .prepare("SELECT report_id FROM report_access ORDER BY report_id")
    .all<{ report_id: string }>();
  return [reports, access].map(({ results }) => results.map(({ report_id }) => report_id));
}

/** Measure real D1 batches and the database-wide change count across a refused request. */
async function withoutWrites(db: D1Database, attempt: () => Promise<void>) {
  // D1 reports its billed row writes per statement, including index maintenance.
  // The counter also observes standalone statements outside the admission batch.
  const changes = () => db.prepare("SELECT total_changes() AS n").first<number>("n");
  const before = await changes();
  assert.ok(before !== null && before > 0);
  const writeCosts: number[] = [];
  const batch = db.batch.bind(db);
  db.batch = async <T>(statements: D1PreparedStatement[]) => {
    const results = await batch<T>(statements);
    writeCosts.push(...results.map((r) => r.meta.rows_written));
    return results;
  };
  try {
    await attempt();
  } finally {
    db.batch = batch;
  }
  assert.ok(
    writeCosts.every((n) => n === 0),
    JSON.stringify(writeCosts),
  );
  assert.equal(await changes(), before);
}

it("admits only two concurrent submissions and repairs the remaining B2 versions without indexing them", async () => {
  const db = createD1();
  const env = environment(db);
  const objects = stubBucket(5);
  const answers = await Promise.all(Array.from({ length: 5 }, () => submit(env)));
  assert.deepEqual(answers.map((a) => a.status).sort(), [201, 201, 429, 429, 429]);
  assert.equal(objects.size, 5);
  const accepted = answers
    .filter((a) => a.status === 201)
    .map(({ body }) => {
      assert.ok(body.report_id && body.access_code);
      return body.report_id;
    })
    .sort();
  assert.deepEqual(await indexedAndAccessible(db), [accepted, accepted]);
  const queue = () =>
    db
      .prepare("SELECT object_key, file_id FROM ingest_queue ORDER BY object_key")
      .all<{ object_key: string; file_id: string }>();
  const receipts = (ids: string[]) =>
    ids.map((id) => {
      const file = objects.get(id);
      assert.ok(file);
      return { object_key: file.fileName, file_id: file.fileId };
    });
  assert.deepEqual((await queue()).results, receipts(accepted));

  await withoutWrites(db, async () => {
    const refused = await Promise.all([submit(env), submit(env)]);
    assert.deepEqual(
      refused.map((a) => a.status),
      [429, 429],
    );
  });
  // The quota was already spent, so neither reached the bucket.
  assert.equal(objects.size, 5);
  await reconcileQueue(env, db);
  assert.deepEqual((await queue()).results, receipts([...objects.keys()].sort()));
  assert.deepEqual(await indexedAndAccessible(db), [accepted, accepted]);
});

it("rolls back failed D1 admission and preserves its B2 upload for repair", async () => {
  const db = createD1();
  const env = environment(db);
  const objects = stubBucket(1);
  await db
    .prepare(
      "CREATE TRIGGER refuse_test_admission BEFORE INSERT ON ingest_queue BEGIN SELECT RAISE(ABORT, 'test admission failure'); END",
    )
    .run();
  const failed = await submit(env);
  assert.equal(failed.status, 503);
  assert.equal(objects.size, 1);
  assert.deepEqual(await indexedAndAccessible(db), [[], []]);
  assert.equal(
    await db.prepare("SELECT used FROM ingest_daily WHERE lane = 'submit'").first<number>("used"),
    0,
  );
  await db.prepare("DROP TRIGGER refuse_test_admission").run();
  assert.equal((await submit(env)).status, 201);
  assert.equal((await submit(env)).status, 201);
  await reconcileQueue(env, db);
  const queue = await db
    .prepare("SELECT file_id FROM ingest_queue ORDER BY file_id")
    .all<{ file_id: string }>();
  assert.deepEqual(
    queue.results.map((r) => r.file_id),
    [...objects.values()].map((f) => f.fileId).sort(),
  );
});

it("makes no D1 writes when the first submission arrives with its allowance disabled", async () => {
  const db = createD1();
  const env = { ...environment(db), INGEST_SUBMIT_DAILY_ROWS: "0" };
  const objects = stubBucket(1);
  await withoutWrites(db, async () => {
    assert.equal((await submit(env)).status, 429);
  });
  assert.equal(objects.size, 0);
  assert.equal(await db.prepare("SELECT COUNT(*) AS n FROM install_salts").first<number>("n"), 0);
  assert.deepEqual(await indexedAndAccessible(db), [[], []]);
});

it("delivers only a report the current acknowledgement allowance can complete", async () => {
  const db = createD1();
  const key = "k".repeat(32);
  const env = { ...environment(db), REPORT_API_KEY: key };
  stubBucket(1);
  const first = await submit(env);
  const next = await submit(env);
  assert.equal(first.status, 201);
  assert.equal(next.status, 201);
  const headers = { Authorization: `Bearer ${key}` };
  const context = { waitUntil() {} };
  const view = { ...env, INGEST_SUBMIT_DAILY_ROWS: "0", INGEST_REPAIR_DAILY_ROWS: "0" };
  const pull = () =>
    worker.fetch(
      new Request("https://collector.test/report?queue=1&baseline_version=", { headers }),
      view,
      context,
    );
  assert.equal((await pull()).status, 429);
  view.INGEST_SUBMIT_DAILY_ROWS = "1";
  async function readOne(reportId: string | undefined) {
    const response = await pull();
    assert.equal(response.status, 200);
    const page = await response.json<ReportAnswer>();
    assert.equal(page.examined, 1);
    assert.deepEqual(
      page.reports.map((r) => r.report_id),
      [reportId],
    );
    assert.ok(page.queue_through);
    return page.queue_through;
  }
  const through = await readOne(first.body.report_id);
  const ack = await worker.fetch(
    new Request("https://collector.test/report/cursor?queue=1", {
      method: "POST",
      headers,
      body: JSON.stringify({ since: through, after: "" }),
    }),
    view,
    context,
  );
  assert.equal(ack.status, 200);
  assert.equal((await pull()).status, 429);
  vi.spyOn(Date, "now").mockReturnValue(Date.now() + 86_400_000);
  await readOne(next.body.report_id);
});
