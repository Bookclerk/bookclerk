// The MCP request parser and the tool argument parser (fuzzing ADR decision
// 6): seed corpus replay and seeded mutation of whole HTTP requests
// (`corpus/mcp_request/`) and of tool arguments (`corpus/tool_args/`).
//
// - parseMcpRequest decides what an agent's POST runs, or which error it
//   gets. The oracle is a table of the transport rules written out again
//   from the spec, compared on kind, HTTP status, error code and id; the
//   message must come from a fixed list, so request text is never echoed.
// - parseToolArgs decides the arguments a tool runs with. The oracle is a
//   small JSON Schema validator over the tool's published inputSchema, so
//   an agent that follows the schema is never refused and the server never
//   accepts what the schema rules out.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import {
  LEGACY_VERSIONS,
  MAX_ID_CHARS,
  MAX_REQUEST_CHARS,
  META_CAPABILITIES,
  META_VERSION,
  MODERN_VERSIONS,
  parseMcpRequest,
  type McpHttpInput,
  type McpRequest,
} from "./mcp-protocol.ts";
import { TOOL_NAMES, TOOLS, isArgError, parseToolArgs, toolDefinition } from "./mcp-tools.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

const SELF = "https://diagnostics.example.test";

/** Every error message the parser may give: none carries request text. */
const MESSAGES = new Set([
  "Use POST",
  "Origin not allowed",
  "Content-Type must be application/json",
  "Accept must allow application/json",
  "Request body too large",
  "Parse error",
  "Batches are not supported",
  "Invalid request",
  "Invalid request id",
  "params must be an object",
  "protocolVersion is required",
  "name must be a tool name",
  "Unknown tool",
  "arguments must be an object",
  "Unknown cursor",
  `params._meta must name ${META_VERSION}`,
  "Unsupported protocol version",
  `params._meta must carry ${META_CAPABILITIES}`,
  "MCP-Protocol-Version must match params._meta",
  "Mcp-Method must match the method",
  "Mcp-Name must match the tool name",
  "Method not found",
  "Unsupported MCP-Protocol-Version",
]);

/** What the oracle expects: the fields compared. */
type Want = { kind: string; status?: number; code?: number; id?: string | number | null };

/** Whether a value is a plain JSON object. */
const plain = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** The media type of a header: before any `;`, ASCII spaces trimmed, lowercase. */
const media = (v: string): string =>
  (v.split(";")[0] ?? "").replace(/^[ \t]+|[ \t]+$/g, "").toLowerCase();

/**
 * Oracle: the transport rules, as a sequence of checks.
 *
 * @param i - Request.
 * @returns The expected decision.
 */
