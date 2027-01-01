/** Turn reviewed deployment settings into typed Wrangler bindings in the runner's checkout. */
import { readFileSync, writeFileSync } from "node:fs";
import { COLLECTIONS, type Collection } from "../field-format.ts";
import { MAX_UPDATE, type FieldRelease } from "../field-updates.ts";
import { selection } from "../search-routing.ts";

/** Launch targets are deliberately limited to the two checked-in configurations. */
type Target = "wrangler.toml" | "title-stage.toml";

/**
 * A set is collection=base or collection=base~update~bytes. Reject ambiguous duplicates,
 * path punctuation, oversized updates and extra TOML rather than evaluating input.
 *
 * @param input - Comma-separated public releases, or off.
 * @returns Selected release for each configured collection.
 */
export function selectedFields(input: string) {
  const result = new Map<Collection, string | FieldRelease>();
  if (!input || input === "off") return result;
  if (input.length > 1024) throw new Error("field selection too long");
  for (const entry of input.split(",")) {
    const match = /^([a-z]+)=([a-z0-9-]{1,64})(?:~([a-z0-9-]{1,64})~([1-9][0-9]{0,6}))?$/.exec(
      entry,
    );
    const collection = COLLECTIONS.find((name) => name === match?.[1]);
    if (!match || !collection || result.has(collection)) throw new Error("invalid field selection");
    const base = match[2]!,
      update = match[3],
      bytes = Number(match[4]);
    if (update && (bytes < 260 || bytes > MAX_UPDATE)) throw new Error("invalid field update size");
    result.set(collection, update ? { base, update, bytes } : base);
  }
  return result;
}

/** The catalog and search pair from which the reviewed public podcast fields were built. */
const PODCAST_SEED = "59657fc42004e55f0fec2ae447407a7f4c79f59eda2b6b1f8e5881fa98100833";

/** Build literal bindings only from validated values and matched release selections. */
export function configureIndex(
  source: string,
  fields: string,
  router: string,
  podcasts = "off",
): string {
  const entries = selectedFields(fields);
  for (const [collection, expected] of [
    ["show", "public-pod-1"],
    ["episode", "public-pod-2"],
  ] as const) {
    const selected = entries.get(collection);
    if (selected && (podcasts !== PODCAST_SEED || selected !== expected))
      throw new Error("podcast field generation does not match the selected catalog");
  }
  const bindings: string[] = [];
  if (router && router !== "off") {
    selection(router);
    bindings.push("SEARCH_ROUTING = " + JSON.stringify(router));
  }
  if (entries.size) {
    const pairs = Array.from(
      entries,
      ([name, value]) =>
        name +
        " = " +
        (typeof value === "string"
          ? JSON.stringify(value)
          : '{ base = "' +
            value.base +
            '", update = "' +
            value.update +
            '", bytes = ' +
            value.bytes +
            " }"),
    );
    bindings.push("FIELD_GENERATIONS = { " + pairs.join(", ") + " }");
  }
  if (!bindings.length) return source;
  if (!source.includes("[vars]\n") || /^(?:SEARCH_ROUTING|FIELD_GENERATIONS)\s*=/m.test(source))
    throw new Error("expected fresh Worker configuration");
  return source.replace("[vars]\n", "[vars]\n" + bindings.join("\n") + "\n");
}

/** Update only a clean runner's configuration. Secrets stay outside the file. */
function apply(target: Target) {
  const source = readFileSync(target, "utf8");
  writeFileSync(
    target,
    configureIndex(
      source,
      process.env["FIELD_SETS"] ?? "",
      process.env["ROUTING"] ?? "",
      process.env["PODCAST_RELEASE"],
    ),
  );
}
if (import.meta.main) {
  const target = process.argv[2];
  if (target !== "wrangler.toml" && target !== "title-stage.toml")
    throw new Error("unknown config");
  apply(target);
}
