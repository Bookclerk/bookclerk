/**
 * Hash-delta scans: a storefront whose store has no "changed since" query
 * still sends the host only what changed since the account's last pass.
 *
 * The plugin declares a `SCAN_STATE` database in `plugin.toml`, returns
 * {@link scanDeltaMigrations} from `databaseMigrations`, opens a
 * {@link ScanDelta} at the top of `scan` and runs each store page through
 * {@link ScanDelta.page} inside {@link scanPage}. Each pass records a
 * fingerprint of every title it lists; a pass that started from the last
 * finished pass's `syncToken` returns only the titles whose fingerprint
 * changed, and on its last page the product ids that pass held and this one
 * no longer does.
 *
 * Tokens, generations and column keys are byte-for-byte the ones the Rust
 * `bookclerk-scan-delta` crate and the Python SDK's `scan_delta` write, so a
 * plugin can move between languages without the host starting over. A
 * fingerprint only has to match the same plugin's earlier passes: one moved
 * to another language reports every title as changed once.
 *
 * Without the binding (an operator who did not grant it) every pass is a full
 * listing and no token is issued; a token from when the binding was granted
 * is refused with `invalid_cursor`, so the host starts over.
 *
 * @module
 */

import type { DatabaseBinding, PreparedStatement } from "./db-execute.js";
import { streamsResults } from "./db-stream.js";
import type { DbValue } from "./db-value.js";
import { PluginError } from "./errors.js";
import type { PluginMigration, ScanBook, ScanParams } from "./generated.js";

/** Binding name a storefront declares for its scan fingerprints. */
export const SCAN_STATE_BINDING = "SCAN_STATE";

/** How long, in seconds, an idle account's passes are kept: 21 days. */
export const SCAN_DELTA_RETENTION_SECONDS = 21 * 24 * 60 * 60;

/** Prefix of every token this module writes; bumps if the layout changes. */
const LAYOUT = "hd1";

/** Domain separator of a title fingerprint's hash. */
const FINGERPRINT_DOMAIN = "bookclerk-scan-delta-fingerprint-v1\0";

/** Domain separator of a pass generation's hash. */
const GENERATION_DOMAIN = "bookclerk-scan-delta-generation-v1\0";

/** Domain separator of a column key's hash (account ids, store cursors). */
const KEY_DOMAIN = "bookclerk-scan-delta-key-v1\0";

/** Encodes text to UTF-8 for hashing. */
const UTF8 = new TextEncoder();

/**
 * The schema of the `SCAN_STATE` database, as one migration.
 *
 * @returns The migration list `databaseMigrations("SCAN_STATE")` returns.
 */
export function scanDeltaMigrations(): PluginMigration[] {
  return [
    {
      id: "scan-delta-v1",
      operations: [
        "CREATE TABLE IF NOT EXISTS scan_delta_titles (" +
          "account TEXT NOT NULL, " +
          "generation TEXT NOT NULL, " +
          "page TEXT NOT NULL, " +
          "product_id TEXT NOT NULL, " +
          "fingerprint INTEGER NOT NULL, " +
          "PRIMARY KEY (account, generation, product_id))",
        "CREATE INDEX IF NOT EXISTS scan_delta_titles_page " +
          "ON scan_delta_titles (account, generation, page, product_id)",
        "CREATE TABLE IF NOT EXISTS scan_delta_passes (" +
          "account TEXT NOT NULL, " +
          "generation TEXT NOT NULL, " +
          "finished INTEGER NOT NULL, " +
          "touched_at INTEGER NOT NULL, " +
          "PRIMARY KEY (account, generation))",
        "CREATE INDEX IF NOT EXISTS scan_delta_passes_touched " +
          "ON scan_delta_passes (touched_at)",
      ].map((value) => ({ kind: "schema" as const, value })),
    },
  ];
}

/**
 * {@link scanDeltaMigrations} for `binding`, or none for any other binding.
 *
 * @param binding - The binding name the host asked about.
 * @returns The scan-state migrations for `SCAN_STATE`, else an empty list.
 */
export function scanDeltaMigrationsFor(binding: string): PluginMigration[] {
  return binding === SCAN_STATE_BINDING ? scanDeltaMigrations() : [];
}

/** One store page after the delta filter. */
export interface DeltaPage {
  /** Titles to send: all of them on a full pass, the changed ones on a delta pass. */
  books: ScanBook[];
  /** On a delta pass's last page: product ids gone since the base pass. */
  removed: string[];
  /** On the last page with the binding granted: the account's next sync token. */
  syncToken: string;
  /** True when this reply replaces the account's whole listing (a full pass's last page). */
  complete: boolean;
}