function expected(i: McpHttpInput): Want {
  const err = (status: number, code: number, id: string | number | null = null): Want => ({
    kind: "error",
    status,
    code,
    id,
  });
  if (i.method !== "POST") return err(405, -32600);
  if (i.origin !== null && i.origin !== SELF) return err(403, -32600);
  if (i.contentType === null || media(i.contentType) !== "application/json")
    return err(415, -32600);
  if (
    i.accept !== null &&
    !i.accept
      .split(",")
      .some((p) => ["application/json", "application/*", "*/*"].includes(media(p)))
  ) {
    return err(406, -32600);
  }
  if (i.body.length > MAX_REQUEST_CHARS) return err(413, -32600);
  let msg: unknown;
  try {
    msg = JSON.parse(i.body);
  } catch {
    return err(400, -32700);
  }
  if (!plain(msg) || msg.jsonrpc !== "2.0" || typeof msg.method !== "string")
    return err(400, -32600);
  const method = msg.method;
  let id: string | number | undefined;
  if ("id" in msg) {
    const v = msg.id;
    if (typeof v === "string" && v.length <= MAX_ID_CHARS) id = v;
    else if (typeof v === "number" && Number.isInteger(v) && Math.abs(v) <= Number.MAX_SAFE_INTEGER)
      id = v;
    else return err(400, -32600);
  }
  const params = "params" in msg ? msg.params : {};
  if (!plain(params)) return err(400, -32602, id ?? null);
  if (id === undefined) return { kind: "notification" };
  if (method === "initialize") {
    return typeof params.protocolVersion === "string"
      ? { kind: "initialize", id }
      : err(400, -32602, id);
  }
  const meta = params._meta;
  const metaVersion = plain(meta) && META_VERSION in meta ? meta[META_VERSION] : undefined;
  const modern: readonly string[] = MODERN_VERSIONS;
  const legacy: readonly string[] = LEGACY_VERSIONS;
  const call = (status: number): Want | null => {
    const name = params.name;
    if (typeof name !== "string" || !TOOL_NAMES.has(name)) return err(status, -32602, id);
    if ("arguments" in params && !plain(params.arguments)) return err(status, -32602, id);
    return null;
  };
  if (modern.includes(i.protocolVersion ?? "") || metaVersion !== undefined) {
    if (typeof metaVersion !== "string") return err(400, -32602, id);
    if (!modern.includes(metaVersion)) return err(400, -32022, id);
    if (!plain(meta) || !plain(meta[META_CAPABILITIES])) return err(400, -32602, id);
    if (i.protocolVersion !== metaVersion || i.mcpMethod !== method) return err(400, -32020, id);
    if (method === "server/discover") return { kind: "discover", id };
    if (method === "tools/list")
      return "cursor" in params ? err(400, -32602, id) : { kind: "list", id };
    if (method === "tools/call") {
      const bad = call(400);
      if (bad) return bad;
      return i.mcpName === params.name ? { kind: "call", id } : err(400, -32020, id);
    }
    return err(404, -32601, id);
  }
  if (i.protocolVersion !== null && !legacy.includes(i.protocolVersion))
    return err(400, -32600, id);
  if (method === "ping") return { kind: "ping", id };
  if (method === "tools/list")
    return "cursor" in params ? err(200, -32602, id) : { kind: "list", id };
  if (method === "tools/call") return call(200) ?? { kind: "call", id };
  return err(200, -32601, id);
}

/**
 * The compared fields of a decision.
 *
 * @param d - Decision.
 * @returns Its kind, status, code and id.
 */
function summary(d: McpRequest): Want {
  if (d.kind === "error") return { kind: d.kind, status: d.status, code: d.code, id: d.id };
  if (d.kind === "notification") return { kind: d.kind };
  return { kind: d.kind, id: d.id };
}

/**
 * Checks one request.
 *
 * @param input - Request.
 * @param label - Name for failure messages.
 */
function checkRequest(input: McpHttpInput, label: string): void {
  const got = parseMcpRequest(input, TOOL_NAMES);
  assert.deepEqual(summary(got), expected(input), label);
  if (got.kind === "error") {
    assert.ok(MESSAGES.has(got.message), `${label}: message ${got.message}`);
    if (got.data !== undefined) assert.deepEqual(Object.keys(got.data), ["supported"], label);
  }
  if (got.kind === "call") {
    assert.ok(TOOL_NAMES.has(got.name), label);
    assert.ok(plain(got.args), label);
  }
}

/** Header values the mutation swaps in. */
const HEADERS: Record<keyof Omit<McpHttpInput, "body" | "selfOrigin">, (string | null)[]> = {
  method: ["POST", "GET", "DELETE", "post"],
  origin: [null, SELF, "https://evil.example", "null", `${SELF}/`],
  contentType: [
    null,
    "application/json",
    "Application/JSON; charset=utf-8",
    "text/plain",
    "application/json5",
    "",
  ],
  accept: [
    null,
    "application/json, text/event-stream",
    "text/event-stream",
    "*/*",
    "application/*;q=0.1",
    "",
  ],
  protocolVersion: [null, "2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2099-01-01", ""],
  mcpMethod: [null, "tools/call", "tools/list", "server/discover", "ping"],
  mcpName: [null, "get_report", "list_reports", "list_sealed", "Get_Report"],
};

/** Body fragments the mutation splices in. */
const BODY_FRAGMENTS = [
  "{",
  "}",
  "[",
  "]",
  ",",
  ":",
  '"',
  "null",
  "true",
  "1e400",
  "-0",
  "9007199254740993",
  '"id":',
  '"id":null,',
  '"params":',
  '"params":[],',
  '"method":',
  '"jsonrpc":"2.0",',
  '"jsonrpc":"1.0",',
  '"_meta":{},',
  `"${META_VERSION}":"2026-07-28",`,
  `"${META_VERSION}":"2025-06-18",`,
  `"${META_CAPABILITIES}":{},`,
  `"${META_CAPABILITIES}":[],`,
  '"name":"list_sealed",',
  '"name":"__proto__",',
  '"arguments":null,',
  '"cursor":"1",',
  '"protocolVersion":"2025-06-18",',
  '"tools/call"',
  '"tools/list"',
  '"server/discover"',
  '"initialize"',
  '"ping"',
  "\\u0000",
  "\u2028",
];

