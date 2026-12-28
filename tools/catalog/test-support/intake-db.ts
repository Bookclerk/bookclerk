// The intake database for tests: the Workers runtime's own D1, with the
// schema of migrations/ applied (vitest.config.ts passes its text in).

import { env } from "cloudflare:workers";

/** The test bindings vitest.config.ts adds. */
interface TestEnv {
  /** A D1 database that starts empty. */
  readonly INTAKE: D1Database;
  /** The text of every file under migrations/, in order. */
  readonly INTAKE_SCHEMA: string;
}

/** Tables of the intake schema, emptied before each use. */
const TABLES = [
  "contributor_keys",
  "fingerprint_asks",
  "fingerprint_ask_subjects",
  "fingerprint_prints",
  "fingerprint_witnesses",
  "fingerprint_comparisons",
  "fingerprint_folded",
  "fold_queue",
  "fingerprint_key_marks",
  "edition_claims",
  "claim_queue",
  "claimed_editions",
  "claim_rows",
  "claim_shards",
  "content_files",
  "content_vectors",
  "content_queue",
  "content_published",
  "content_rows",
  "content_shards",
];

/**
 * The intake database with its schema and no rows.
 *
 * @returns The database.
 */
export async function emptyIntake(): Promise<D1Database> {
  const { INTAKE, INTAKE_SCHEMA } = env as unknown as TestEnv;
  const made = await INTAKE.prepare(
    "SELECT name FROM sqlite_master WHERE name = 'contributor_keys'",
  ).first();
  if (made === null) {
    const statements = INTAKE_SCHEMA.replaceAll(/^--.*$/gm, "")
      .split(";")
      .map((text) => text.trim())
      .filter((text) => text !== "");
    await INTAKE.batch(statements.map((text) => INTAKE.prepare(text)));
  }
  await INTAKE.batch(TABLES.map((table) => INTAKE.prepare(`DELETE FROM ${table}`)));
  return INTAKE;
}
