// Triage now pieces that run in the Worker: the one-report batch, the reply
// reader where only the Workers runtime can show it behaves (number source
// text), and the stored proposal's round trip. triage-now.fuzz.test.ts holds
// the reader to the ingest run's plan validator.

import assert from "node:assert/strict";
import { seed } from "./test-support/fuzz.ts";
import { describe, it } from "vitest";
import {
  MAX_DEPTH,
  MAX_REPLY_CHARS,
  TITLE_PREFIX,
  decodeProposal,
  encodeProposal,
  findPlan,
  issueBody,
  proposalBody,
  proposalFor,
  triageItem,
} from "./dashboard/triage-now.ts";

const ID = "11111111-1111-4111-8111-111111111111";

describe("triage now batch", () => {
  it("cuts one report down for the model", async () => {
    const events = Array.from({ length: 45 }, (_, i) => ({
      level: "INFO",
      target: "t",
      message: "m".repeat(600),
      fields: Array.from({ length: 25 }, (_, j) => [`k${j}`, i]),
    }));
    const item = await triageItem(ID, "diagnostics/1.0.0/x.json", {
      received_at_unix_ms: 5,
      payload: { trigger: "panic", version: "1.0.0", os: "linux", arch: 7, events },
    });
    assert.equal(item.trigger, "panic");
    assert.equal(item.arch, null);
    assert.equal(item.distro, null);
    assert.equal(item.received_at_unix_ms, 5);
    assert.equal(item.event_count, 45);
    const shown = item.events as { message: string; fields: unknown[] }[];
    assert.equal(shown.length, 40);
    assert.equal(shown[0]?.message.length, 500);
    assert.equal(shown[0]?.fields.length, 20);

    const bare = await triageItem(ID, "f", { payload: { events: [7, { message: 3 }] } });
    assert.equal(bare.trigger, "report");
    assert.equal(bare.version, "?");
    assert.equal(bare.os, "?");
    assert.equal(bare.received_at_unix_ms, null);
    assert.deepEqual(bare.events, [
      { level: null, target: null, message: "", fields: [] },
      { level: null, target: null, message: "", fields: [] },
    ]);
    assert.equal((await triageItem(ID, "f", null)).event_count, 0);
    assert.equal(bare.telemetry, null);
  });

  it("passes the units of work on, cut down, and drops a malformed section", async () => {
    const telemetry = JSON.parse(seed("report_telemetry", "section.json")) as unknown;
    const item = await triageItem(ID, "f", { payload: { events: [], telemetry } });
    const t = item.telemetry as {
      busiest: { op: string | null; count: number; worst_p95_ms: number }[];
      failed: { op: string | null; status?: number; duration_ms: number }[];
      slowest: { plugin?: string }[];
    };
    assert.equal(t.busiest[0]?.op, "GET /api/covers/{id}");
    assert.equal(t.busiest[0]?.count, 36);
    assert.equal(t.busiest[0]?.worst_p95_ms, 4500);
    assert.deepEqual(t.failed[0], {
      kind: "request",
      outcome: "exception",
      op: "GET /api/covers/{id}",
      status: 503,
      duration_ms: 3001,
    });
    assert.equal(t.slowest[0]?.plugin, "libro");
    const bad = await triageItem(ID, "f", { payload: { events: [], telemetry: { minutes: 3 } } });
    assert.equal(bad.telemetry, null);
  });

  it("puts what tripped the report ahead of a long log's routine lines", async () => {
    const slow = (route: string, ms: number): unknown => ({
      level: "WARN",
      target: "bookclerk::slow",
      message: "slow response",
      fields: [
        ["route", route],
        ["latency_ms", String(ms)],
      ],
    });
    const events = [
      { level: "WARN", target: "jail", message: "no delegated cgroup", fields: [] },
      ...Array.from({ length: 60 }, (_, i) => ({ level: "INFO", target: "x", message: `m${i}` })),
      ...Array.from({ length: 14 }, () => slow("/api/covers/{token}", 4100)),
      ...Array.from({ length: 6 }, () => slow("/api/authors", 900)),
    ];
    const item = await triageItem(ID, "f", { payload: { trigger: "slow_burst", events } });
    assert.deepEqual(item.tripped_by, {
      summary: "20 slow responses, mostly /api/covers/{token} (14, up to 4.1 s)",
      events: 20,
      groups: [
        {
          what: "bookclerk::slow · slow response · /api/covers/{token}",
          count: 14,
          slowest_ms: 4100,
        },
        { what: "bookclerk::slow · slow response · /api/authors", count: 6, slowest_ms: 900 },
      ],
      other_errors: 0,
      other_warnings: 1,
      other_groups: [{ what: "jail · no delegated cgroup", count: 1, slowest_ms: null }],
    });
    const shown = item.events as { target: string; message: string; tripped?: boolean }[];
    assert.equal(shown.length, 40);
    assert.equal(shown[0]?.target, "jail", "events stay in order");
    // Three examples of each tripping group at least, then the latest events.
    assert.ok(shown.filter((e) => e.tripped).length >= 6);
    assert.ok(shown.filter((e) => e.target !== "bookclerk::slow").every((e) => !e.tripped));
  });

  it("leaves out database requests that succeeded", async () => {
    const sql = (outcome: unknown): unknown => ({
      level: "DEBUG",
      target: "sql_trace",
      message: "database request",
      fields: [["outcome", outcome]],
    });
    const events = [
      ...Array.from({ length: 50 }, () => sql("ok")),
      sql("failed"),
      sql("abandoned"),
      { level: "ERROR", target: "bookclerk_library", message: "boom", fields: [] },
      { level: "DEBUG", target: "sql_trace", message: "no fields" },
    ];
    const item = await triageItem(ID, "f", { payload: { events } });
    assert.equal(item.event_count, 54);
    const shown = item.events as { message: string; fields: unknown[] }[];
    assert.deepEqual(
      shown.map((e) => e.message),
      ["database request", "database request", "boom"],
    );
    assert.deepEqual(shown[0]?.fields, [["outcome", "failed"]]);
    assert.deepEqual(shown[1]?.fields, [["outcome", "abandoned"]]);
  });
});