/**
 * Parses a request seed.
 *
 * @param text - Seed JSON.
 * @returns The request.
 */
function request(text: string): McpHttpInput {
  const r = JSON.parse(text) as Omit<McpHttpInput, "selfOrigin">;
  return { ...r, selfOrigin: SELF };
}

describe("MCP request parser", () => {
  it("decides the seeds as documented", () => {
    const d = (name: string): McpRequest =>
      parseMcpRequest(request(seed("mcp_request", name)), TOOL_NAMES);
    assert.equal(d("discover.json").kind, "discover");
    const call = d("modern_call.json");
    assert.ok(call.kind === "call" && call.generation === "modern" && call.name === "get_report");
    assert.equal(d("legacy_call.json").kind, "call");
    assert.ok(d("initialize.json").kind === "initialize");
    assert.equal(d("notification.json").kind, "notification");
    const unsupported = d("modern_unsupported.json");
    assert.ok(unsupported.kind === "error" && unsupported.code === -32022);
    const unknown = d("legacy_unknown_tool.json");
    assert.ok(unknown.kind === "error" && unknown.message === "Unknown tool");
    for (const [name, status] of [
      ["batch.json", 400],
      ["bad_json.json", 400],
      ["foreign_origin.json", 403],
      ["get_method.json", 405],
      ["text_plain.json", 415],
      ["sse_only.json", 406],
      ["response_object.json", 400],
      ["float_id.json", 400],
      ["modern_name_mismatch.json", 400],
    ] as const) {
      const got = d(name);
      assert.ok(got.kind === "error" && got.status === status, name);
    }
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("mcp_request").map(([name, text]): [string, McpHttpInput] => [
      name,
      request(text),
    ]);
    for (const [name, input] of all) checkRequest(input, name);
    checkRequest(
      { ...request(seed("mcp_request", "ping.json")), body: " ".repeat(MAX_REQUEST_CHARS + 1) },
      "oversized",
    );
    const rand = rng(20261210);
    const keys = Object.keys(HEADERS) as (keyof typeof HEADERS)[];
    for (let n = 0; n < 6000; n++) {
      const base = { ...choose(rand, all)[1] };
      if (rand() < 0.3) {
        const key = choose(rand, keys);
        const value = choose(rand, HEADERS[key]);
        if (key === "method") base.method = value ?? "POST";
        else base[key] = value;
      }
      if (rand() < 0.8) base.body = mutate(rand, base.body, BODY_FRAGMENTS);
      checkRequest(base, `iteration ${n}: ${JSON.stringify(base).slice(0, 400)}`);
    }
  });
});

/** The parts of JSON Schema the tool input schemas use. */
type Schema = {
  type?: string;
  properties?: Record<string, Schema>;
  required?: string[];
  additionalProperties?: boolean;
  pattern?: string;
  enum?: unknown[];
  minimum?: number;
  maximum?: number;
};

/**
 * Oracle: whether a value satisfies a schema.
 *
 * @param s - Schema.
 * @param v - Value.
 * @returns True when valid.
 */
function valid(s: Schema, v: unknown): boolean {
  if (s.enum !== undefined && !s.enum.includes(v)) return false;
  switch (s.type) {
    case "object": {
      if (!plain(v)) return false;
      const props = s.properties ?? {};
      if ((s.required ?? []).some((k) => !Object.hasOwn(v, k))) return false;
      return Object.entries(v).every(([k, x]) => {
        const p = Object.hasOwn(props, k) ? props[k] : undefined;
        return p === undefined ? s.additionalProperties !== false : valid(p, x);
      });
    }
    case "string":
      return (
        typeof v === "string" && (s.pattern === undefined || new RegExp(s.pattern, "u").test(v))
      );
    case "integer":
      return (
        typeof v === "number" &&
        Number.isInteger(v) &&
        (s.minimum === undefined || v >= s.minimum) &&
        (s.maximum === undefined || v <= s.maximum)
      );
    default:
      return true;
  }
}

