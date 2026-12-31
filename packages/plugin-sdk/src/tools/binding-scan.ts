/**
 * Finds the calls to the bindings of `[bindings]`, such as `env.ACTIVITY`, in a
 * plugin's sources and compares them with the `[bindings]` rows of its manifest, by the same rules
 * as `bookclerk-plugin check` (`binding-scan-cases.json`).
 *
 * @module
 */

import { bindingScopes, HOST_EVENT_TYPES, type Manifest } from "./validate.js";

/** Language of a plugin module. */
export type SourceLanguage = "js" | "python";

/** Methods that only look something up; the others change something. */
const LOOKUPS = new Set(["list", "listStatuses", "list_statuses", "search", "get", "names"]);

/**
 * The methods of each part of a binding, and of `env.PATRONS`.
 * `env.DISCOVER.search` and `env.DISCOVER.matches` are calls of their own.
 */
const METHODS: Readonly<Record<string, readonly string[]>> = {
  "library.books": ["search", "get", "names"],
  "library.downloads": ["list", "request"],
  "library.holdings": ["list"],
  "library.fingerprints": ["list", "get"],
  "library.listings": ["list"],
  "activity.wishlist": ["list", "add", "remove"],
  "activity.follows": ["list", "add", "remove"],
  "activity.progress": [
    "list",
    "listStatuses",
    "list_statuses",
    "setPosition",
    "set_position",
    "setFinished",
    "set_finished",
    "setStatus",
    "set_status",
  ],
  "activity.ratings": ["list", "save", "remove"],
  "activity.reviews": ["list", "save", "remove"],
  "discover.shelves": ["list", "get"],
  patrons: ["list", "linkUrl", "link_url", "linked", "unlink", "redeemCode", "redeem_code"],
};

/**
 * Drops comments, so that an example in one is no call. A `//` or `#` after
 * code stays, since it may be in a string.
 *
 * @param source - Module text.
 * @param language - Its language.
 * @returns The text without block comments, docstrings and comment lines.
 */
function withoutComments(source: string, language: SourceLanguage): string {
  const blocks =
    language === "js" ? /\/\*[\s\S]*?(?:\*\/|$)/g : /"""[\s\S]*?(?:"""|$)|'''[\s\S]*?(?:'''|$)/g;
  const line = language === "js" ? "//" : "#";
  return source
    .replace(blocks, " ")
    .split("\n")
    .filter((text) => !text.trimStart().startsWith(line))
    .join("\n");
}

/**
 * How a scope's manifest row and binding are written.
 *
 * @param scope - Scope name, such as `activity.wishlist:write`.
 * @returns The table, the `env` path and the access.
 */
function spelled(scope: string): { row: string; binding: string; access: string } {
  const [area = "", access = ""] = scope.split(":");
  const [binding = "", part] = area.split(".");
  return {
    row: `bindings.${area}`,
    binding: `env.${binding.toUpperCase()}${part === undefined ? "" : `.${part}`}`,
    access,
  };
}

/**
 * The read scopes the event rows ask for, which cover lookups too.
 *
 * @param m - A validated manifest.
 * @returns Scope names of the host's own areas.
 */
function eventReadScopes(m: Manifest): string[] {
  const areas: ReadonlyArray<[string, string]> = [
    ["edition_", "library.books"],
    ["book_", "library.downloads"],
    ["ingest_batch_finished", "library.downloads"],
    ["holding_", "library.holdings"],
    ["wishlist_", "activity.wishlist"],
    ["follow_", "activity.follows"],
    ["progress_", "activity.progress"],
    ["reading_status_", "activity.progress"],
    ["rating_", "activity.ratings"],
    ["review_", "activity.reviews"],
  ];
  // Another plugin's event asks for that plugin's scope, whatever its name.
  const rows = (m.events?.consumers ?? []).filter((row) => HOST_EVENT_TYPES.has(row.type));
  return rows.flatMap((row) =>
    areas.filter(([prefix]) => row.type.startsWith(prefix)).map(([, area]) => `${area}:read`),
  );
}

/**
 * Compares the binding calls in a plugin's sources with its manifest.
 *
 * @param m - A validated manifest.
 * @param sources - The plugin's modules.
 * @returns One warning for each scope a call needs and no row asks for, then
 *   one for each a row asks for and no call needs.
 *
 * @example
 * ```ts
 * for (const warning of bindingWarnings(manifest, [{ language: "js", source }])) {
 *   console.warn(warning);
 * }
 * ```
 */
export function bindingWarnings(
  m: Manifest,
  sources: ReadonlyArray<{ language: SourceLanguage; source: string }>,
): string[] {
  const found = new Set<string>();
  // Whether a binding is used in a way the scan cannot follow.
  let opaque = false;
  const member = String.raw`\s*[?!]?\.\s*([\w$]+)`;
  const call = new RegExp(
    String.raw`(?<![\w$])(LIBRARY|ACTIVITY|DISCOVER|PATRONS)(?![\w$])(?:${member}(?:${member})?)?`,
    "g",
  );
  for (const { language, source } of sources) {
    for (const match of withoutComments(source, language).matchAll(call)) {
      const [, binding = "", first = "", second = ""] = match;
      const whole = binding === "PATRONS";
      const area = whole ? "patrons" : `${binding.toLowerCase()}.${first}`;
      const name = whole ? first : second;
      if (area === "discover.search" || area === "discover.matches") {
        found.add(`${area}:read`);
      } else if (Object.hasOwn(METHODS, area) && METHODS[area]?.includes(name)) {
        found.add(`${area}:${LOOKUPS.has(name) ? "read" : "write"}`);
      } else {
        opaque = true;
      }
    }
  }
  const rows = bindingScopes(m).map((row) => row.scope);
  const asked = new Set([...rows, ...eventReadScopes(m)]);
  const missing = [...found]
    .filter((scope) => !asked.has(scope))
    .sort()
    .map((scope) => {
      const { row, binding, access } = spelled(scope);
      return (
        `warning: the plugin calls ${binding}, which needs \`[${row}]\` with ` +
        `\`access = ["${access}"]\` in plugin.toml; without it the call is refused.`
      );
    });
  const unused = rows
    .filter((scope) => !opaque && !found.has(scope))
    .map((scope) => {
      const { row, binding, access } = spelled(scope);
      return (
        `warning: plugin.toml asks for \`${access}\` in \`[${row}]\`, but no call to ` +
        `${binding} needs it. Ask only for what the plugin uses.`
      );
    });
  return [...missing, ...unused];
}
