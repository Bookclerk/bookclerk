/**
 * Sealed CI reports: private output of scheduled security workflows (fuzz
 * crashes, their triage, the OSV advisory verdicts), kept where only
 * maintainers can read it (docs/adr/sealed-ci-reports.md).
 *
 * POST /ci/sealed/<kind> — a workflow job uploads one report (an opaque
 *     gzip tar), authenticated by its GitHub Actions identity token
 *     (ci-identity.ts). The Worker encrypts it with `SEALED_REPORTS_KEY`,
 *     stores it in B2 under `sealed/<kind>/<id>.bin` and indexes it in D1
 *     until its kind's retention runs out.
 * GET  /ci/sealed/<id>   — a later job of the same workflow run reads it
 *     back (the fuzz triage job reads the batch job's crashes this way).
 *
 * Maintainers list and download reports from the dashboard
 * (dashboard/sealed.ts). Only reports a maintainer has to act on are kept
 * (docs/adr/sealed-report-lifetimes.md): an upload says whether it is one in
 * its `X-Sealed-Meta` header (sealed-meta.ts), a latest-only kind keeps one
 * report per branch, a fuzz triage report retires its run's crashes and is
 * kept until the advisories it backs are closed (`trackSealedRecords`), and
 * the cron sweep deletes expired ones.
 */

import { bearerToken, verifyCiToken, type CiIdentity } from "./ci-identity.ts";
import { CACHE_CONTROL } from "./cache-control.ts";
import type { Env } from "./env.ts";
import { all, first, run } from "./dashboard/db.ts";
import { buildIndex } from "./sealed-index.ts";
import { parseSealedMeta, trackRecords, type AdvisoryRecord } from "./sealed-meta.ts";

/** One kind of sealed report: which workflow may send it and how long it is kept. */
export type SealedKind = {
  /** The workflow file allowed to upload it. */
  workflow: string;
  /** Most days it is kept. */
  days: number;
  /** What it holds, for the dashboard. */
  label: string;
  /** When it is deleted, in a sentence, for the dashboard. */
  lifetime: string;
  /** Reports of this kind accepted in any 24 hours, kept or not. */
  dailyUploads: number;
  /**
   * `each` keeps every report; `latest` keeps only the newest report of a
   * branch, because each one is a full snapshot that replaces the last.
   */
  keep: "each" | "latest";
  /**
   * A kind this one replaces within the same workflow run: an upload of
   * this kind retires that run's reports of the other (the triage report
   * holds everything a maintainer needs from the crashes it read back).
   */
  consumes: string | null;
  /** True when the report is kept only while the advisories it backs are open. */
  tracksAdvisories: boolean;
};

/** Every kind of sealed report, by the name in its upload path. */
export const SEALED_KINDS: Readonly<Record<string, SealedKind>> = {
  "fuzz-crashes": {
    workflow: ".github/workflows/cflite-batch.yml",
    days: 7,
    label: "Fuzz crashes (inputs and batch log)",
    lifetime:
      "Handed from the batch job to the triage job; listed until the triage report of the same run is stored, and deleted after 7 days.",
    dailyUploads: 10,
    keep: "each",
    consumes: null,
    tracksAdvisories: false,
  },
  "fuzz-triage": {
    workflow: ".github/workflows/cflite-batch.yml",
    days: 90,
    label: "Fuzz crash triage (stacks, minimized inputs, logs)",
    lifetime:
      "Kept while any draft advisory it backs is open; deleted 14 days after the last one is closed or published, or after 90 days.",
    dailyUploads: 10,
    keep: "each",
    consumes: "fuzz-crashes",
    tracksAdvisories: true,
  },
  "osv-advisories-report": {
    workflow: ".github/workflows/osv-advisories.yml",
    days: 30,
    label: "OSV advisory verdicts",
    lifetime:
      "Only the newest report of a branch is kept, and only while an advisory needs a maintainer; replaced by the next scan, or deleted after 30 days.",
    dailyUploads: 100,
    keep: "latest",
    consumes: null,
    tracksAdvisories: false,
  },
};

/** How long a triage report outlives the last advisory it backs, ms. */
export const RECORD_GRACE_MS = 14 * 86_400_000;

/** How often the cron re-reads the advisories a triage report backs, ms. */
export const RECORD_CHECK_MS = 6 * 3_600_000;

/** Triage reports whose advisories one cron run re-reads. */
const RECORD_BATCH = 50;

/** Most rows the dashboard and the MCP list show. */
export const LIST_LIMIT = 500;