/** Values the argument mutation tries. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  -0,
  1,
  -1,
  14,
  25,
  50,
  51,
  90,
  91,
  200,
  201,
  1000,
  1001,
  1.5,
  999_999,
  1_000_000,
  999_999_999,
  1_000_000_000,
  Number.MAX_SAFE_INTEGER,
  2 ** 53,
  "",
  "0",
  "25",
  "100000",
  "100001",
  "007",
  "-1",
  "all",
  "installs",
  "demo",
  "needs",
  "seen",
  "noise",
  "fuzz-crashes",
  "fuzz-triage",
  "0.9.1",
  "0.9.1\n",
  "linux x86_64",
  "linux  x86_64",
  "0123456789abcdef",
  "0123456789ABCDEF",
  "7c1e4a90-2b6f-4d0e-9a51-3f8e2d61b0c4",
  "d2b80f13-0000-4000-8000-000000000002",
  "d2b80f13-0000-1000-8000-000000000002",
  "../etc/passwd",
  [],
  {},
];

/** Keys the argument mutation tries besides each schema's own. */
const EXTRA_KEYS = ["path", "__proto__", "constructor", "toString", "Limit", ""];

describe("tool argument parser", () => {
  it("parses the seeds as documented", () => {
    const p = (name: string): ReturnType<typeof parseToolArgs> => {
      const s = JSON.parse(seed("tool_args", name)) as {
        name: string;
        arguments: Record<string, unknown>;
      };
      return parseToolArgs(s.name, s.arguments);
    };
    assert.deepEqual(p("list_empty.json"), {
      tool: "list_reports",
      version: "",
      platform: "",
      signature: "",
      source: "all",
      triage: "",
      sinceDays: 14,
      limit: 25,
      offset: 0,
    });
    assert.ok(!isArgError(p("list_all.json")));
    assert.ok(!isArgError(p("sealed_file.json")));
    for (const off of [
      "list_bad_cursor.json",
      "list_empty_version.json",
      "get_report_upper.json",
      "issue_missing.json",
      "sealed_file_path.json",
    ]) {
      assert.ok(isArgError(p(off)), off);
    }
  });

  it("accepts exactly what each input schema allows", () => {
    const rand = rng(20261211);
    const all = seeds("tool_args").map(
      ([, text]) => JSON.parse(text) as { name: string; arguments: Record<string, unknown> },
    );
    const check = (name: string, args: Record<string, unknown>, label: string): void => {
      const def = toolDefinition(name);
      assert.ok(def, label);
      const got = parseToolArgs(name, args);
      assert.equal(
        !isArgError(got),
        valid(def.inputSchema as Schema, args),
        `${label}: ${JSON.stringify(got)}`,
      );
      if (isArgError(got)) {
        for (const v of Object.values(args)) {
          if (typeof v === "string" && v.length >= 10) assert.ok(!got.error.includes(v), label);
        }
      }
    };
    for (const s of all) check(s.name, s.arguments, s.name);
    for (let n = 0; n < 8000; n++) {
      const base =
        rand() < 0.2 ? { name: choose(rand, TOOLS).name, arguments: {} } : choose(rand, all);
      const def = toolDefinition(base.name);
      assert.ok(def);
      const args: Record<string, unknown> = { ...base.arguments };
      const keys = [...Object.keys((def.inputSchema as Schema).properties ?? {}), ...EXTRA_KEYS];
      for (let m = 1 + Math.floor(rand() * 3); m > 0; m--) {
        const key = choose(rand, keys);
        const r = rand();
        if (r < 0.2) delete args[key];
        else {
          const current = args[key];
          const value =
            r < 0.4 && typeof current === "string"
              ? mutate(rand, current, ["0", "a", "-", " ", ".", "\n", "é"])
              : choose(rand, VALUES);
          Object.defineProperty(args, key, {
            value,
            enumerable: true,
            writable: true,
            configurable: true,
          });
        }
      }
      check(base.name, args, `iteration ${n}: ${base.name} ${JSON.stringify(args).slice(0, 300)}`);
    }
  });
});
