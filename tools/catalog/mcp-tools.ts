// The catalog's MCP tools (docs/adr/global-catalog.md#mcp): what
// tools/list lists, and sans-IO checks of a tools/call's arguments.
//
// - `lookup_identifier`: the catalog records an ISBN, OCLC number, LCCN,
//   Open Library id or ASIN belongs to.
// - `search_names`: titles, people and series whose name starts with some
//   text, by spelling or by sound.
// - `get_records`: records by catalog id.
//
// Unlike the REST routes, an MCP client sends the identifier or text
// itself, so the Worker sees it; it is used for the one request and never
// logged or stored.

import {
  isSharedScheme,
  LABEL_PATTERN,
  MAX_RAW_SOURCE_ID,
  normalize,
  type Identifier,
} from "./identifiers.ts";
import { parseId, type CatalogId } from "./ids.ts";
import { MAX_NAME_RESULTS, MAX_PREFIX, parseNameRequest } from "./name-request.ts";
import type { NameRequest } from "./name-request.ts";

/** Most ids one get_records call takes. */
export const MAX_RECORD_IDS = 20;

/** Longest value of a shared scheme accepted; a source's own ids may take MAX_RAW_SOURCE_ID. */
export const MAX_IDENTIFIER = 64;

/** A tool as tools/list describes it. */
export interface ToolSpec {
  /** Its name. */
  readonly name: string;
  /** Short human title. */
  readonly title: string;
  /** What it does, for the model. */
  readonly description: string;
  /** JSON Schema of its arguments. */
  readonly inputSchema: Readonly<Record<string, unknown>>;
  /** Hints: every tool only reads. */
  readonly annotations: Readonly<Record<string, boolean>>;
}

/** Read-only, idempotent, and closed-world: the catalog only. */
const READ_ONLY = { readOnlyHint: true, idempotentHint: true, openWorldHint: false };

/** The tools, in the order tools/list lists them. */
export const TOOLS: readonly ToolSpec[] = [
  {
    name: "lookup_identifier",
    title: "Look up an identifier",
    description:
      "Finds the catalog editions an identifier belongs to (scheme isbn, oclc, lccn, olid or asin, or the label of the source whose id it is, such as librivox, gutenberg, goodreads or librarything) and returns their records. Some sources number works as well as editions: level work looks a source's id up among works. LibraryThing's numbers always name works unless level says edition. Ids listed under incomplete were cut short by the read budget, so their records may be missing or partial.",
    inputSchema: {
      type: "object",
      properties: {
        scheme: { type: "string", pattern: LABEL_PATTERN.source },
        value: { type: "string", maxLength: MAX_RAW_SOURCE_ID },
        level: { type: "string", enum: ["edition", "work"] },
      },
      required: ["scheme", "value"],
      additionalProperties: false,
    },
    annotations: READ_ONLY,
  },
  {
    name: "search_names",
    title: "Search titles, people and series",
    description:
      'Returns titles (as work ids), people and series (as work ids) whose name starts with the given text, by spelling or, with match "sound", by how it sounds.',
    inputSchema: {
      type: "object",
      properties: {
        text: { type: "string", maxLength: MAX_PREFIX },
        kind: { type: "string", enum: ["title", "person", "series"] },
        match: { type: "string", enum: ["spelling", "sound"] },
        limit: { type: "integer", minimum: 1, maximum: MAX_NAME_RESULTS },
      },
      required: ["text"],
      additionalProperties: false,
    },
    annotations: READ_ONLY,
  },
  {
    name: "get_records",
    title: "Get records",
    description:
      "Returns the catalog records (edition, work with its editions, or person) for up to 20 catalog ids, with a description where one is known. Works listed under maybeSame have the same authors and title and may be the same book; that is not confirmed. Ids listed under incomplete were cut short by the read budget, so their records may be missing or a work's editions may stop early.",
    inputSchema: {
      type: "object",
      properties: {
        ids: {
          type: "array",
          items: { type: "string", minLength: 27, maxLength: 27 },
          minItems: 1,
          maxItems: MAX_RECORD_IDS,
        },
      },
      required: ["ids"],
      additionalProperties: false,
    },
    annotations: READ_ONLY,
  },
];

/** A checked tool call. */
export type ToolCall =
  | { readonly tool: "lookup_identifier"; readonly identifier: Identifier }
  | { readonly tool: "search_names"; readonly request: NameRequest }
  | { readonly tool: "get_records"; readonly ids: readonly CatalogId[] };

/**
 * Checks a tool call's arguments.
 *
 * @param name - The tool's name.
 * @param args - Its arguments, an object.
 * @returns The checked call; an error message the model can act on when
 *   the arguments are wrong; or undefined when no tool has that name.
 */
export function checkToolCall(
  name: string,
  args: Readonly<Record<string, unknown>>,
): ToolCall | { readonly error: string } | undefined {
  const extra = (allowed: readonly string[]): boolean =>
    Object.keys(args).some((k) => !allowed.includes(k));
  switch (name) {
    case "lookup_identifier": {
      if (extra(["scheme", "value", "level"]))
        return { error: "Only scheme, value and level are accepted." };
      const { scheme, value, level } = args;
      if (typeof scheme !== "string" || !LABEL_PATTERN.test(scheme))
        return { error: "scheme must be isbn, oclc, lccn, olid, asin or a source's label." };
      if (level !== undefined && level !== "edition" && level !== "work")
        return { error: "level must be edition or work." };
      if (level !== undefined && isSharedScheme(scheme))
        return { error: `level is only for a source's own ids, not ${scheme}.` };
      const longest = isSharedScheme(scheme) ? MAX_IDENTIFIER : MAX_RAW_SOURCE_ID;
      if (typeof value !== "string" || value.length > longest)
        return { error: `value must be a string of at most ${longest} characters.` };
      const identifier = normalize(scheme, value);
      if (identifier === undefined) return { error: `That is not a valid ${scheme}.` };
      return {
        tool: "lookup_identifier",
        identifier: level === undefined ? identifier : { ...identifier, level },
      };
    }
    case "search_names": {
      if (extra(["text", "kind", "match", "limit"]))
        return { error: "Only text, kind, match and limit are accepted." };
      const { text, ...rest } = args;
      const parsed = parseNameRequest(JSON.stringify({ prefix: text, ...rest }));
      if (!parsed.ok)
        return { error: `Invalid ${parsed.reason === "prefix" ? "text" : parsed.reason}.` };
      return { tool: "search_names", request: parsed.request };
    }
    case "get_records": {
      if (extra(["ids"])) return { error: "Only ids is accepted." };
      const { ids } = args;
      if (!Array.isArray(ids) || ids.length === 0 || ids.length > MAX_RECORD_IDS)
        return { error: `ids must list 1 to ${MAX_RECORD_IDS} catalog ids.` };
      const out: CatalogId[] = [];
      for (const text of ids) {
        const id = typeof text === "string" ? parseId(text) : undefined;
        if (id === undefined)
          return {
            error:
              typeof text === "string"
                ? `${JSON.stringify(text.slice(0, 40))} is not a catalog id.`
                : "Every id must be a string.",
          };
        out.push(id);
      }
      return { tool: "get_records", ids: out };
    }
    default:
      return undefined;
  }
}
