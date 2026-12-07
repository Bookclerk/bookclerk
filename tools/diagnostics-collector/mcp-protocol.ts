/**
 * The MCP wire protocol, as far as a stateless, tools-only server answering
 * Streamable HTTP POSTs with `application/json` needs it
 * (docs/adr/diagnostics-mcp.md).
 *
 * Two generations of clients are served:
 *
 * - **2026-07-28** (stateless): no handshake; every request carries its
 *   protocol version and client capabilities in `params._meta`, and the
 *   `MCP-Protocol-Version`, `Mcp-Method` and (for `tools/call`) `Mcp-Name`
 *   headers, which must agree with the body. Methods: `server/discover`,
 *   `tools/list`, `tools/call`. Results carry `resultType`.
 * - **2025-03-26 to 2025-11-25**: `initialize`, then requests with the
 *   negotiated `MCP-Protocol-Version` header. This server keeps no session,
 *   so `initialize` only negotiates and every later request stands alone.
 *
 * {@link parseMcpRequest} is sans-IO: it reads the HTTP method, the headers
 * and the body text, and decides everything the route answers before a
 * tool runs, so the fuzz test drives the same code as the Worker.
 */

import { isObject, isRecordLike } from "./json.ts";

/** Stateless protocol revisions this server implements, newest first. */
export const MODERN_VERSIONS = ["2026-07-28"] as const;

/** Handshake-era revisions this server implements, newest first. */
export const LEGACY_VERSIONS = ["2025-11-25", "2025-06-18", "2025-03-26"] as const;

/** Every revision, newest first, as an unsupported-version error lists them. */
export const SUPPORTED_VERSIONS: readonly string[] = [...MODERN_VERSIONS, ...LEGACY_VERSIONS];

/** The revision a handshake-era request without `MCP-Protocol-Version` is read as. */
export const DEFAULT_LEGACY_VERSION = "2025-03-26";

/** Largest request body accepted, in bytes (the route reads at most this many). */
export const MAX_REQUEST_BYTES = 64 * 1024;

/** Longest tool name accepted. */
export const MAX_TOOL_NAME_CHARS = 64;

/** Longest string request id accepted. */
export const MAX_ID_CHARS = 256;

/** `_meta` key holding a stateless request's protocol revision. */
export const META_VERSION = "io.modelcontextprotocol/protocolVersion";

/** `_meta` key holding a stateless request's client capabilities. */
export const META_CAPABILITIES = "io.modelcontextprotocol/clientCapabilities";

/** JSON-RPC and MCP error codes this server sends. */
export const ERR = {
  /** Body is not JSON. */
  parse: -32700,
  /** Not a JSON-RPC request this server accepts. */
  invalidRequest: -32600,
  /** Unknown method. */
  methodNotFound: -32601,
  /** Parameters fail the method's schema (unknown tool included). */
  invalidParams: -32602,
  /** A required header is missing or disagrees with the body (2026-07-28). */
  headerMismatch: -32020,
  /** The requested protocol revision is not implemented (2026-07-28). */
  unsupportedVersion: -32022,
} as const;

/** A JSON-RPC request id: a string or a safe integer. */
export type RpcId = string | number;

/** Which protocol generation a request speaks. */
export type Generation = "modern" | "legacy";

/** The request, decided: what to run, or what to answer instead. */
export type McpRequest =
  | {
      /** `server/discover` (2026-07-28). */
      kind: "discover";
      /** Request id. */
      id: RpcId;
      /** Protocol revision. */
      version: string;
    }
  | {
      /** `initialize` (handshake era). */
      kind: "initialize";
      /** Request id. */
      id: RpcId;
      /** The revision this server answers with. */
      version: string;
    }
  | {
      /** `ping` (handshake era). */
      kind: "ping";
      /** Request id. */
      id: RpcId;
      /** Protocol revision. */
      version: string;
    }
  | {
      /** `tools/list`. */
      kind: "list";
      /** Request id. */
      id: RpcId;
      /** Protocol revision. */
      version: string;
      /** Generation, which decides the result's extra fields. */
      generation: Generation;
    }
  | {
      /** `tools/call`. */
      kind: "call";
      /** Request id. */
      id: RpcId;
      /** Protocol revision. */
      version: string;
      /** Generation, which decides the result's extra fields. */
      generation: Generation;
      /** A name from the tool set passed in. */
      name: string;
      /** The call's arguments object (empty when none were sent). */
      args: Record<string, unknown>;
    }
  | {
      /** A notification: accepted with 202 and no body. */
      kind: "notification";
    }
  | {
      /** Answer with this error and run nothing. */
      kind: "error";
      /** HTTP status. */
      status: number;
      /** Request id, when one was read. */
      id: RpcId | null;
      /** JSON-RPC error code. */
      code: number;
      /** Fixed message (never request text). */
      message: string;
      /** Optional structured data. */
      data?: Record<string, unknown>;
    };

