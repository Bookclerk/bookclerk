// MCP POSTs: seed corpus replay and seeded mutation fuzzing.
//
// The body and its standard headers are untrusted input (fuzzing ADR
// decision 6). parseMcpRequest must agree with an independent reading of
// the 2026-07-28 Streamable HTTP rules: what it accepts as a call, what
// it treats as a notification, and the error code and status of each
// refusal.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  headerValue,
  MAX_MCP_BODY,
  MCP_VERSION,
  parseMcpRequest,
  type McpHeaders,
} from "./mcp-request.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "{",
  "}",
  ":",
  "null",
  "1.5",
  '"2.0"',
  '"id"',
  '"method"',
  '"params"',
  '"_meta"',
  '"tools/call"',
  '"tools/list"',
  '"2025-11-25"',
  '"name"',
  '"arguments"',
  "[]",
];

/** What the oracle expects. */
type Expected =
  | { kind: "call"; method: string; tool?: string }
  | { kind: "notification" }
  | { kind: "error"; code: number; status: number };

/**
 * The independent reading.
 *
 * @param body - The body.
 * @param h - Headers, already decoded.
 * @returns The expected outcome.
 */
function oracle(body: string, h: McpHeaders): Expected {
  const err = (code: number, status = 400): Expected => ({ kind: "error", code, status });
  if (body.length > MAX_MCP_BODY) return err(-32600);
  let v: unknown;
  try {
    v = JSON.parse(body);
  } catch {
    return err(-32700);
  }
  const obj = (x: unknown): x is Record<string, unknown> =>
    Object.prototype.toString.call(x) === "[object Object]";
  if (!obj(v)) return err(-32600);
  const hasId = Object.hasOwn(v, "id") && v["id"] !== undefined;
  const id = v["id"];
  const idOk = typeof id === "string" || (typeof id === "number" && Number.isSafeInteger(id));
  if (v["jsonrpc"] !== "2.0" || typeof v["method"] !== "string" || (hasId && !idOk))
    return err(-32600);
  const params = v["params"];
  if (params !== undefined && !obj(params)) return err(-32600);
  if (h.method !== v["method"]) return err(-32020);
  if (!hasId) return { kind: "notification" };
  const meta = params?.["_meta"];
  if (!obj(meta)) return err(-32602);
  const version = meta["io.modelcontextprotocol/protocolVersion"];
  if (typeof version !== "string" || !obj(meta["io.modelcontextprotocol/clientCapabilities"]))
    return err(-32602);
  if (h.version !== version) return err(-32020);
  if (version !== MCP_VERSION) return err(-32022);
  const method = v["method"];
  if (!["server/discover", "tools/list", "tools/call"].includes(method)) return err(-32601, 404);
  if (method !== "tools/call") return { kind: "call", method };
  const name = params?.["name"];
  if (typeof name !== "string") return err(-32602);
  if (h.name !== name) return err(-32020);
  const args = params?.["arguments"];
  if (args !== undefined && !obj(args)) return err(-32602);
  return { kind: "call", method, tool: name };
}

/**
 * Headers that agree with a body when it parses, so mutations reach past
 * the header checks.
 *
 * @param body - The body.
 * @returns Matching headers, or all null.
 */
function agreeing(body: string): McpHeaders {
  try {
    const v = JSON.parse(body) as Record<string, unknown>;
    const p = (v["params"] ?? {}) as Record<string, unknown>;
    const meta = (p["_meta"] ?? {}) as Record<string, unknown>;
    const str = (x: unknown): string | null => (typeof x === "string" ? x : null);
    return {
      method: str(v["method"]),
      name: str(p["name"]),
      version: str(meta["io.modelcontextprotocol/protocolVersion"]),
    };
  } catch {
    return { method: null, name: null, version: null };
  }
}

/**
 * Checks one POST against the oracle.
 *
 * @param body - The body.
 * @param headers - Its headers.
 * @param label - Name for failures.
 */
function check(body: string, headers: McpHeaders, label: string): void {
  const got = parseMcpRequest(body, headers);
  const want = oracle(body, {
    method: headerValue(headers.method),
    name: headerValue(headers.name),
    version: headerValue(headers.version),
  });
  assert.equal(got.kind, want.kind, label);
  if (got.kind === "error" && want.kind === "error") {
    assert.equal(got.error.code, want.code, `${label}: code`);
    assert.equal(got.status, want.status, `${label}: status`);
  }
  if (got.kind === "call" && want.kind === "call") {
    assert.equal(got.method, want.method, `${label}: method`);
    assert.equal(got.tool, want.tool, `${label}: tool`);
  }
}

describe("parseMcpRequest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("mcp_request")) {
      assert.equal(parseMcpRequest(text, agreeing(text)).kind, "call", `${name} is accepted`);
      check(text, agreeing(text), name);
    }
  });

  it("compares headers after base64 decoding and refuses each mismatch", () => {
    const [, call] = seeds("mcp_request").find(([n]) => n === "call.json") ?? ["", ""];
    const h = agreeing(call);
    const b64 = (s: string) => `=?base64?${btoa(s)}?=`;
    assert.equal(parseMcpRequest(call, { ...h, name: b64("search_names") }).kind, "call");
    for (const bad of [
      { ...h, method: null },
      { ...h, name: "other" },
      { ...h, version: "2025-11-25" },
      { ...h, name: "=?base64?!!?=" },
    ]) {
      const got = parseMcpRequest(call, bad);
      assert.ok(got.kind === "error" && got.error.code === -32020);
    }
    assert.equal(headerValue("=?base64?/w==?="), null, "invalid UTF-8");
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("mcp_request");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const body = mutate(rand, text, FRAGMENTS);
      check(body, rand() < 0.8 ? agreeing(body) : agreeing(text), `${name} seed ${s}`);
    }
  });
});