/** One pass of one account's scan, with or without the scan-state database. */
export class ScanDelta {
  /**
   * @param db - The `SCAN_STATE` binding, or `undefined` when not granted.
   * @param account - Hashed account column key (16 hex digits).
   * @param base - Generation of the pass this one compares against, if any.
   * @param generation - This pass's generation (32 hex digits).
   */
  private constructor(
    private readonly db: DatabaseBinding | undefined,
    private readonly account: string,
    private readonly base: string | undefined,
    private readonly generation: string,
  ) {}

  /**
   * Opens the pass `params` names: records it on its first page and checks
   * that its base pass finished.
   *
   * @param db - The `SCAN_STATE` binding, or `undefined` when not granted.
   * @param params - The host's scan request.
   * @returns The pass.
   * @throws `PluginError` `invalid_cursor` when the sync token is not one this
   * plugin can use (malformed, unfinished, expired, or issued while the
   * binding was granted and it no longer is).
   */
  static async open(db: DatabaseBinding | undefined, params: ScanParams): Promise<ScanDelta> {
    const base = params.syncToken === "" ? undefined : parseScanDeltaToken(params.syncToken);
    const delta = new ScanDelta(
      db,
      await scanDeltaKey(UTF8.encode(params.accountId)),
      base,
      await scanDeltaGeneration(params.accountId, params.syncToken),
    );
    if (db === undefined) {
      // A token from when the binding was granted: start over.
      if (base !== undefined) throw staleToken();
      return delta;
    }
    if (params.cursor === "") await delta.start(db);
    if (base !== undefined) {
      const row = await db
        .prepare("SELECT finished FROM scan_delta_passes WHERE account = ? AND generation = ?")
        .bind(text(delta.account), text(base))
        .first();
      if (!isFinished(row)) throw staleToken();
    }
    return delta;
  }

  /**
   * Records one store page's titles and filters them to what changed.
   *
   * @param storeCursor - The store's own cursor for this page (`""` for the first).
   * @param books - Every title the store listed on this page.
   * @param last - True on the account's last store page.
   * @returns The titles to send, and on the last page the removals and token.
   * @throws `PluginError` `invalid_cursor` when another pass of the account
   * started meanwhile and cleared this one.
   */
  async page(storeCursor: string, books: ScanBook[], last: boolean): Promise<DeltaPage> {
    const db = this.db;
    if (db === undefined) return { books, removed: [], syncToken: "", complete: last };
    const pageKey = await scanDeltaKey(UTF8.encode(storeCursor));
    const inserts: PreparedStatement[] = [];
    for (const book of books) {
      inserts.push(
        db
          .prepare(
            "INSERT OR IGNORE INTO scan_delta_titles " +
              "(account, generation, page, product_id, fingerprint) VALUES (?, ?, ?, ?, ?)",
          )
          .bind(
            text(this.account),
            text(this.generation),
            text(pageKey),
            text(book.productId),
            int(await scanBookFingerprint(book)),
          )
          .asRun(),
      );
    }
    for await (const batch of db.chunk(inserts)) await db.batch(batch);
    let sent = books;
    if (this.base !== undefined) {
      const changed = new Set(
        await readIds(
          db,
          "SELECT p.product_id AS product_id FROM scan_delta_titles p " +
            "LEFT JOIN scan_delta_titles b " +
            "ON b.account = p.account AND b.generation = ? " +
            "AND b.product_id = p.product_id AND b.fingerprint = p.fingerprint " +
            "WHERE p.account = ? AND p.generation = ? AND p.page = ? " +
            "AND b.product_id IS NULL AND p.product_id > ? " +
            "ORDER BY p.product_id LIMIT ?",
          [text(this.base), text(this.account), text(this.generation), text(pageKey)],
        ),
      );
      sent = books.filter((book) => changed.has(book.productId));
    }
    const page: DeltaPage = { books: sent, removed: [], syncToken: "", complete: false };
    if (last) await this.finish(db, page);
    return page;
  }

  /**
   * Drops the account's other passes and expired passes, then records this one.
   *
   * @param db - The scan-state binding.
   */
  private async start(db: DatabaseBinding): Promise<void> {
    const now = nowSeconds();
    const keep = text(this.base ?? "");
    const expired = int(now - BigInt(SCAN_DELTA_RETENTION_SECONDS));
    const statements = [
      db
        .prepare("DELETE FROM scan_delta_titles WHERE account = ? AND generation <> ?")
        .bind(text(this.account), keep)
        .asRun(),
      db
        .prepare("DELETE FROM scan_delta_passes WHERE account = ? AND generation <> ?")
        .bind(text(this.account), keep)
        .asRun(),
      db
        .prepare(
          "DELETE FROM scan_delta_titles WHERE generation IN " +
            "(SELECT generation FROM scan_delta_passes WHERE touched_at < ?)",
        )
        .bind(expired)
        .asRun(),
      db.prepare("DELETE FROM scan_delta_passes WHERE touched_at < ?").bind(expired).asRun(),
      db
        .prepare(
          "INSERT OR IGNORE INTO scan_delta_passes " +
            "(account, generation, finished, touched_at) VALUES (?, ?, 0, ?)",
        )
        .bind(text(this.account), text(this.generation), int(now))
        .asRun(),
    ];
    for await (const batch of db.chunk(statements)) await db.batch(batch);
  }