/** The HTTP parts of a request {@link parseMcpRequest} reads. */
export type McpHttpInput = {
  /** HTTP method. */
  method: string;
  /** This Worker's origin, for the `Origin` check. */
  selfOrigin: string;
  /** `Origin` header, or null. */
  origin: string | null;
  /** `Content-Type` header, or null. */
  contentType: string | null;
  /** `Accept` header, or null. */
  accept: string | null;
  /** `MCP-Protocol-Version` header, or null. */
  protocolVersion: string | null;
  /** `Mcp-Method` header, or null. */
  mcpMethod: string | null;
  /** `Mcp-Name` header, or null. */
  mcpName: string | null;
  /**
   * Body text (empty for a bodiless method), or null when the body was
   * longer than {@link MAX_REQUEST_BYTES}.
   */
  body: string | null;
};

/**
 * An error decision.
 *
 * @param status - HTTP status.
 * @param id - Request id, when known.
 * @param code - JSON-RPC code.
 * @param message - Fixed message.
 * @param data - Optional data.
 * @returns The decision.
 */
function fail(
  status: number,
  id: RpcId | null,
  code: number,
  message: string,
  data?: Record<string, unknown>,
): McpRequest {
  return data === undefined
    ? { kind: "error", status, id, code, message }
    : { kind: "error", status, id, code, message, data };
}

/**
 * Whether a header names `application/json` as its media type (any case,
 * parameters allowed).
 *
 * @param value - Header value.
 * @returns True for `application/json[; …]`.
 */
function isJsonMediaType(value: string | null): boolean {
  if (value === null) return false;
  return (value.split(";")[0] ?? "").trim().toLowerCase() === "application/json";
}

/**
 * Whether an `Accept` header lets the server answer with JSON: no header,
 * or one listing `application/json`, `application/*` or `*\/*`.
 *
 * @param accept - Header value, or null.
 * @returns True when a JSON answer is acceptable.
 */
function acceptsJson(accept: string | null): boolean {
  if (accept === null) return true;
  return accept.split(",").some((part) => {
    const type = (part.split(";")[0] ?? "").trim().toLowerCase();
    return type === "application/json" || type === "application/*" || type === "*/*";
  });
}

/**
 * Reads a JSON-RPC id.
 *
 * @param value - The `id` member.
 * @returns The id, or undefined when it is not a string of at most
 *   {@link MAX_ID_CHARS} or a safe integer.
 */
function readId(value: unknown): RpcId | undefined {
  if (typeof value === "string") return value.length <= MAX_ID_CHARS ? value : undefined;
  if (typeof value === "number" && Number.isSafeInteger(value)) return value;
  return undefined;
}

/**
 * Decides one MCP request (sans-IO).
 *
 * HTTP checks come first: only POST (405 otherwise); an `Origin` header
 * must equal this Worker's origin (403); the body must be declared
 * `application/json` (415) and the client must accept JSON (406). Then the
 * body: read within {@link MAX_REQUEST_BYTES} (null when it was longer), one JSON-RPC 2.0 object (no
 * batches), a `method` string, an `id` that is a string or safe integer
 * (none for a notification), and `params` absent or an object.
 *
 * `initialize` is answered in the handshake generation. A request whose
 * `MCP-Protocol-Version` header is a stateless revision, or whose
 * `params._meta` names one, follows the 2026-07-28 rules; anything else the
 * handshake-era ones.
 *
 * @param input - HTTP method, headers and body.
 * @param tools - Names of the tools this server offers.
 * @returns What to run, or the error to answer.
 */
