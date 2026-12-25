/**
 * Finds the `env.ACTIVITY` and `env.PATRONS` calls in a plugin's sources and
 * compares them with the `[bindings]` rows of its manifest, by the same rules
 * as `bookclerk-plugin check` (`binding-scan-cases.json`).
 *
 * @module
 */

import { ACTIVITY_PARTS, bindingScopes, type Manifest } from "./validate.js";

/** Language of a plugin module. */
export type SourceLanguage = "js" | "python";

/** Methods that only look something up; the others change something. */
const LOOKUPS = new Set(["list", "listStatuses", "list_statuses"]);

/** The methods of each part of `env.ACTIVITY`, and of `env.PATRONS`. */
const METHODS: Readonly<Record<string, readonly string[]>> = {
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
  patrons: ["list", "linkUrl", "link_url", "linked", "unlink"],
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
  const part = area.split(".")[1];
  return {
    row: `bindings.${area}`,
    binding: part === undefined ? "env.PATRONS" : `env.ACTIVITY.${part}`,
    access,
  };
}

/**
 * The read scopes the event rows ask for, which cover lookups too.
 *
 * @param m - A validated manifest.
 * @returns Scope names of the `activity` areas.
 */
function eventReadScopes(m: Manifest): string[] {
  const areas: ReadonlyArray<[string, (typeof ACTIVITY_PARTS)[number]]> = [
    ["wishlist_", "wishlist"],
    ["follow_", "follows"],
    ["progress_", "progress"],
    ["reading_status_", "progress"],
    ["rating_", "ratings"],
    ["review_", "reviews"],
  ];
  return (m.events?.consumers ?? []).flatMap((row) =>
    areas
      .filter(([prefix]) => row.type.startsWith(prefix))
      .map(([, part]) => `activity.${part}:read`),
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
    String.raw`(?<![\w$])(?:(ACTIVITY)(?![\w$])(?:${member}(?:${member})?)?|PATRONS(?![\w$])(?:${member})?)`,
    "g",
  );
  for (const { language, source } of sources) {
    for (const match of withoutComments(source, language).matchAll(call)) {
      const [, activity, part, method, patrons] = match;
      const area = activity ? `activity.${part ?? ""}` : "patrons";
      const name = (activity ? method : patrons) ?? "";
      if (Object.hasOwn(METHODS, area) && METHODS[area]?.includes(name)) {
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
