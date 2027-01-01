// Which sources the Worker's schedule may import by itself
// (docs/adr/global-catalog.md#turning-scheduled-imports-on).

/**
 * The sources that have a scheduled import. `podcast-transcripts` is a part of
 * `podcast-feeds` that can be left out: what is said in their episodes.
 * `vectors` embeds what Open Library changed.
 */
export const IMPORT_SOURCES = [
  "openlibrary",
  "wikidata",
  "librivox",
  "podcast-index",
  "podcast-feeds",
  "podcast-transcripts",
  "vectors",
] as const;

/** A source with a scheduled import. */
export type ImportSource = (typeof IMPORT_SOURCES)[number];

/**
 * A selected podcast snapshot has no writable feed state. Even a bad pin
 * must keep the live import, embedding and transcript queues idle.
 *
 * @param env - The Worker settings.
 * @param source - A podcast job.
 * @returns Whether this job can run against the live namespace.
 */
export function podcastImportEnabled(
  env: {
    /** Digest pin of the read-only catalog and search pair. */
    readonly PODCAST_RELEASE?: string;
    /** Operators must also opt in to each source. */
    readonly SCHEDULED_IMPORTS?: string;
  },
  source: "podcast-index" | "podcast-feeds" | "podcast-transcripts",
): boolean {
  return env.PODCAST_RELEASE === undefined && importEnabled(env.SCHEDULED_IMPORTS, source);
}

/**
 * Whether a source's scheduled import is turned on.
 *
 * @param setting - The SCHEDULED_IMPORTS variable: source names separated
 *   by commas. Unset or empty turns every import off.
 * @param source - The source.
 * @returns True when the setting names it.
 * @throws Error when the setting names a source that has no import, since
 *   a misspelled name would otherwise leave its import off unnoticed.
 */
export function importEnabled(setting: string | undefined, source: ImportSource): boolean {
  const named = (setting ?? "")
    .split(",")
    .map((name) => name.trim())
    .filter((name) => name !== "");
  const known: readonly string[] = IMPORT_SOURCES;
  for (const name of named)
    if (!known.includes(name))
      throw new Error(`SCHEDULED_IMPORTS names no import: ${JSON.stringify(name)}`);
  return named.includes(source);
}