export function parseMcpRequest(input: McpHttpInput, tools: ReadonlySet<string>): McpRequest {
  if (input.method !== "POST") return fail(405, null, ERR.invalidRequest, "Use POST");
  if (input.origin !== null && input.origin !== input.selfOrigin) {
    return fail(403, null, ERR.invalidRequest, "Origin not allowed");
  }
  if (!isJsonMediaType(input.contentType)) {
    return fail(415, null, ERR.invalidRequest, "Content-Type must be application/json");
  }
  if (!acceptsJson(input.accept)) {
    return fail(406, null, ERR.invalidRequest, "Accept must allow application/json");
  }
  if (input.body === null) {
    return fail(413, null, ERR.invalidRequest, "Request body too large");
  }
  let message: unknown;
  try {
    message = JSON.parse(input.body);
  } catch {
    return fail(400, null, ERR.parse, "Parse error");
  }
  if (Array.isArray(message)) {
    return fail(400, null, ERR.invalidRequest, "Batches are not supported");
  }
  if (!isObject(message) || message.jsonrpc !== "2.0") {
    return fail(400, null, ERR.invalidRequest, "Invalid request");
  }
  const method = message.method;
  if (typeof method !== "string") {
    // A response or error object: clients do not send those to a server.
    return fail(400, null, ERR.invalidRequest, "Invalid request");
  }
  const hasId = Object.hasOwn(message, "id");
  const id = hasId ? readId(message.id) : undefined;
  if (hasId && id === undefined) return fail(400, null, ERR.invalidRequest, "Invalid request id");
  const params = Object.hasOwn(message, "params") ? message.params : {};
  if (!isObject(params)) {
    return id === undefined
      ? fail(400, null, ERR.invalidParams, "params must be an object")
      : fail(400, id, ERR.invalidParams, "params must be an object");
  }
  if (id === undefined) return { kind: "notification" };

  if (method === "initialize") return legacyInitialize(id, params);

  const meta = isRecordLike(params._meta) ? params._meta : null;
  const metaVersion =
    meta !== null && Object.hasOwn(meta, META_VERSION) ? meta[META_VERSION] : undefined;
  const headerModern = (MODERN_VERSIONS as readonly string[]).includes(input.protocolVersion ?? "");
  if (headerModern || metaVersion !== undefined) {
    return modernRequest(input, id, method, params, meta, metaVersion, tools);
  }
  return legacyRequest(input, id, method, params, tools);
}

/**
 * Answers `initialize`: the client's revision when this server implements
 * it among the handshake-era ones, else the newest of those.
 *
 * @param id - Request id.
 * @param params - Request params.
 * @returns The decision.
 */
function legacyInitialize(id: RpcId, params: Record<string, unknown>): McpRequest {
  const requested = params.protocolVersion;
  if (typeof requested !== "string") {
    return fail(400, id, ERR.invalidParams, "protocolVersion is required");
  }
  const version = (LEGACY_VERSIONS as readonly string[]).includes(requested)
    ? requested
    : LEGACY_VERSIONS[0];
  return { kind: "initialize", id, version };
}

/**
 * Reads `tools/call` params shared by both generations.
 *
 * @param id - Request id.
 * @param params - Request params.
 * @param tools - Offered tool names.
 * @param status - HTTP status for a params error.
 * @returns The name and arguments, or an error decision.
 */
function callParams(
  id: RpcId,
  params: Record<string, unknown>,
  tools: ReadonlySet<string>,
  status: number,
): { name: string; args: Record<string, unknown> } | McpRequest {
  const name = params.name;
  if (typeof name !== "string" || name.length === 0 || name.length > MAX_TOOL_NAME_CHARS) {
    return fail(status, id, ERR.invalidParams, "name must be a tool name");
  }
  if (!tools.has(name)) return fail(status, id, ERR.invalidParams, "Unknown tool");
  const args = Object.hasOwn(params, "arguments") ? params.arguments : {};
  if (!isObject(args)) return fail(status, id, ERR.invalidParams, "arguments must be an object");
  return { name, args };
}

/**
 * Checks `tools/list` params: this server has one page, so a cursor is
 * refused.
 *
 * @param params - Request params.
 * @returns True when no cursor was sent.
 */
function listParamsOk(params: Record<string, unknown>): boolean {
  return !Object.hasOwn(params, "cursor") || params.cursor === undefined;
}

