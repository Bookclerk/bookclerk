// Wrangler already reads TOML. Use its raw reader here, never in a live isolate.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { it } from "vitest";
import { experimental_readRawConfig } from "wrangler";

/** The display fields in the repository's curated genre vocabulary. */
interface Vocabulary {
  /** One entry per stable identifier, across all four facets. */
  readonly concept: readonly {
    /** Stable vocabulary key. */
    id: string;
    /** Label for readers. */
    label: string;
    /** Broader concept's key. */
    parent?: string;
    /** Other names valid anywhere. */
    aliases?: string[];
    /** Names valid only under an ancestor. */
    local_aliases?: string[];
    /** Exact codes listed for this concept. */
    thema?: string[];
  }[];
  /** Store categories naming multiple concepts. */
  readonly alias: readonly { text: string; concepts: string[] }[];
  /** Metadata namespaces excluded before splitting a label. */
  readonly drop: { prefixes: string[] };
}

it("keeps the Worker's small display table in sync with the library vocabulary", () => {
  const source = new URL("../../crates/bookclerk-genres/vocab/vocabulary.toml", import.meta.url);
  const { rawConfig } = experimental_readRawConfig({ config: fileURLToPath(source) });
  const { concept, alias, drop } = rawConfig as unknown as Vocabulary;
  const labels = new Map(concept.map(({ id, label }) => [id, label]));
  assert.equal(new Set(labels.values()).size, concept.length);
  const name = (id: string): string => {
    const label = labels.get(id);
    assert.ok(label);
    return label;
  };
  const rows = (items: unknown[]) =>
    items.map((row) => "  " + JSON.stringify(row) + ",").join("\n");
  const update = "UPDATE_BOOK_LABELS=1 npm test -- genre-data.test.ts";
  const table = `// Generated from crates/bookclerk-genres/vocab/vocabulary.toml.
// To refresh, run \`${update}\` in tools/catalog.

/** Display label, parent label, aliases, local aliases and exact Thema codes. */
// prettier-ignore
export const CONCEPTS: readonly [string, string, string[], string[], string[]][] = [
${rows(concept.map((c) => [c.label, c.parent ? name(c.parent) : "", c.aliases ?? [], c.local_aliases ?? [], c.thema ?? []]))}
];

/** Combined categories and the labels they name. */
// prettier-ignore
export const COMBINED: readonly [string, string[]][] = [
${rows(alias.map((a) => [a.text, a.concepts.map(name)]))}
];

/** Source prefixes whose contents cannot identify a genre. */
// prettier-ignore
export const EXCLUDED = ${JSON.stringify(drop.prefixes)};
`;
  const file = new URL("./genre-data.ts", import.meta.url);
  if (process.env["UPDATE_BOOK_LABELS"] === "1") writeFileSync(file, table);
  assert.equal(readFileSync(file, "utf8"), table, update);
});
