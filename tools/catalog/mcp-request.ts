// MCP requests to the catalog (docs/adr/global-catalog.md#mcp).
//
// The catalog answers the stateless Streamable HTTP transport of MCP
// revision 2026-07-28 with plain JSON replies: no sessions, no streams,
// no initialize handshake. Each POST carries one JSON-RPC request whose
// params hold the protocol version and client capabilities in `_meta`,
// and headers that repeat the method (`Mcp-Method`), the tool's name for
// `tools/call` (`Mcp-Name`) and the version (`MCP-Protocol-Version`).
//
// The body and those headers are untrusted input: parseMcpRequest checks
// them sans-IO and returns either a request to dispatch or the JSON-RPC
// error and HTTP status the transport prescribes, and
// mcp-request.fuzz.test.ts replays and mutates its seed corpus against an
// independent check. Tool arguments are checked by mcp-tools.ts.

/** The one protocol revision served. */
export const MCP_VERSION = "2026-07-28";

/** Longest body accepted, in characters. */
export const MAX_MCP_BODY = 8192;

/** `_meta` key of the protocol version. */
export const META_VERSION = "io.modelcontextprotocol/protocolVersion";

/** `_meta` key of the client's capabilities. */
export const META_CAPABILITIES = "io.modelcontextprotocol/clientCapabilities";

/** `_meta` key of the server's name and version in results. */
export const META_SERVER = "io.modelcontextprotocol/serverInfo";

/** JSON-RPC and MCP error codes this server returns. */
export const MCP_ERRORS = {
  /** The body is not JSON. */
  parse: -32700,
  /** The body is JSON but not a JSON-RPC request. */
  invalidRequest: -32600,
  /** The method is not one this server has. */
  methodNotFound: -32601,
  /** Params are malformed, or name an unknown tool. */
  invalidParams: -32602,
  /** A standard header is missing or differs from the body. */
  headerMismatch: -32020,
  /** The protocol version is not MCP_VERSION. */
  unsupportedVersion: -32022,
} as const;

/** Methods this server answers. */
export const MCP_METHODS = ["server/discover", "tools/list", "tools/call"] as const;

/** One method this server answers. */
export type McpMethod = (typeof MCP_METHODS)[number];

/** A JSON-RPC request id. */
export type McpId = string | number;

/** The headers parseMcpRequest compares with the body, null when absent. */
export interface McpHeaders {
  /** `Mcp-Method`. */
  readonly method: string | null;
  /** `Mcp-Name`. */
  readonly name: string | null;
  /** `MCP-Protocol-Version`. */
  readonly version: string | null;
}

/** A JSON-RPC error object. */
export interface McpError {
  /** One of MCP_ERRORS. */
  readonly code: number;
  /** A short message. */
  readonly message: string;
  /** Extra detail, when the code defines some. */
  readonly data?: unknown;
}

/** The outcome of parsing a POST. */
export type McpParse =
  | {
      readonly kind: "call";
      readonly id: McpId;
      readonly method: McpMethod;
      /** For tools/call: the tool's name. */
      readonly tool?: string;
      /** For tools/call: its arguments, an object. */
      readonly arguments?: Readonly<Record<string, unknown>>;
    }
  /** A notification: accepted with 202 and no body. */
  | { readonly kind: "notification" }
  | {
      readonly kind: "error";
      /** The request's id, or null when it has none or it is unreadable. */
      readonly id: McpId | null;
      /** HTTP status of the reply. */
      readonly status: 400 | 404;
      readonly error: McpError;
    };

/**
 * A refusal.
 *
 * @param id - The request's id, or null.
 * @param status - HTTP status.
 * @param code - JSON-RPC error code.
 * @param message - Message.
 * @param data - Extra detail.
 * @returns The parse outcome.
 */
function refuse(
  id: McpId | null,
  status: 400 | 404,
  code: number,
  message: string,
  data?: unknown,
): McpParse {
  return {
    kind: "error",
    id,
    status,
    error: data === undefined ? { code, message } : { code, message, data },
  };
}