/** Largest report accepted, in bytes. */
export const MAX_SEALED_BYTES = 32 * 1024 * 1024;

/** Expired reports the cron sweep removes per run. */
const SWEEP_BATCH = 25;

/** Bytes that start every stored object, naming the format. */
const MAGIC = new TextEncoder().encode("BCS1");

/** AES-GCM nonce length, in bytes. */
const IV_BYTES = 12;

/** `/ci/sealed/<kind>`. */
const UPLOAD_PATH = /^\/ci\/sealed\/([a-z-]{1,40})$/;

/** `/ci/sealed/<id>`. */
const READ_PATH =
  /^\/ci\/sealed\/([0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$/;

/** A sealed report's ID: a lowercase version-4 UUID. */
export const SEALED_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

/** Where encrypted reports are kept (B2 in production, a map in tests). */
export type SealedStore = {
  /**
   * Stores one object.
   *
   * @param key - Object key.
   * @param bytes - Content.
   * @returns The stored object's file ID.
   */
  put(key: string, bytes: Uint8Array): Promise<string>;
  /**
   * Reads one object.
   *
   * @param fileId - From `put`.
   * @returns The content.
   */
  get(fileId: string): Promise<Uint8Array>;
  /**
   * Reads a byte range of one object.
   *
   * @param fileId - From `put`.
   * @param start - First byte.
   * @param length - Bytes wanted (at least 1).
   * @returns The bytes (fewer only when the object is shorter).
   */
  getRange(fileId: string, start: number, length: number): Promise<Uint8Array>;
  /**
   * Deletes every version of one object; an object already gone is not an error.
   *
   * @param key - Object key.
   */
  remove(key: string): Promise<void>;
};

/** A `sealed_reports` row. */
export type SealedRow = {
  /** Report ID. */
  id: string;
  /** Kind, a key of `SEALED_KINDS`. */
  kind: string;
  /** The workflow file that uploaded it. */
  workflow: string;
  /** The branch ref the workflow ran from. */
  ref: string;
  /** The commit. */
  sha: string;
  /** The workflow run. */
  run_id: number;
  /** The run's attempt. */
  run_attempt: number;
  /** B2 object key. */
  object_key: string;
  /** B2 file ID. */
  file_id: string;
  /** Plaintext size, bytes. */
  size: number;
  /** Upload time, Unix ms. */
  created_at: number;
  /** When the sweep deletes it, Unix ms. */
  expires_at: number;
  /** 'ready', 'unreadable', or null for a report uploaded before indexing (sealed-index.ts). */
  index_state: string | null;
  /** B2 key of the derived object, when ready. */
  index_key: string | null;
  /** Its B2 file ID. */
  index_file_id: string | null;
  /** Where the encrypted member list starts in it. */
  index_offset: number | null;
  /** The list's length. */
  index_length: number | null;
  /** Bytes in the unpacked tar stream. */
  unpacked: number | null;
  /** Members listed. */
  members: number | null;
  /** JSON array of the crash signatures it holds, or null (sealed-meta.ts). */
  signatures: string | null;
  /** JSON array of `{ghsa, state}` the cron last read, or null. */
  records: string | null;
  /** When the cron last read them, Unix ms, or null. */
  records_checked_at: number | null;
  /**
   * When a later report of its run consumed it, Unix ms, or null. A
   * consumed report is not listed but stays readable to its run until it
   * expires.
   */
  consumed_at: number | null;
};

/**
 * Reads the sealing key (sans-IO).
 *
 * @param text - `SEALED_REPORTS_KEY`: standard base64 of 32 random bytes, as
 *   `openssl rand -base64 32` prints it, with surrounding whitespace allowed.
 * @returns The key bytes, or null for anything else.
 */
export function parseSealKey(text: unknown): Uint8Array | null {
  if (typeof text !== "string") return null;
  const t = text.trim();
  if (!/^[A-Za-z0-9+/]{43}=$/.test(t)) return null;
  const bin = atob(t);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out.length === 32 ? out : null;
}

/**
 * The additional data bound into a report's encryption, so a stored object
 * cannot be served under another report's ID.
 *
 * @param id - Report ID.
 * @returns The bytes.
 */
function aad(id: string): Uint8Array {
  return new TextEncoder().encode(`bookclerk-sealed-v1:${id}`);
}

/**
 * Imports the sealing key for AES-GCM.
 *
 * @param raw - 32 key bytes.
 * @returns The key.
 */
function aesKey(raw: Uint8Array): Promise<CryptoKey> {
  return crypto.subtle.importKey("raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]);
}

/**
 * Encrypts one report for storage.
 *
 * @param raw - Sealing key bytes.
 * @param id - Report ID, bound as additional data.
 * @param plain - Report bytes.
 * @returns `BCS1 || nonce || AES-256-GCM ciphertext and tag`.
 */
export async function sealBytes(
  raw: Uint8Array,
  id: string,
  plain: Uint8Array,
): Promise<Uint8Array> {
  const iv = crypto.getRandomValues(new Uint8Array(IV_BYTES));
  const ct = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv, additionalData: aad(id) },
      await aesKey(raw),
      plain,
    ),
  );
  const out = new Uint8Array(MAGIC.length + IV_BYTES + ct.length);
  out.set(MAGIC, 0);
  out.set(iv, MAGIC.length);
  out.set(ct, MAGIC.length + IV_BYTES);
  return out;
}

