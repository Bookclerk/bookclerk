// Answers the catalog's MCP requests (docs/adr/global-catalog.md#mcp):
// server/discover, tools/list and tools/call over the same files the REST
// routes read. The transport checks are in mcp-request.ts, the tools'
// argument checks in mcp-tools.ts.

import type { FingerprintManifest } from "./fingerprint-files.ts";
import { matchClip } from "./fingerprint-match.ts";
import { subjectFile } from "./fingerprint-offer.ts";
import { compareBytes, indexKey, levelOf, rowCode } from "./identifiers.ts";
import { formatId, type CatalogId } from "./ids.ts";
import { librivoxEditionId } from "./librivox-records.ts";
import { MCP_ERRORS, MCP_VERSION, META_SERVER, type McpError, type McpId } from "./mcp-request.ts";
import { checkToolCall, TOOLS, type ToolCall } from "./mcp-tools.ts";
import { NAME_KINDS } from "./names.ts";
import type { PodcastManifest } from "./podcast-files.ts";
import { lookupIdentifiers } from "./claim-files.ts";
import type { NameFile } from "./name-files.ts";
import { HASH_MICROS } from "./prints.ts";
import { keyPrefix } from "./parquet-index.ts";
import type { RecordAnswer } from "./records.ts";
import {
  lookupNames,
  namesManifest,
  lookupRecords,
  type BlockReader,
  type FooterCache,
  type Manifest,
} from "./storage.ts";
import type { Found } from "./search.ts";

/** The server's name and version in every result. */
export const SERVER_INFO = { name: "bookclerk-catalog", version: "1" };

/** How long a client may cache tools/list and server/discover, in milliseconds. */
const LIST_TTL_MS = 3_600_000;

/** What answering a call needs. */
export interface McpContext {
  /** The live manifest, or undefined when the catalog is not loaded. */
  readonly manifest: Manifest | undefined;
  /** The fingerprint manifest, or undefined when no print is published. */
  readonly fingerprints?: FingerprintManifest | undefined;
  /** Other sources' record files (storage.ts lookupRecords); none when omitted. */
  readonly layers?: readonly (readonly NameFile[])[];
  /** Searches the search set; answers undefined while none is published. */
  readonly search?: (text: string, limit: number) => Promise<Found | undefined>;
  /** The contributed identifier index files; none when omitted. */
  readonly contributed?: readonly NameFile[];
  /** The live podcast manifest; none when omitted. */
  readonly podcasts?: PodcastManifest | undefined;
  /** Reads file blocks. */
  readonly readBlock: BlockReader;
  /** Footer cache. */
  readonly footers: FooterCache;
}

/** A JSON-RPC reply body. */
export type McpReply =
  | { readonly jsonrpc: "2.0"; readonly id: McpId | null; readonly result: unknown }
  | { readonly jsonrpc: "2.0"; readonly id: McpId | null; readonly error: McpError };

/**
 * A successful reply.
 *
 * @param id - The request's id.
 * @param result - The result, without `resultType` or `_meta`.
 * @returns The reply.
 */
function ok(id: McpId, result: Record<string, unknown>): McpReply {
  return {
    jsonrpc: "2.0",
    id,
    result: { resultType: "complete", ...result, _meta: { [META_SERVER]: SERVER_INFO } },
  };
}

/**
 * A tools/call result: the data as JSON text and as structured content.
 *
 * @param id - The request's id.
 * @param data - The tool's answer, or an error message.
 * @param isError - Whether the tool failed.
 * @returns The reply.
 */
function toolResult(id: McpId, data: Record<string, unknown> | string, isError = false): McpReply {
  const text = typeof data === "string" ? data : JSON.stringify(data);
  return ok(id, {
    content: [{ type: "text", text }],
    ...(typeof data === "string" ? {} : { structuredContent: data }),
    isError,
  });
}

/**
 * The records with the given ids, read by their 20-bit prefixes.
 *
 * @param ids - Catalog ids.
 * @param ctx - Files and caches.
 * @param manifest - The live manifest.
 * @returns The records found, in id order, and the ids whose prefix the
 *   read budget cut short: such an id may be missing although it exists,
 *   or be a work whose edition links stop early.
 */
async function recordsFor(
  ids: readonly CatalogId[],
  ctx: McpContext,
  manifest: Manifest,
): Promise<{ records: RecordAnswer[]; incomplete: string[] }> {
  const wanted = new Set(ids.map(formatId));
  const prefixes = [...new Set(ids.map((id) => keyPrefix(id.bytes)))];
  const found = await lookupRecords(prefixes, manifest, ctx.readBlock, ctx.footers, ctx.layers);
  const records: RecordAnswer[] = [];
  const cut = new Set<number>();
  for (const [prefix, { records: rows, truncated }] of found) {
    if (truncated) cut.add(prefix);
    for (const record of rows) if (wanted.has(record.id)) records.push(record);
  }
  const incomplete = [...new Set(ids.filter((id) => cut.has(keyPrefix(id.bytes))).map(formatId))];
  return { records, incomplete };
}

/** Name kind by stored kind code, exact and phonetic. */
const KIND_NAMES = new Map<number, keyof typeof NAME_KINDS>(
  Object.entries(NAME_KINDS).flatMap(([kind, code]) => [
    [code, kind as keyof typeof NAME_KINDS],
    [code + 1, kind as keyof typeof NAME_KINDS],
  ]),
);