/**
 * Whether a value is a plain JSON object.
 *
 * @param value - The value.
 * @returns True for an object that is not an array or null.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * A header value as the transport compares it: a value of the form
 * `=?base64?<data>?=` is decoded from base64 UTF-8 first.
 *
 * @param value - The raw header value, or null.
 * @returns The value to compare, or null when absent or undecodable.
 */
export function headerValue(value: string | null): string | null {
  if (value === null) return null;
  const match = /^=\?base64\?([A-Za-z0-9+/]*={0,2})\?=$/.exec(value);
  if (match === null) return value;
  try {
    const bytes = Uint8Array.from(atob(match[1] ?? ""), (c) => c.charCodeAt(0));
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return null;
  }
}

/**
 * Parses one MCP POST.
 *
 * @param body - The request body as text.
 * @param raw - The headers that must agree with it, as received.
 * @returns A call to dispatch, a notification, or the error to reply with.
 */
export function parseMcpRequest(body: string, raw: McpHeaders): McpParse {
  const headers: McpHeaders = {
    method: headerValue(raw.method),
    name: headerValue(raw.name),
    version: headerValue(raw.version),
  };
  if (body.length > MAX_MCP_BODY)
    return refuse(null, 400, MCP_ERRORS.invalidRequest, "Request too large");
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return refuse(null, 400, MCP_ERRORS.parse, "Parse error");
  }
  if (!isObject(value)) return refuse(null, 400, MCP_ERRORS.invalidRequest, "Invalid request");
  const { jsonrpc, id, method, params } = value;
  const known = typeof id === "string" || (typeof id === "number" && Number.isSafeInteger(id));
  const rid: McpId | null = known ? (id as McpId) : null;
  if (jsonrpc !== "2.0" || typeof method !== "string" || (id !== undefined && !known))
    return refuse(rid, 400, MCP_ERRORS.invalidRequest, "Invalid request");
  if (params !== undefined && !isObject(params))
    return refuse(rid, 400, MCP_ERRORS.invalidRequest, "Invalid request");
  if (headers.method !== method)
    return refuse(rid, 400, MCP_ERRORS.headerMismatch, "Header mismatch: Mcp-Method");
  // No client-to-server notification is defined: accept and ignore one.
  if (id === undefined) return { kind: "notification" };
  const meta = params?.["_meta"];
  if (!isObject(meta)) return refuse(rid, 400, MCP_ERRORS.invalidParams, "Missing _meta");
  const version = meta[META_VERSION];
  if (typeof version !== "string" || !isObject(meta[META_CAPABILITIES]))
    return refuse(rid, 400, MCP_ERRORS.invalidParams, "Missing protocol version or capabilities");
  if (headers.version !== version)
    return refuse(rid, 400, MCP_ERRORS.headerMismatch, "Header mismatch: MCP-Protocol-Version");
  if (version !== MCP_VERSION)
    return refuse(rid, 400, MCP_ERRORS.unsupportedVersion, "Unsupported protocol version", {
      supported: [MCP_VERSION],
      requested: version,
    });
  if (!(MCP_METHODS as readonly string[]).includes(method))
    return refuse(rid, 404, MCP_ERRORS.methodNotFound, "Method not found");
  const m = method as McpMethod;
  if (m !== "tools/call") return { kind: "call", id: rid as McpId, method: m };
  const { name, arguments: args } = params as Record<string, unknown>;
  if (typeof name !== "string")
    return refuse(rid, 400, MCP_ERRORS.invalidParams, "Missing tool name");
  if (headers.name !== name)
    return refuse(rid, 400, MCP_ERRORS.headerMismatch, "Header mismatch: Mcp-Name");
  if (args !== undefined && !isObject(args))
    return refuse(rid, 400, MCP_ERRORS.invalidParams, "Arguments must be an object");
  return { kind: "call", id: rid as McpId, method: m, tool: name, arguments: args ?? {} };
}