/**
 * Decrypts one stored report.
 *
 * @param raw - Sealing key bytes.
 * @param id - Report ID it was sealed under.
 * @param stored - From `sealBytes`.
 * @returns The report bytes, or null when the object is not in this format
 *   or does not authenticate under this key and ID.
 */
export async function openBytes(
  raw: Uint8Array,
  id: string,
  stored: Uint8Array,
): Promise<Uint8Array | null> {
  if (stored.length < MAGIC.length + IV_BYTES + 16) return null;
  for (let i = 0; i < MAGIC.length; i++) if (stored[i] !== MAGIC[i]) return null;
  const iv = stored.slice(MAGIC.length, MAGIC.length + IV_BYTES);
  try {
    return new Uint8Array(
      await crypto.subtle.decrypt(
        { name: "AES-GCM", iv, additionalData: aad(id) },
        await aesKey(raw),
        stored.slice(MAGIC.length + IV_BYTES),
      ),
    );
  } catch {
    return null;
  }
}

/**
 * A JSON answer that is never cached.
 *
 * @param obj - Body.
 * @param status - HTTP status.
 * @returns The response.
 */
function json(obj: unknown, status: number): Response {
  return new Response(JSON.stringify(obj), {
    status,
    headers: { "Content-Type": "application/json", "Cache-Control": CACHE_CONTROL.noStore },
  });
}

/**
 * Reads a request body up to a byte limit.
 *
 * @param request - The request.
 * @param limit - Largest body accepted, bytes.
 * @returns The bytes, or null when the body is longer.
 */
async function readBytes(request: Request, limit: number): Promise<Uint8Array | null> {
  if (!request.body) return new Uint8Array(0);
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > limit) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out;
}

/**
 * The sealing key and index, when the Worker has both.
 *
 * @param env - Bindings.
 * @returns Key bytes and database, or null.
 */
function sealedConfig(env: Env): { key: Uint8Array; db: D1Database } | null {
  const key = parseSealKey(env.SEALED_REPORTS_KEY);
  return key && env.DASHBOARD_DB ? { key, db: env.DASHBOARD_DB } : null;
}

/**
 * Authenticates a workflow job.
 *
 * @param request - The request.
 * @param env - Bindings (`GITHUB_REPOSITORY`).
 * @param now - Unix ms.
 * @returns The job's identity, or the refusal to answer with.
 */
async function caller(request: Request, env: Env, now: number): Promise<CiIdentity | Response> {
  const token = bearerToken(request.headers.get("Authorization"));
  const repository = env.GITHUB_REPOSITORY ?? "";
  if (token === null) return json({ error: "unauthorized", reason: "no token" }, 401);
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repository))
    return json({ error: "not configured" }, 503);
  const who = await verifyCiToken(token, {
    audience: new URL(request.url).origin,
    repository,
    now,
  });
  if (typeof who === "string") return json({ error: "unauthorized", reason: who }, 401);
  return who;
}

/**
 * Answers the CI routes: `POST /ci/sealed/<kind>` and `GET /ci/sealed/<id>`.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param path - Normalized path.
 * @param store - Object storage.
 * @param now - Unix ms.
 * @returns The answer, or null for any other path.
 */