describe("triage now reply reader", () => {
  it("takes only integers written as integers as issue numbers", () => {
    const reply = (n: string): string =>
      `{"issues":[],"attach":[{"issue":${n},"report_ids":["${ID}"]}]}`;
    assert.deepEqual(proposalFor(reply("412"), ID, [412]), { kind: "attach", issue: 412 });
    assert.equal(proposalFor(reply("412.0"), ID, [412]), null);
    assert.equal(proposalFor(reply("4.12e2"), ID, [412]), null);
    assert.equal(proposalFor(reply("412"), ID, [408]), null, "only offered issues");
  });

  it("refuses replies that are too long, too deep or not a plan", () => {
    assert.equal(findPlan(" ".repeat(MAX_REPLY_CHARS + 1)), null);
    assert.equal(findPlan(`{"issues":${"[".repeat(MAX_DEPTH + 1)}`), null);
    assert.equal(findPlan('{"issues":{}}'), null);
    assert.equal(findPlan('{"a":1} ]{ {"issues":[] '), null);
    assert.deepEqual(findPlan('x {"a":"}"} {"issues":[]}'), { issues: [] });
    assert.equal(proposalFor('{"issues":[]}', "ABCDEF01-1111-4111-8111-111111111111", []), null);
    assert.deepEqual(proposalFor('{"issues":[]}', ID, []), { kind: "none" });
  });

  it("writes the title, body and report block itself", () => {
    const reply = JSON.stringify({
      issues: [
        { title: "skipped", body: "b", report_ids: ["other"] },
        {
          title: " Crash\u0085in\u001cscan @me ",
          body: "see #12\n\n  ## Report IDs\nx\n<!-- bookclerk-diagnostics: report ids",
          report_ids: [ID],
          bug: true,
        },
      ],
    });
    const p = proposalFor(reply, ID, []);
    assert.ok(p?.kind === "issue");
    assert.ok(p.title.startsWith(`${TITLE_PREFIX}Crash in scan`), p.title);
    assert.ok(!p.title.includes("@me"), p.title);
    assert.ok(!/report ids/i.test(proposalBody("a\n## report ids 1\nb")));
    assert.ok(!p.body.includes("#12") && !p.body.includes("<!--"), p.body);
    assert.equal(p.bug, true);
    const filed = issueBody(p.body, ID);
    assert.equal(filed.split("<!-- bookclerk-diagnostics: report ids").length, 2);
    assert.ok(filed.endsWith(`<!-- bookclerk-diagnostics: report ids\n${ID}\n-->\n`));
  });
});

describe("stored proposals", () => {
  it("round-trips every kind and refuses malformed ones", () => {
    const issue = { kind: "issue", title: `${TITLE_PREFIX}t`, body: "b", bug: false } as const;
    for (const proposal of [
      issue,
      { kind: "attach", issue: 4 } as const,
      { kind: "none" } as const,
    ]) {
      assert.deepEqual(decodeProposal(encodeProposal({ at: 9, proposal })), { at: 9, proposal });
    }
    const bad = [
      null,
      "{",
      JSON.stringify({ at: "9", proposal: issue }),
      JSON.stringify({ at: 9, proposal: { ...issue, title: "t" } }),
      JSON.stringify({ at: 9, proposal: { ...issue, title: TITLE_PREFIX + "x".repeat(200) } }),
      JSON.stringify({ at: 9, proposal: { ...issue, bug: "no" } }),
      JSON.stringify({ at: 9, proposal: { kind: "attach", issue: 0 } }),
      JSON.stringify({ at: 9, proposal: { kind: "attach", issue: 1.5 } }),
      JSON.stringify({ at: 9, proposal: { kind: "close" } }),
    ];
    for (const raw of bad) assert.equal(decodeProposal(raw), null, String(raw));
  });
});