  /**
   * Works out the removals, marks the pass finished and issues its token.
   *
   * @param db - The scan-state binding.
   * @param page - The last page's reply, completed in place.
   */
  private async finish(db: DatabaseBinding, page: DeltaPage): Promise<void> {
    page.complete = this.base === undefined;
    // Another pass of the account that started meanwhile deleted this pass's
    // row and the titles it had recorded, so `removed` worked out now would
    // name titles the account still holds.
    const live = await db
      .prepare("SELECT finished FROM scan_delta_passes WHERE account = ? AND generation = ?")
      .bind(text(this.account), text(this.generation))
      .first();
    if (live === null) throw clearedPass();
    if (this.base !== undefined) {
      page.removed = await readIds(
        db,
        "SELECT b.product_id AS product_id FROM scan_delta_titles b " +
          "LEFT JOIN scan_delta_titles p " +
          "ON p.account = b.account AND p.generation = ? " +
          "AND p.product_id = b.product_id " +
          "WHERE b.account = ? AND b.generation = ? " +
          "AND p.product_id IS NULL AND b.product_id > ? " +
          "ORDER BY b.product_id LIMIT ?",
        [text(this.generation), text(this.account), text(this.base)],
      );
    }
    const marked = await db
      .prepare(
        "UPDATE scan_delta_passes SET finished = 1, touched_at = ? " +
          "WHERE account = ? AND generation = ?",
      )
      .bind(int(nowSeconds()), text(this.account), text(this.generation))
      .run();
    // No row: another pass cleared this one while `removed` was being read,
    // so that list cannot be trusted either.
    if (marked.meta.changes === 0) throw clearedPass();
    page.syncToken = `${LAYOUT}.${this.generation}`;
  }
}

/**
 * Reads every row of a keyset-paged query, in pages the binding can return.
 *
 * `sql` ends with `AND <key> > ? ORDER BY <key> LIMIT ?`; this appends those
 * two binds. On a database that streams results it reads once with no
 * limit; otherwise it pages by `maxResultRows`, halving the page when a page
 * runs into `maxResultBytes`.
 *
 * @param db - The binding to read.
 * @param sql - The query, ending in the key comparison and limit.
 * @param binds - Binds before the two this appends.
 * @param key - The text column the query orders and pages by.
 * @returns Every row, in key order.
 * @throws `PluginError` from the database, or `internal` for a row without a
 * text `key`.
 */
export async function readKeyed(
  db: DatabaseBinding,
  sql: string,
  binds: DbValue[],
  key: string,
): Promise<Record<string, DbValue>[]> {
  const caps = await db.limits();
  const out: Record<string, DbValue>[] = [];
  if (streamsResults(caps)) {
    const rows = db
      .prepare(sql)
      .bind(...binds, text(""), int(BigInt("9223372036854775807")))
      .iterate();
    for await (const row of rows) out.push(row);
    return out;
  }
  const maxPage = Math.max(1, caps.maxResultRows);
  let pageSize = maxPage;
  let after = "";
  for (;;) {
    let rows: Record<string, DbValue>[];
    try {
      const read = await db
        .prepare(sql)
        .bind(...binds, text(after), int(BigInt(pageSize)))
        .all();
      rows = read.results ?? [];
    } catch (err) {
      if (err instanceof PluginError && err.limit?.limit === "maxResultBytes" && pageSize > 1) {
        pageSize = Math.floor(pageSize / 2);
        continue;
      }
      throw err;
    }
    for (const row of rows) {
      const cell = row[key];
      if (cell?.kind !== "text") {
        throw new PluginError("internal", `keyed read row has no text ${key}`);
      }
      after = cell.value;
      out.push(row);
    }
    if (rows.length < pageSize) return out;
    pageSize = Math.min(pageSize * 2, maxPage);
  }
}

/**
 * The `product_id` column of every row a keyed query returns.
 *
 * @param db - The binding to read.
 * @param sql - The query (see {@link readKeyed}).
 * @param binds - Binds before the paging pair.
 * @returns Product ids, in key order.
 */