export async function sealedCiFetch(
  request: Request,
  env: Env,
  path: string,
  store: SealedStore,
  now: number = Date.now(),
): Promise<Response | null> {
  const read = READ_PATH.exec(path);
  const upload = read ? null : UPLOAD_PATH.exec(path);
  if (!read && !upload) return null;
  if (read && request.method !== "GET") return json({ error: "method not allowed" }, 405);
  if (upload && request.method !== "POST") return json({ error: "method not allowed" }, 405);
  const cfg = sealedConfig(env);
  if (!cfg) return json({ error: "not configured" }, 503);
  const who = await caller(request, env, now);
  if (who instanceof Response) return who;
  return read
    ? readBack(cfg, store, who, read[1] ?? "", now)
    : accept(request, cfg, store, who, upload?.[1] ?? "", now);
}

/**
 * Stores one uploaded report.
 *
 * @param request - The upload.
 * @param cfg - Key and index.
 * @param store - Object storage.
 * @param who - The uploading job.
 * @param kindName - Kind from the path.
 * @param now - Unix ms.
 * @returns 201 with the report's ID and dashboard URL when it is kept; 200
 *   with `kept: false` when its `X-Sealed-Meta` header says nothing in it
 *   needs a maintainer; 400 for an unreadable header or an empty body; 403
 *   when the job's workflow may not send this kind; 404 for an unknown kind;
 *   413 for a body over `MAX_SEALED_BYTES` or an archive past the index
 *   limits (`MAX_INDEXED_BYTES` unpacked, `MAX_TAR_MEMBERS` members); 429
 *   past the kind's `dailyUploads`. Either way a kept or unkept report
 *   retires the reports it replaces (`retire`).
 */