/**
 * Answers identify_audio: the files a clip is from.
 *
 * @param clip - The clip's hashes.
 * @param fingerprints - The fingerprint manifest.
 * @param ctx - Files and caches.
 * @returns Each match's files, where in them the clip starts and how
 *   closely it agrees.
 */
async function identify(
  clip: Uint32Array,
  fingerprints: FingerprintManifest,
  ctx: McpContext,
): Promise<Record<string, unknown>> {
  const found = await matchClip(clip, fingerprints, ctx.readBlock, ctx.footers);
  return {
    matches: found.matches.map((m) => ({
      files: m.subjects.flatMap((subject) => subjectFile(subject) ?? []),
      moreFiles: m.more,
      offsetSeconds: Math.round((m.offset * HASH_MICROS) / 100_000) / 10,
      durationSeconds: Math.round((m.hashes * HASH_MICROS) / 1_000_000),
      error: Math.round(m.error * 1000) / 1000,
    })),
    incomplete: found.truncated,
  };
}

/**
 * Runs a checked tool call over the catalog's records.
 *
 * @param call - The call.
 * @param ctx - Files and caches.
 * @param manifest - The live manifest.
 * @returns The tool's answer.
 */
async function runTool(
  call: Exclude<ToolCall, { tool: "identify_audio" | "search_books" }>,
  ctx: McpContext,
  manifest: Manifest,
): Promise<Record<string, unknown>> {
  switch (call.tool) {
    case "lookup_identifier": {
      const key = await indexKey(call.identifier);
      const rows = await lookupIdentifiers(
        [keyPrefix(key)],
        manifest,
        [ctx.contributed ?? [], ctx.podcasts?.index ?? []],
        ctx.readBlock,
        ctx.footers,
      );
      const kind = levelOf(call.identifier);
      const code = rowCode(call.identifier);
      const ids = [...rows.values()]
        .flat()
        .filter((r) => compareBytes(r.key, key) === 0 && r.scheme === code)
        .map((r): CatalogId => ({ kind, bytes: r.cid }));
      // LibriVox's own recordings have no index row: their ids come from the number.
      if (call.identifier.scheme === "librivox" && kind === "edition")
        ids.push(await librivoxEditionId(call.identifier.value));
      const read =
        ids.length === 0 ? { records: [], incomplete: [] } : await recordsFor(ids, ctx, manifest);
      return { identifier: call.identifier, ...read };
    }
    case "search_names": {
      const found = await lookupNames(
        call.request,
        namesManifest(call.request, manifest, ctx.podcasts),
        ctx.readBlock,
        ctx.footers,
      );
      return {
        names: found.map((e) => {
          const kind = KIND_NAMES.get(e.kind) ?? "title";
          return {
            name: e.name === "" ? e.key : e.name,
            kind,
            id: formatId({ kind: kind === "person" ? "person" : "work", bytes: e.cid }),
          };
        }),
      };
    }
    case "get_records":
      return await recordsFor(call.ids, ctx, manifest);
  }
}

/**
 * Answers one parsed call.
 *
 * @param id - The request's id.
 * @param method - The method.
 * @param tool - For tools/call, the tool's name.
 * @param args - For tools/call, its arguments.
 * @param ctx - Files and caches.
 * @returns The reply.
 */
export async function answerMcp(
  id: McpId,
  method: "server/discover" | "tools/list" | "tools/call",
  tool: string | undefined,
  args: Readonly<Record<string, unknown>> | undefined,
  ctx: McpContext,
): Promise<McpReply> {
  switch (method) {
    case "server/discover":
      return ok(id, {
        supportedVersions: [MCP_VERSION],
        capabilities: { tools: {} },
        instructions:
          "Bookclerk's book catalog: look up editions by identifier, search titles, people and series by name, find works that fit a theme, read records by catalog id, and identify an audiobook from a clip's fingerprint.",
        ttlMs: LIST_TTL_MS,
        cacheScope: "public",
      });
    case "tools/list":
      return ok(id, { tools: TOOLS, ttlMs: LIST_TTL_MS, cacheScope: "public" });
    case "tools/call": {
      const checked = checkToolCall(tool ?? "", args ?? {});
      if (checked === undefined)
        return {
          jsonrpc: "2.0",
          id,
          error: {
            code: MCP_ERRORS.invalidParams,
            message: `Unknown tool: ${(tool ?? "").slice(0, 64)}`,
          },
        };
      if ("error" in checked) return toolResult(id, checked.error, true);
      if (checked.tool === "identify_audio") {
        if (ctx.fingerprints === undefined)
          return toolResult(id, "No fingerprints are published yet; try again later.", true);
        return toolResult(id, await identify(checked.clip, ctx.fingerprints, ctx));
      }
      if (checked.tool === "search_books") {
        const found = await ctx.search?.(checked.request.text, checked.request.limit);
        if (found === undefined)
          return toolResult(id, "No search files are published yet; try again later.", true);
        return toolResult(id, { ...found });
      }
      if (ctx.manifest === undefined)
        return toolResult(id, "The catalog is not loaded yet; try again later.", true);
      return toolResult(id, await runTool(checked, ctx, ctx.manifest));
    }
  }
}