async function readIds(db: DatabaseBinding, sql: string, binds: DbValue[]): Promise<string[]> {
  const rows = await readKeyed(db, sql, binds, "product_id");
  return rows.map((row) => {
    const cell = row["product_id"];
    // readKeyed already refused rows without a text product_id.
    return cell?.kind === "text" ? cell.value : "";
  });
}

/**
 * The generation a sync token names, if it is one this module writes.
 *
 * @param token - `ScanParams.syncToken` (non-empty).
 * @returns 32 lowercase hex digits.
 * @throws `PluginError` `invalid_cursor` for any other text.
 */
export function parseScanDeltaToken(token: string): string {
  const match = /^hd1\.([0-9a-f]{32})$/.exec(token);
  if (match?.[1] === undefined) throw staleToken();
  return match[1];
}

/**
 * The generation of the pass that starts from `syncToken` for `accountId`.
 *
 * @param accountId - The store account.
 * @param syncToken - The token the pass starts from (`""` on a full pass).
 * @returns 32 lowercase hex digits: the first 16 bytes of a domain-separated SHA-256.
 */
export async function scanDeltaGeneration(accountId: string, syncToken: string): Promise<string> {
  const digest = await sha256(
    concat(
      UTF8.encode(GENERATION_DOMAIN),
      UTF8.encode(accountId),
      new Uint8Array([0]),
      UTF8.encode(syncToken),
    ),
  );
  return hex(digest.subarray(0, 16));
}

/**
 * The column key stored for raw text (an account id or a store cursor), so
 * the database never holds the raw value.
 *
 * @param raw - The bytes to key.
 * @returns 16 lowercase hex digits: the first 8 bytes of a domain-separated SHA-256.
 */
export async function scanDeltaKey(raw: Uint8Array): Promise<string> {
  const digest = await sha256(concat(UTF8.encode(KEY_DOMAIN), raw));
  return hex(digest.subarray(0, 8));
}

/**
 * A title's fingerprint: any change to any field changes it.
 *
 * @param book - The title as the scan lists it.
 * @returns The first 8 bytes of a domain-separated SHA-256 of its JSON, as a
 * signed big-endian 64-bit integer.
 */
export async function scanBookFingerprint(book: ScanBook): Promise<bigint> {
  const digest = await sha256(
    concat(
      UTF8.encode(FINGERPRINT_DOMAIN),
      UTF8.encode(
        JSON.stringify(book, (_key, value: unknown) =>
          typeof value === "bigint" ? value.toString() : value,
        ),
      ),
    ),
  );
  return new DataView(digest.buffer, digest.byteOffset, 8).getBigInt64(0, false);
}

/**
 * SHA-256 of `bytes`.
 *
 * @param bytes - The input.
 * @returns The 32-byte digest.
 */
async function sha256(bytes: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(bytes)));
}

/**
 * Joins byte arrays.
 *
 * @param parts - The arrays, in order.
 * @returns One array holding them all.
 */
function concat(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/**
 * Lowercase hex of `bytes`.
 *
 * @param bytes - The input.
 * @returns Two hex digits per byte.
 */
function hex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Whether a `scan_delta_passes` row says the pass finished.
 *
 * @param row - What `first()` returned.
 * @returns True for a row whose `finished` is `1`.
 */
function isFinished(row: Record<string, DbValue> | DbValue | null): boolean {
  if (row === null || "kind" in row) return false;
  const cell = row["finished"];
  return cell?.kind === "int64" && cell.value === 1n;
}

/**
 * A TEXT bind.
 *
 * @param value - The text.
 * @returns The bind value.
 */
function text(value: string): DbValue {
  return { kind: "text", value };
}

/**
 * An INTEGER bind.
 *
 * @param value - The integer.
 * @returns The bind value.
 */
function int(value: bigint): DbValue {
  return { kind: "int64", value };
}

/**
 * Seconds since the Unix epoch.
 *
 * @returns The current time, whole seconds.
 */
function nowSeconds(): bigint {
  return BigInt(Math.floor(Date.now() / 1000));
}

/**
 * The error for a pass another pass of the same account cleared.
 *
 * @returns `invalid_cursor`, so the host starts over.
 */
function clearedPass(): PluginError {
  return new PluginError(
    "invalid_cursor",
    "another scan of this account replaced this one; start over",
  );
}

/**
 * The error for a sync token this plugin cannot use.
 *
 * @returns `invalid_cursor`, so the host starts over with a full listing.
 */
function staleToken(): PluginError {
  return new PluginError("invalid_cursor", "scan sync token is not one this plugin can use");
}