async function accept(
  request: Request,
  cfg: { key: Uint8Array; db: D1Database },
  store: SealedStore,
  who: CiIdentity,
  kindName: string,
  now: number,
): Promise<Response> {
  const kind = Object.hasOwn(SEALED_KINDS, kindName) ? SEALED_KINDS[kindName] : undefined;
  if (!kind) return json({ error: "unknown kind" }, 404);
  if (who.workflow !== kind.workflow)
    return json({ error: "workflow may not send this kind" }, 403);
  const meta = parseSealedMeta(request.headers.get("X-Sealed-Meta"));
  if (meta === null) return json({ error: "unreadable meta" }, 400);
  // Counted per kind, unkept uploads included, so one busy workflow cannot
  // use up another's allowance.
  const recent = await first<{ n: number }>(
    cfg.db,
    "SELECT COUNT(*) AS n FROM sealed_uploads WHERE kind = ? AND at > ?",
    kindName,
    now - 86_400_000,
  );
  if ((recent?.n ?? 0) >= kind.dailyUploads) return json({ error: "daily limit reached" }, 429);
  const plain = await readBytes(request, MAX_SEALED_BYTES);
  if (plain === null) return json({ error: "too large" }, 413);
  if (plain.length === 0) return json({ error: "empty" }, 400);
  await run(cfg.db, "INSERT INTO sealed_uploads (kind, at) VALUES (?, ?)", kindName, now);
  if (!meta.actionable) {
    await retire(cfg.db, kind, kindName, who, null, meta.retires, now);
    return json({ kept: false, kind: kindName }, 200);
  }
  const id = crypto.randomUUID();
  // The index first: an archive past the limits the MCP reader keeps is
  // refused outright, so every stored report can be read the same way.
  const built = await buildIndex(cfg.key, id, plain);
  if (built === "too_large") return json({ error: "archive too large to index" }, 413);
  const objectKey = `sealed/${kindName}/${id}.bin`;
  const indexKey = built === "unreadable" ? null : `sealed/${kindName}/${id}.idx`;
  const stored: string[] = [];
  const expiresAt = now + kind.days * 86_400_000;
  try {
    const indexFileId =
      built === "unreadable" || indexKey === null ? null : await store.put(indexKey, built.object);
    if (indexKey !== null) stored.push(indexKey);
    const fileId = await store.put(objectKey, await sealBytes(cfg.key, id, plain));
    stored.push(objectKey);
    await run(
      cfg.db,
      `INSERT INTO sealed_reports (id, kind, workflow, ref, sha, run_id, run_attempt, object_key, file_id, size, created_at, expires_at,
         index_state, index_key, index_file_id, index_offset, index_length, unpacked, members, signatures)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      id,
      kindName,
      who.workflow,
      who.ref,
      who.sha,
      who.runId,
      who.runAttempt,
      objectKey,
      fileId,
      plain.length,
      now,
      expiresAt,
      built === "unreadable" ? "unreadable" : "ready",
      indexKey,
      indexFileId,
      built === "unreadable" ? null : built.indexOffset,
      built === "unreadable" ? null : built.indexLength,
      built === "unreadable" ? null : built.index.unpacked,
      built === "unreadable" ? null : built.index.entries.length,
      meta.signatures.length > 0 ? JSON.stringify(meta.signatures) : null,
    );
  } catch (err) {
    // Nothing would ever find or expire an unindexed object.
    for (const key of stored) await store.remove(key).catch(() => undefined);
    throw err;
  }
  await retire(cfg.db, kind, kindName, who, id, meta.retires, now);
  const origin = new URL(request.url).origin;
  return json({ id, kind: kindName, expires_at: expiresAt, url: `${origin}/sealed/${id}` }, 201);
}

/**
 * Retires the reports an upload replaces. They leave the lists at once.
 *
 * - A latest-only kind: every earlier report of the kind from the same
 *   branch, since the upload is a newer full snapshot (or, when it was not
 *   kept, says nothing in the snapshot needs a maintainer any more). Their
 *   expiry moves to now, so the next cron sweep deletes them.
 * - A kind that consumes another: that kind's reports from the same
 *   workflow run, which the job has read back, unless the upload says the
 *   job did not finish with them (`retires` false). They are marked
 *   consumed and keep their expiry, so a re-run of the job (after a later
 *   step failed) can still read them back.
 *
 * @param db - Index.
 * @param kind - The upload's kind.
 * @param kindName - Its name.
 * @param who - The uploading job.
 * @param keptId - The stored report's ID, or null when it was not kept.
 * @param retiresConsumed - The upload's `retires`.
 * @param now - Unix ms.
 */
async function retire(
  db: D1Database,
  kind: SealedKind,
  kindName: string,
  who: CiIdentity,
  keptId: string | null,
  retiresConsumed: boolean,
  now: number,
): Promise<void> {
  if (kind.keep === "latest") {
    await run(
      db,
      "UPDATE sealed_reports SET expires_at = ? WHERE kind = ? AND ref = ? AND id != ? AND expires_at > ?",
      now,
      kindName,
      who.ref,
      keptId ?? "",
      now,
    );
  }
  if (kind.consumes !== null && retiresConsumed) {
    await run(
      db,
      "UPDATE sealed_reports SET consumed_at = ? WHERE kind = ? AND workflow = ? AND run_id = ? AND expires_at > ? AND consumed_at IS NULL",
      now,
      kind.consumes,
      who.workflow,
      who.runId,
      now,
    );
  }
}

/**
 * Reads a report back for a later job of the run that uploaded it.
 *
 * @param cfg - Key and index.
 * @param store - Object storage.
 * @param who - The reading job.
 * @param id - Report ID.
 * @param now - Unix ms.
 * @returns The report bytes, or 404 when there is no unexpired report with
 *   this ID for this workflow run (another run's reports are answered the
 *   same way).
 */
async function readBack(
  cfg: { key: Uint8Array; db: D1Database },
  store: SealedStore,
  who: CiIdentity,
  id: string,
  now: number,
): Promise<Response> {
  const row = await first<SealedRow>(
    cfg.db,
    "SELECT * FROM sealed_reports WHERE id = ? AND run_id = ? AND workflow = ? AND expires_at > ?",
    id,
    who.runId,
    who.workflow,
    now,
  );
  if (!row) return json({ error: "not found" }, 404);
  const plain = await openBytes(cfg.key, id, await store.get(row.file_id));
  if (plain === null) return json({ error: "unreadable" }, 500);
  return new Response(plain, {
    headers: {
      "Content-Type": "application/octet-stream",
      "Cache-Control": CACHE_CONTROL.noStore,
      "X-Content-Type-Options": "nosniff",
    },
  });
}

/**
 * Reads one report for a maintainer (dashboard/sealed.ts checks who).
 *
 * @param env - Bindings.
 * @param store - Object storage.
 * @param id - Report ID.
 * @param now - Unix ms.
 * @returns The row and bytes; null when there is no unexpired report with
 *   this ID; "unconfigured" without the key or index.
 */
export async function openSealed(
  env: Env,
  store: SealedStore,
  id: string,
  now: number,
): Promise<{ row: SealedRow; bytes: Uint8Array | null } | null | "unconfigured"> {
  const cfg = sealedConfig(env);
  if (!cfg) return "unconfigured";
  const row = await first<SealedRow>(
    cfg.db,
    "SELECT * FROM sealed_reports WHERE id = ? AND expires_at > ?",
    id,
    now,
  );
  if (!row) return null;
  return { row, bytes: await openBytes(cfg.key, id, await store.get(row.file_id)) };
}

/**
 * Unexpired reports, newest first.
 *
 * @param db - Index.
 * @param now - Unix ms.
 * @returns Up to `LIST_LIMIT` rows; callers say so when the list is full.
 */
export function listSealed(db: D1Database, now: number): Promise<SealedRow[]> {
  return all<SealedRow>(
    db,
    "SELECT * FROM sealed_reports WHERE expires_at > ? AND consumed_at IS NULL ORDER BY created_at DESC, id LIMIT ?",
    now,
    LIST_LIMIT,
  );
}

/**
 * Re-reads the advisories that unexpired fuzz triage reports back, records
 * them for the dashboard, and brings a report's expiry forward once all of
 * them are closed or published (`trackRecords`). Each report is checked at
 * most every `RECORD_CHECK_MS`.
 *
 * @param db - Index.
 * @param listAdvisories - Reads every repository advisory; `complete` is
 *   false when the listing was cut short, in which case no expiry moves.
 * @param now - Unix ms.
 * @returns How many reports were checked.
 */
export async function trackSealedRecords(
  db: D1Database,
  listAdvisories: () => Promise<{ advisories: AdvisoryRecord[]; complete: boolean }>,
  now: number,
): Promise<number> {
  const rows = await all<
    Pick<SealedRow, "id" | "kind" | "signatures" | "created_at" | "expires_at">
  >(
    db,
    `SELECT id, kind, signatures, created_at, expires_at FROM sealed_reports
       WHERE signatures IS NOT NULL AND expires_at > ?
         AND (records_checked_at IS NULL OR records_checked_at <= ?)
       ORDER BY records_checked_at, id LIMIT ?`,
    now,
    now - RECORD_CHECK_MS,
    RECORD_BATCH,
  );
  const tracked = rows.flatMap((r) => {
    const kind = SEALED_KINDS[r.kind];
    return kind?.tracksAdvisories === true ? [{ row: r, days: kind.days }] : [];
  });
  if (tracked.length === 0) return 0;
  const { advisories, complete } = await listAdvisories();
  // One batch, one D1 request: the cron's other tasks share the
  // invocation's query limit, so the refresh costs two calls whatever the
  // number of reports.
  const updates = tracked.map(({ row, days }) => {
    const meta = parseSealedMeta(
      JSON.stringify({ actionable: true, signatures: parseJson(row.signatures) }),
    );
    const decided = trackRecords(
      meta?.signatures ?? [],
      advisories,
      // From the kind's cap, not the current expiry: a reopened advisory
      // gets back the time an earlier closure took away.
      Number(row.created_at) + days * 86_400_000,
      RECORD_GRACE_MS,
    );
    return db
      .prepare(
        "UPDATE sealed_reports SET records = ?, records_checked_at = ?, expires_at = ? WHERE id = ?",
      )
      .bind(
        JSON.stringify(decided.records),
        now,
        complete ? decided.expiresAt : Number(row.expires_at),
        row.id,
      );
  });
  await db.batch(updates);
  return tracked.length;
}

/**
 * Parses a stored JSON column.
 *
 * @param text - Column value.
 * @returns The value, or null when it does not parse.
 */
function parseJson(text: string | null): unknown {
  if (text === null) return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

/**
 * Deletes expired reports from storage and the index (the cron sweep).
 *
 * @param db - Index.
 * @param store - Object storage.
 * @param now - Unix ms.
 * @returns How many were deleted.
 */
export async function sweepSealed(
  db: D1Database,
  store: SealedStore,
  now: number,
): Promise<number> {
  const rows = await all<{ id: string; object_key: string; index_key: string | null }>(
    db,
    "SELECT id, object_key, index_key FROM sealed_reports WHERE expires_at <= ? ORDER BY expires_at LIMIT ?",
    now,
    SWEEP_BATCH,
  );
  let deleted = 0;
  for (const row of rows) {
    // The object goes first: a row left behind is retried next time, an
    // object left behind would be found by nothing.
    if (row.index_key !== null) await store.remove(row.index_key);
    await store.remove(row.object_key);
    await run(db, "DELETE FROM sealed_reports WHERE id = ?", row.id);
    deleted++;
  }
  // Upload counts only matter for a day (SealedKind.dailyUploads).
  await run(db, "DELETE FROM sealed_uploads WHERE at <= ?", now - 86_400_000);
  return deleted;
}