/**
 * Decides a 2026-07-28 request.
 *
 * @param input - HTTP parts.
 * @param id - Request id.
 * @param method - JSON-RPC method.
 * @param params - Request params.
 * @param meta - `params._meta`, or null.
 * @param metaVersion - The revision `_meta` names, if any.
 * @param tools - Offered tool names.
 * @returns The decision.
 */
function modernRequest(
  input: McpHttpInput,
  id: RpcId,
  method: string,
  params: Record<string, unknown>,
  meta: Record<string, unknown> | null,
  metaVersion: unknown,
  tools: ReadonlySet<string>,
): McpRequest {
  if (typeof metaVersion !== "string") {
    return fail(400, id, ERR.invalidParams, `params._meta must name ${META_VERSION}`);
  }
  if (!(MODERN_VERSIONS as readonly string[]).includes(metaVersion)) {
    return fail(400, id, ERR.unsupportedVersion, "Unsupported protocol version", {
      supported: [...SUPPORTED_VERSIONS],
    });
  }
  if (meta === null || !isObject(meta[META_CAPABILITIES])) {
    return fail(400, id, ERR.invalidParams, `params._meta must carry ${META_CAPABILITIES}`);
  }
  if (input.protocolVersion !== metaVersion) {
    return fail(400, id, ERR.headerMismatch, "MCP-Protocol-Version must match params._meta");
  }
  if (input.mcpMethod !== method) {
    return fail(400, id, ERR.headerMismatch, "Mcp-Method must match the method");
  }
  const version = metaVersion;
  switch (method) {
    case "server/discover":
      return { kind: "discover", id, version };
    case "tools/list":
      if (!listParamsOk(params)) return fail(400, id, ERR.invalidParams, "Unknown cursor");
      return { kind: "list", id, version, generation: "modern" };
    case "tools/call": {
      const call = callParams(id, params, tools, 400);
      if ("kind" in call) return call;
      if (input.mcpName !== call.name) {
        return fail(400, id, ERR.headerMismatch, "Mcp-Name must match the tool name");
      }
      return { kind: "call", id, version, generation: "modern", name: call.name, args: call.args };
    }
    default:
      return fail(404, id, ERR.methodNotFound, "Method not found");
  }
}

/**
 * Decides a handshake-era request (after `initialize`, which this server
 * does not remember: each request stands alone).
 *
 * @param input - HTTP parts.
 * @param id - Request id.
 * @param method - JSON-RPC method.
 * @param params - Request params.
 * @param tools - Offered tool names.
 * @returns The decision.
 */
function legacyRequest(
  input: McpHttpInput,
  id: RpcId,
  method: string,
  params: Record<string, unknown>,
  tools: ReadonlySet<string>,
): McpRequest {
  const header = input.protocolVersion;
  if (header !== null && !(LEGACY_VERSIONS as readonly string[]).includes(header)) {
    return fail(400, id, ERR.invalidRequest, "Unsupported MCP-Protocol-Version", {
      supported: [...SUPPORTED_VERSIONS],
    });
  }
  const version = header ?? DEFAULT_LEGACY_VERSION;
  switch (method) {
    case "ping":
      return { kind: "ping", id, version };
    case "tools/list":
      if (!listParamsOk(params)) return fail(200, id, ERR.invalidParams, "Unknown cursor");
      return { kind: "list", id, version, generation: "legacy" };
    case "tools/call": {
      const call = callParams(id, params, tools, 200);
      if ("kind" in call) return call;
      return { kind: "call", id, version, generation: "legacy", name: call.name, args: call.args };
    }
    default:
      return fail(200, id, ERR.methodNotFound, "Method not found");
  }
}

/**
 * A JSON-RPC success response body.
 *
 * @param id - Request id.
 * @param result - Result object.
 * @returns The response object.
 */
export function rpcResult(id: RpcId, result: Record<string, unknown>): Record<string, unknown> {
  return { jsonrpc: "2.0", id, result };
}

/**
 * A JSON-RPC error response body.
 *
 * @param id - Request id, or null when none was read.
 * @param code - Error code.
 * @param message - Fixed message.
 * @param data - Optional data.
 * @returns The response object.
 */
export function rpcError(
  id: RpcId | null,
  code: number,
  message: string,
  data?: Record<string, unknown>,
): Record<string, unknown> {
  return {
    jsonrpc: "2.0",
    id,
    error: data === undefined ? { code, message } : { code, message, data },
  };
}
