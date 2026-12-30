/**
 * Bookclerk diagnostics Worker (deployed via GitHub Actions + wrangler-action).
 *
 * POST /submit  — clients send redacted JSON; validated + enriched → B2
 * GET  /report  — GitHub Action pulls new objects since `since`, or since the
 *                 stored cursor with `cursor=stored` (secret key); with
 *                 `unfiled=1` it skips reports an issue already lists and
 *                 links reports whose error signature an open issue tracks
 *                 to that issue instead of returning them
 * POST /report/cursor — GitHub Action stores where its last pull ended
 *                 (secret key; see ingest-cursor.ts)
 * POST /triage  — GitHub Action sends the sanitized batch; Workers AI returns
 *                 an issue plan, under a daily neuron budget (secret key; see
 *                 triage.ts)
 * POST /ci/sealed/<kind> — a security workflow job uploads a private
 *                 report, authenticated by its GitHub Actions identity
 *                 token; GET /ci/sealed/<id> reads it back within the same
 *                 run (see sealed-reports.ts)
 * GET  /health  — liveness
 *
 * With the dashboard configured (see dashboard/routes.ts), `/` is the
 * GitHub sign-in page and `/dash`, `/reports`, `/reports/<id>` and `/issues`
 * serve organization members, and `/sealed` lists sealed CI reports for
 * repository maintainers (dashboard/sealed.ts); without it `/` answers like
 * `/health`. With the dashboard and OAUTH_KV, `/mcp` is a read-only MCP
 * server for members' agents (mcp-oauth.ts, mcp-server.ts).
 *
 * Object layout: diagnostics/<version>/<report_id>.json
 *
 * /report selects objects whose path version is the latest *stable* GitHub
 * release, newer (e.g. prerelease of a future version), or a packaging
 * derivative of that release. With no GitHub releases yet, all versions match.
 *
 * Secrets (set by deploy workflow from GitHub secrets):
 *   B2_KEY_ID, B2_APPLICATION_KEY, B2_BUCKET_ID
 *   REPORT_API_KEY          — required for /report, /report/cursor, /triage,
 *                             /issues/notify, /issues/attach,
 *                             /issues/summaries and /issues/summary
 *   GITHUB_TOKEN            — optional; higher GitHub API rate limits
 *   SEALED_REPORTS_KEY      — optional; the AES-256 key sealed CI reports are
 *                             encrypted with (created by the deploy workflow,
 *                             never held anywhere else)
 *   GITHUB_APP_CLIENT_ID, GITHUB_APP_CLIENT_SECRET, GITHUB_APP_PRIVATE_KEY
 *                           — optional; the automation App, for dashboard
 *                             sign-in, read-only issue sync and the owner's
 *                             "Update GitHub now" comment edit (issues: write)
 *
 * Vars:
 *   GITHUB_REPOSITORY       — owner/repo for releases/latest (e.g. Bookclerk/bookclerk)
 *   TRIAGE_MODEL            — optional; Workers AI model for /triage
 *   TRIAGE_DAILY_NEURONS    — optional; /triage neuron cap per UTC day
 *
 * Bindings: AI (Workers AI), TRIAGE_BUDGET (KV, the daily neuron ledger),
 * DASHBOARD_DB (D1, the dashboard's report index and sessions), OAUTH_KV
 * (KV, MCP grants and tokens; see mcp-oauth.ts), MCP_LIMIT (rate limit on
 * MCP tool calls), SUBMIT_LIMIT, SUBMIT_STEADY_LIMIT and CHECKIN_LIMIT (rate limits on the open
 * routes, per sender's network; see client-network.ts), ASSETS
 * (dashboard styles, script and fonts under /static/), LIVE (the LiveHub
 * Durable Object that pushes "changed" to open dashboard pages; see
 * dashboard/live.ts).
 *
 * REPORT_API_KEY only ever lives in the Worker and the GitHub Actions
 * secrets; Bookclerk builds carry the collector URL, never this key.
 */

import {
  MAX_ATTACH_BODY_CHARS,
  githubConfig,
  listRepositoryAdvisories,
  parseAttachRequest,
  parseIssueNotify,
  parseSummaryDone,
} from "./dashboard/github.ts";
import { reportIdOf } from "./dashboard/report-ids.ts";
import { announceChange } from "./dashboard/live.ts";
import { triageItem } from "./dashboard/triage-now.ts";
import { CACHE_CONTROL } from "./cache-control.ts";
import { withCrossOriginPolicy } from "./cross-origin.ts";
import {
  dashboardFetch,
  dashboardFiledReportIds,
  dashboardIndexSubmitted,
  dashboardIssueNotify,
  dashboardTriageAttach,
  dashboardIssueSummaries,
  dashboardLinkBySignature,
  dashboardSummarySent,
  dashboardMatchClosed,
  dashboardScheduled,
  indexCap,
} from "./dashboard/routes.ts";
import {
  MAX_CHECKIN_CHARS,
  checkinDailyRows,
  installKey,
  isInstallId,
  parseCheckin,
  pruneUsage,
  recordCheckin,
} from "./checkin.ts";
import { BURST_SHARE, withinSenderLimit } from "./client-network.ts";
import { sweepDemoRuns } from "./demo-runs.ts";
import { countArrival } from "./arrivals.ts";
import { parseVisit, pruneVisits, recordVisit } from "./visits.ts";
import { lookupFetch } from "./lookup.ts";
import { authorizationServer, cleanupRevoked, mcpOAuthFetch } from "./mcp-oauth.ts";
import { sealedFetch } from "./dashboard/sealed.ts";
import {
  parseSealKey,
  sealedCiFetch,
  sweepSealed,
  trackSealedRecords,
  type SealedStore,
} from "./sealed-reports.ts";
import { newAccessCode, pruneAccess, storeAccess } from "./report-access.ts";
import {
  acknowledge,
  admit,
  remainingQuota,
  pending,
  queueCap,
  repairPage,
} from "./ingest-queue.ts";
import { MAX_CURSOR_CHARS, commitCursor, parseCursor, readCursor } from "./ingest-cursor.ts";
import { handleTriage, readBytesCapped, readCapped } from "./triage.ts";
import { looksLikeSecretLeak, MAX_SUBMIT_BYTES, parseSubmit } from "./submit.ts";
import { extractVersionFromKey, normalizeVersion, versionAcceptable } from "./version-filter.ts";
import {
  decodeVersionPage,
  MAX_STORED_REPORT_CHARS,
  type B2Access,
  type B2Auth,
} from "./dashboard/storage.ts";
import type { Background, Env } from "./env.ts";
import { asObject, isObject, type JsonObject } from "./json.ts";

// The Durable Object class must be exported from the main module.
export { LiveHub } from "./dashboard/live.ts";

/** One report `GET /report` returns. */
export type PulledReport = {
  /** The stored object's `report_id`, or null when it has none. */
  report_id: unknown;
  /** Object key. */
  file_name: string;
  /** B2 file ID. */
  file_id: string;
  /** Upload time, Unix ms. */
  upload_timestamp_ms: number;
  /** Size in bytes. */
  content_length: number;
  /** Version from the object key, or null. */
  object_version: string | null;
  /** The closed issue the report regresses, or null. */
  regression_of: {
    issue: number;
    fixed_in: string;
    pr_number: number | null;
    title: string;
  } | null;
  /** The stored object. */
  report: unknown;
  /** The report as the triage model reads it (`triageItem`). */
  triage_item: JsonObject;
};

/** A report `GET /report` linked to an issue instead of returning it. */
export type LinkedReport = {
  /** Report UUID. */
  report_id: string;
  /** The issue it joined. */
  issue: number | undefined;
  /** That issue's state. */
  state: "open" | "closed";
};

/** The answer to `GET /report`. */
export type ReportAnswer = {
  /** Always true. */
  ok: true;
  /** Cursor the pull started from: upload time, Unix ms. */
  since: number;
  /** Cursor the pull started from: object name. */
  after: string;
  /** Where the starting cursor came from. */
  cursor_source: "stored" | "query";
  /** Cursor for the next pull: upload time. */
  next_since: number;
  /** Cursor for the next pull: object name. */
  next_after: string;
  /** Admission id of the last pending row examined, for a queued pull. */
  queue_through?: number;
  /** Age of the oldest unacknowledged submission on this pull. */
  oldest_pending_ms?: number;
  /** Number of queue rows considered, including skipped reports. */
  examined?: number;
  /** Reports returned. */
  count: number;
  /** Whether more reports wait past this pull. */
  truncated: boolean;
  /** Whether the bucket listing hit its page cap. */
  list_truncated: boolean;
  /** Version reports must reach, or null for all. */
  baseline_version: string | null;
  /** Where the baseline came from. */
  baseline_source: string;
  /** Reports passed over for their version. */
  skipped_version: number;
  /** Reports passed over as unreadable. */
  skipped_corrupt: number;
  /** Reports passed over because an issue lists them. */
  skipped_filed: number;
  /** Whether the filed filter was on. */
  filed_filter: "on" | "off";
  /** Reports linked to an open issue by signature. */
  linked_signature: number;
  /** Reports linked instead of returned. */
  linked: LinkedReport[];
  /** Returned reports that regress a closed issue. */
  regressions: number;
  /** The reports. */
  reports: PulledReport[];
};

/** The answer to `POST /report/cursor`. */
export type CursorAnswer = {
  /** Always true. */
  ok: true;
  /** Whether the stored cursor moved. */
  advanced: boolean;
  /** Stored cursor: upload time, Unix ms. */
  since: number;
  /** Stored cursor: object name. */
  after: string;
};

/** An error answer. */
export type ErrorAnswer = {
  /** What went wrong. */
  error: string;
  /** The failed upstream stage, for callers with the report key. */
  detail?: string;
};

const DIAGNOSTICS_PREFIX = "diagnostics/";
const MAX_REPORT_FILES = 100;

/**
 * A call to B2 or GitHub failed. The message names the stage, the HTTP
 * status and, for B2, its short error code, and never carries credentials or
 * response bodies, so it is safe to return to an authenticated caller.
 */
export class UpstreamError extends Error {
  /** Whether B2 says the exact requested version no longer exists. */
  readonly missingFile: boolean;

  /**
   * @param stage - Which call failed, e.g. "b2 list".
   * @param status - HTTP status of the failed response.
   * @param code - Upstream error code, kept only when it is a short
   *   lowercase identifier.
   */
  constructor(stage: string, status: number = 0, code: string | undefined = undefined) {
    const parts = [`${stage} failed`];
    if (status) parts.push(`HTTP ${status}`);
    if (typeof code === "string" && /^[a-z_]{1,40}$/.test(code)) parts.push(code);
    super(parts.join(": "));
    this.name = "UpstreamError";
    this.missingFile = status === 404 || (status === 400 && code === "file_not_present");
  }
}

/** Longest B2 error body, in UTF-16 units, parsed when looking for its error code. */
const MAX_B2_ERROR_CHARS = 4096;

/** Byte limit for a single diagnostics upload's B2 file metadata. */
const MAX_B2_RECEIPT_BYTES = 64 * 1024;

/**
 * @param text - The B2 upload response body, or null if reading it failed.
 * @returns Its opaque file ID, using the B2 destination's 1–256 visible
 * ASCII byte limit, or null for an invalid or oversized receipt.
 */
export function parseB2UploadReceipt(text: string | null): string | null {
  if (text === null || text.length > MAX_B2_RECEIPT_BYTES) return null;
  if (new TextEncoder().encode(text).byteLength > MAX_B2_RECEIPT_BYTES) return null;
  try {
    const id = asObject(JSON.parse(text)).fileId;
    return typeof id === "string" && id.length > 0 && id.length <= 256 && !/[^!-~]/.test(id)
      ? id
      : null;
  } catch {
    return null;
  }
}

/**
 * Reads B2's error code from an error response body. Sans-IO, so the fuzz
 * test drives the same code the Worker runs.
 *
 * @param text - The response body (from B2, untrusted).
 * @returns The body's `code` when the body is a JSON
 *   object of at most `MAX_B2_ERROR_CHARS` UTF-16 units whose `code` is a
 *   lowercase identifier of 1 to 40 characters, else undefined.
 */
export function b2ErrorCode(text: string): string | undefined {
  if (typeof text !== "string" || text.length > MAX_B2_ERROR_CHARS) return undefined;
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(body)) return undefined;
  const code = body.code;
  return typeof code === "string" && /^[a-z_]{1,40}$/.test(code) ? code : undefined;
}

/**
 * Builds the UpstreamError for a failed B2 response.
 *
 * @param stage - Which call failed.
 * @param res - The failed response.
 * @returns The error to throw.
 */
async function b2Error(stage: string, res: Response): Promise<UpstreamError> {
  let text;
  try {
    // Stops reading past the limit (null), so an oversized error body
    // costs no more than the limit before it is dropped.
    text = (await readCapped(res, MAX_B2_ERROR_CHARS)) ?? "";
  } catch {
    text = "";
  }
  return new UpstreamError(stage, res.status, b2ErrorCode(text));
}

/**
 * Calls fetch, turning a rejected request (DNS, TLS, connection reset) into
 * an UpstreamError for `stage`. The runtime's own message is dropped, since
 * it can echo the URL or headers.
 *
 * @param stage - Which call this is, e.g. "b2 list".
 * @param url - Request URL.
 * @param init - Request options.
 * @returns The response, whatever its status.
 */
async function upstreamFetch(stage: string, url: string, init: RequestInit): Promise<Response> {
  try {
    return await fetch(url, init);
  } catch {
    throw new UpstreamError(stage);
  }
}

/**
 * One-line description of a thrown value for the Worker log.
 *
 * @param err - What was thrown.
 * @returns Its name and message, or its string form.
 */
function errorText(err: unknown): string {
  return err instanceof Error ? `${err.name}: ${err.message}` : String(err);
}

/**
 * The collector's robots.txt: no crawler may read any page, and the content
 * signals (Cloudflare's Content Signals Policy, contentsignals.org) refuse
 * search, AI input, AI training and any reuse. Nothing here is public
 * content: the dashboard is for maintainers and the rest is an API.
 */
export const ROBOTS_TXT = `# As a condition of accessing this website, you agree to abide by the
# following content signals:

# (a)  If a content-signal = yes, you may collect content for the
#      corresponding use.
# (b)  If a content-signal = no, you may not collect content for the
#      corresponding use.
# (c)  If the website operator does not include a content signal for a
#      corresponding use, the website operator neither grants nor restricts
#      permission via content signal with respect to the corresponding use.

# The content signals and their meanings are:

# search: building a search index and providing search results (e.g., returning
#         hyperlinks and short excerpts from your website's contents). Search
#         does not include providing AI-generated search summaries.
# ai-input: inputting content into one or more AI models (e.g., retrieval
#           augmented generation, grounding, or other real-time taking of
#           content for generative AI search answers).
# ai-train: training or fine-tuning AI models.
# use: what may be kept and reused after accessing the content. "immediate"
#      means interact, but store and reuse nothing.

# ANY RESTRICTIONS EXPRESSED VIA CONTENT SIGNALS ARE EXPRESS RESERVATIONS OF
# RIGHTS UNDER ARTICLE 4 OF THE EUROPEAN UNION DIRECTIVE 2019/790 ON COPYRIGHT
# AND RELATED RIGHTS IN THE DIGITAL SINGLE MARKET.

User-agent: *
Content-Signal: search=no, ai-input=no, ai-train=no, use=immediate
Disallow: /
`;

// The private entrypoint for the demo's run events and other Workers' visits (no route).
export { DemoRuns } from "./demo-runs.ts";

export default {
  /**
   * Answers one request, with a `Cache-Control` from the cache-class table
   * (see {@link withCacheClass}) and the closed cross-origin headers (see
   * {@link withCrossOriginPolicy}) on every answer.
   *
   * @param request - The incoming request.
   * @param env - Bindings.
   * @param ctx - The request context.
   * @returns The response.
   */
  async fetch(request: Request, env: Env, ctx: Background): Promise<Response> {
    return withCrossOriginPolicy(withCacheClass(await respond(request, env, ctx)));
  },

  async scheduled(_controller, env, ctx): Promise<void> {
    const now = Date.now();
    ctx.waitUntil(dashboardScheduled(env, now, b2Access(env)));
    const db = env.DASHBOARD_DB;
    if (db) {
      if (env.B2_BUCKET_ID) ctx.waitUntil(reconcileQueue(env, db));
      ctx.waitUntil(
        pruneUsage(db, now).catch((err: unknown) => {
          console.error(`usage prune failed: ${err instanceof Error ? err.message : String(err)}`);
        }),
      );
      // Once a day, on the first run after midnight UTC (the cron runs every
      // 30 minutes): access codes outlive their reports by a day at most.
      if (now % 86_400_000 < 30 * 60_000) {
        ctx.waitUntil(
          pruneAccess(db, now).catch((err: unknown) => {
            console.error(`access prune failed: ${errorText(err)}`);
          }),
        );
        ctx.waitUntil(
          pruneVisits(db, now).catch((err: unknown) => {
            console.error(`visit prune failed: ${errorText(err)}`);
          }),
        );
      }
      if (parseSealKey(env.SEALED_REPORTS_KEY) && env.B2_BUCKET_ID) {
        ctx.waitUntil(
          sweepSealed(db, b2SealedStore(env), now).catch((err: unknown) => {
            console.error(`sealed report sweep failed: ${errorText(err)}`);
          }),
        );
        const gh = githubConfig(env);
        if (gh) {
          ctx.waitUntil(
            trackSealedRecords(db, () => listRepositoryAdvisories(gh, now), now).catch(
              (err: unknown) => {
                console.error(`sealed report advisory check failed: ${errorText(err)}`);
              },
            ),
          );
        }
      }
      if (env.OAUTH_KV) {
        // Expired MCP grants and tokens. Purging reads keys, never the
        // issuer, so any valid origin builds the server.
        ctx.waitUntil(
          authorizationServer("https://diagnostics.invalid")
            .purgeExpiredData(env)
            .catch((err: unknown) => {
              console.error(`MCP token purge failed: ${errorText(err)}`);
            }),
        );
        // Grants of approvals revoked in D1 whose removal from KV failed
        // or has not run yet (calls already stop at the D1 check).
        ctx.waitUntil(
          cleanupRevoked(env, db, "https://diagnostics.invalid", now).catch((err: unknown) => {
            console.error(`MCP grant cleanup failed: ${errorText(err)}`);
          }),
        );
      }
      ctx.waitUntil(
        sweepDemoRuns(db, Math.floor(now / 1000))
          .then(async (closed) => {
            if (closed > 0) await announceChange(env);
          })
          .catch((err: unknown) => {
            console.error(
              `demo run sweep failed: ${err instanceof Error ? err.message : String(err)}`,
            );
          }),
      );
    }
  },
} satisfies ExportedHandler<Env>;

/**
 * Answers one request, before {@link withCacheClass}.
 *
 * @param request - The incoming request.
 * @param env - Bindings.
 * @param ctx - The request context.
 * @returns The response.
 */
async function respond(request: Request, env: Env, ctx: Background): Promise<Response> {
  const url = new URL(request.url);
  const path = url.pathname.replace(/\/+$/, "") || "/";

  if (path === "/robots.txt" && (request.method === "GET" || request.method === "HEAD")) {
    return new Response(request.method === "HEAD" ? null : ROBOTS_TXT, {
      headers: {
        "Content-Type": "text/plain; charset=utf-8",
        "Cache-Control": CACHE_CONTROL.hour,
        "X-Content-Type-Options": "nosniff",
      },
    });
  }

  try {
    const mcp = await mcpOAuthFetch(request, env, ctx, path, {
      b2: b2Access(env),
      sealed: b2SealedStore(env),
      now: Date.now(),
    });
    if (mcp) return mcp;

    const page = await dashboardFetch(request, env, ctx, path, b2Access(env));
    if (page) return page;

    const lookup = await lookupFetch(request, env, path, b2Access(env));
    if (lookup) {
      // The one page here meant for people outside the project.
      ctx.waitUntil(
        countArrival("reports", request, lookup, async (report) => {
          const visit = parseVisit(report);
          if (visit && env.DASHBOARD_DB) await recordVisit(env.DASHBOARD_DB, visit, Date.now());
        }),
      );
      return lookup;
    }

    const sealedCi = await sealedCiFetch(request, env, path, b2SealedStore(env));
    if (sealedCi) return sealedCi;

    const sealed = await sealedFetch(request, env, path, b2SealedStore(env));
    if (sealed) return sealed;

    if (request.method === "GET" && (path === "/" || path === "/health")) {
      const origin = new URL(request.url).origin;
      return json({
        ok: true,
        service: "bookclerk-diagnostics",
        url: origin,
      });
    }

    // Awaited so a rejection lands in the catch below instead of escaping
    // as Cloudflare's opaque error 1101.
    if (request.method === "POST" && path === "/submit") {
      return await handleSubmit(request, env, ctx);
    }

    if (request.method === "POST" && path === "/checkin") {
      return await handleCheckin(request, env);
    }

    if (request.method === "GET" && path === "/report") {
      return await handleReport(request, env, url);
    }

    if (request.method === "POST" && path === "/report/cursor") {
      if (!requireReportAuth(request, env)) {
        return json({ error: "unauthorized" }, 401);
      }
      return await handleCursorCommit(request, env);
    }

    if (request.method === "POST" && path === "/issues/notify") {
      if (!requireReportAuth(request, env)) {
        return json({ error: "unauthorized" }, 401);
      }
      return await handleIssueNotify(request, env);
    }

    if (request.method === "POST" && path === "/issues/attach") {
      if (!requireReportAuth(request, env)) {
        return json({ error: "unauthorized" }, 401);
      }
      return await handleTriageAttach(request, env);
    }

    if (request.method === "GET" && path === "/issues/summaries") {
      if (!requireReportAuth(request, env)) {
        return json({ error: "unauthorized" }, 401);
      }
      const summaries = await dashboardIssueSummaries(env, Date.now());
      if (summaries === null) return new Response(null, { status: 204 });
      return json({ issues: summaries });
    }

    if (request.method === "POST" && path === "/issues/summary") {
      if (!requireReportAuth(request, env)) {
        return json({ error: "unauthorized" }, 401);
      }
      return await handleSummaryDone(request, env);
    }

    if (request.method === "POST" && path === "/triage") {
      if (!requireReportAuth(request, env)) {
        return json({ error: "unauthorized" }, 401);
      }
      return await handleTriage(request, env);
    }

    return json({ error: "not found" }, 404);
  } catch (err) {
    console.error(`${request.method} ${path} failed: ${errorText(err)}`);
    if (err instanceof UpstreamError) {
      // Only callers holding the report key learn which upstream failed;
      // the messages carry a stage, an HTTP status and a short code only.
      const detail = requireReportAuth(request, env) ? { detail: err.message } : {};
      return json({ error: "upstream failed", ...detail }, 502);
    }
    return json({ error: "internal error" }, 500);
  }
}

/**
 * Gives an answer without a `Cache-Control` the {@link CACHE_CONTROL}
 * `noStore` class, as bookclerkd's middleware does: the 204s, the live-update
 * errors and anything a route adds later are never kept. A WebSocket
 * upgrade (101) is left alone.
 *
 * @param response - The route's answer.
 * @returns The same answer, or a copy with `Cache-Control: no-store`.
 */
export function withCacheClass(response: Response): Response {
  if (response.status === 101 || response.headers.has("Cache-Control")) return response;
  const out = new Response(response.body, response);
  out.headers.set("Cache-Control", CACHE_CONTROL.noStore);
  return out;
}

/**
 * The B2 helpers the dashboard reads stored reports with.
 *
 * @param env - Worker bindings.
 * @returns Helpers bound to this
 *   Worker's B2 credentials.
 */
function b2Access(env: Env): B2Access {
  return {
    authorize: () => b2Authorize(env),
    downloadById: (auth, fileId) => b2DownloadById(auth, fileId),
    deleteObject: (auth, objectKey) => b2DeleteObject(auth, env.B2_BUCKET_ID ?? "", objectKey),
    bucketId: env.B2_BUCKET_ID ?? "",
  };
}

/**
 * The sealed CI reports' object storage: this Worker's B2 bucket, under
 * `sealed/`, which the report ingest never lists.
 *
 * @param env - Worker bindings.
 * @returns A store that authorizes with B2 on first use.
 */
export function b2SealedStore(env: Env): SealedStore {
  let auth: Promise<B2Auth> | null = null;
  const authorized = (): Promise<B2Auth> => (auth ??= b2Authorize(env));
  return {
    put: async (key, bytes) => {
      const upload = await b2GetUploadUrl(await authorized(), env.B2_BUCKET_ID ?? "");
      return (await b2Upload(upload, key, bytes, {}, "application/octet-stream")).fileId;
    },
    get: async (fileId) => b2DownloadBytesById(await authorized(), fileId),
    getRange: async (fileId, start, length) =>
      b2DownloadRange(await authorized(), fileId, start, length),
    remove: async (key) => b2DeleteObject(await authorized(), env.B2_BUCKET_ID ?? "", key),
  };
}

/**
 * `POST /report/cursor`: the ingest Action stores the cursor its last pull
 * ended at, so the next run starts there. A cursor earlier than the stored
 * one (a forced full pull) leaves it as is.
 *
 * @param request - Authenticated request with body
 *   `{"since": <ms>, "after": "<object name>"}`.
 * @param env - Worker bindings.
 * @returns 200 with the stored cursor, 400 for a
 *   malformed body, or 503 without the DASHBOARD_DB binding.
 */
async function handleCursorCommit(request: Request, env: Env): Promise<Response> {
  const text = await readCapped(request, MAX_CURSOR_CHARS);
  const next = text === null ? null : parseCursor(text);
  if (next === null) return json({ error: 'expected {"since": <ms>, "after": "<name>"}' }, 400);
  if (!env.DASHBOARD_DB)
    return json({ error: "no DASHBOARD_DB binding to store the cursor in" }, 503);
  if (new URL(request.url).searchParams.get("queue") === "1") {
    if (next.after !== "") return json({ error: "expected a queue sequence" }, 400);
    if (!(await acknowledge(env.DASHBOARD_DB, next.since, Date.now(), queueCap(env, "ack"))))
      return json({ error: "daily acknowledgement limit reached" }, 429);
    return json({ ok: true });
  }
  const { advanced, cursor } = await commitCursor(env.DASHBOARD_DB, next);
  return json({
    ok: true,
    advanced,
    since: cursor.since,
    after: cursor.after,
  } satisfies CursorAnswer);
}

/**
 * `POST /issues/notify`: the ingest Action names an issue it just filed so
 * the dashboard links it at once. Answers 202 with what happened, 204 when
 * the dashboard is off (so forks without it do not fail the Action), or 400
 * for a malformed body.
 *
 * @param request - Authenticated request.
 * @param env - Worker bindings.
 * @returns The answer.
 */
async function handleIssueNotify(request: Request, env: Env): Promise<Response> {
  const text = await readCapped(request, 256);
  const number = text === null ? null : parseIssueNotify(text);
  if (number === null) return json({ error: 'expected {"issue": <number>}' }, 400);
  const result = await dashboardIssueNotify(env, number, Date.now());
  if (result === null) return new Response(null, { status: 204 });
  return json({ ok: true, issue: number, result }, 202);
}

/**
 * `POST /issues/attach`: the ingest Action hands over the model's validated
 * `attach` decisions, and the dashboard links each report to its open issue
 * as a `triage` row (never over a member's exclusion or an existing link).
 * Answers 200 with the counts and the report IDs it could not link because
 * their issue is closed, the holding issue or unknown; 204 when the
 * dashboard is off; or 400 for a malformed body.
 *
 * @param request - Authenticated request.
 * @param env - Worker bindings.
 * @returns The answer.
 */
async function handleTriageAttach(request: Request, env: Env): Promise<Response> {
  const text = await readCapped(request, MAX_ATTACH_BODY_CHARS);
  const links = text === null ? null : parseAttachRequest(text);
  if (links === null)
    return json(
      { error: 'expected {"links": [{"issue": <number>, "report_ids": ["<uuid>"]}]}' },
      400,
    );
  const result = await dashboardTriageAttach(env, links, Date.now());
  if (result === null) return new Response(null, { status: 204 });
  return json({ ok: true, ...result });
}

/**
 * `POST /issues/summary`: the ingest Action says which summary fingerprint
 * it wrote on an issue, so `GET /issues/summaries` stops handing that issue
 * back until its figures change. Answers 200, 204 when the dashboard is off,
 * 404 for an issue the dashboard does not know, or 400 for a malformed body.
 *
 * @param request - Authenticated request.
 * @param env - Worker bindings.
 * @returns The answer.
 */
async function handleSummaryDone(request: Request, env: Env): Promise<Response> {
  const text = await readCapped(request, 512);
  const done = text === null ? null : parseSummaryDone(text);
  if (done === null)
    return json({ error: 'expected {"issue": <number>, "fingerprint": "<sha-256 hex>"}' }, 400);
  const known = await dashboardSummarySent(env, done, Date.now());
  if (known === null) return new Response(null, { status: 204 });
  if (!known) return json({ error: "unknown issue" }, 404);
  return json({ ok: true, issue: done.issue });
}

/**
 * `POST /submit`: validates a client's redacted report, enriches it and
 * stores it in B2, then indexes it for the dashboard in the background.
 * Nothing is stored for a sender past its network's limit, or once the
 * day's admission quota is used up.
 *
 * @param request - The client's request.
 * @param env - Worker bindings.
 * @param ctx - Execution context, for the background index write.
 * @returns 201 with the report's ID and object key, 4xx for a body that is
 *   refused, 429 past the sender's limit or the daily quota, or 503 when
 *   the database that counts it fails.
 */
async function handleSubmit(request: Request, env: Env, ctx: Background): Promise<Response> {
  // The declared length is only a claim, so it settles nothing alone: the
  // body is counted while it streams and cut off once it passes the cap.
  const len = Number(request.headers.get("content-length") || "0");
  if (len > MAX_SUBMIT_BYTES) {
    return json({ error: "payload too large" }, 413);
  }
  const text = await readCapped(request, MAX_SUBMIT_BYTES);
  if (text === null) {
    return json({ error: "payload too large" }, 413);
  }

  const checked = parseSubmit(text);
  if (typeof checked === "string") {
    return json({ error: checked }, 400);
  }
  // The install ID never reaches storage: with the dashboard database bound
  // it becomes this month's install key (checkin.ts), otherwise it is
  // dropped. Failing to work out the key only costs the key.
  const { install_id: installId, ...payload } = checked;
  const asText = JSON.stringify(payload);
  // The stored report keeps the User-Agent, so it is checked here too: a
  // report refused for its content does not count against its sender.
  const userAgent = truncate(request.headers.get("user-agent") || "", 200);
  if (looksLikeSecretLeak(asText) || looksLikeSecretLeak(userAgent)) {
    return json({ error: "payload rejected by secret heuristics" }, 400);
  }

  const tooMany = "too many reports from your network; wait a minute";
  if (!(await withinSenderLimit(env.SUBMIT_LIMIT, request))) return json({ error: tooMany }, 429);
  const steady = await withinSenderLimit(env.SUBMIT_STEADY_LIMIT, request);
  const receivedAt = Date.now();
  let key: string | null = null;
  if (env.DASHBOARD_DB) {
    // Asked before the upload, so a flood past the quota stores nothing. The
    // report could not be recorded without the database either.
    const cap = queueCap(env, "submit");
    let left: number;
    try {
      left = await remainingQuota(env.DASHBOARD_DB, receivedAt, cap, "submit");
    } catch (err) {
      console.error(`ingest quota unavailable: ${errorText(err)}`);
      return json({ error: "ingest queue unavailable" }, 503);
    }
    if (left === 0) return json({ error: "daily ingest limit reached" }, 429);
    if (!steady && left <= cap * (1 - BURST_SHARE)) return json({ error: tooMany }, 429);
    try {
      if (isInstallId(installId)) key = await installKey(env.DASHBOARD_DB, installId, receivedAt);
    } catch (err) {
      console.error(`install key failed: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  const reportId = crypto.randomUUID();
  const enriched = {
    schema_version: 1,
    report_id: reportId,
    received_at_unix_ms: receivedAt,
    worker: "bookclerk-diagnostics",
    user_agent: userAgent,
    ...(key ? { install_key: key } : {}),
    payload,
  };

  const bodyText = JSON.stringify(enriched);
  // Stored reports past this size are skipped by the dashboard, the lookup
  // and a reindex, so one is refused here rather than stored unreadable.
  if (bodyText.length > MAX_STORED_REPORT_CHARS) {
    return json({ error: "payload too large" }, 413);
  }
  if (looksLikeSecretLeak(bodyText)) {
    return json({ error: "enriched payload rejected" }, 400);
  }

  const versionToken = versionPathToken(payload.version);
  const objectKey = `${DIAGNOSTICS_PREFIX}${versionToken}/${reportId}.json`;
  const auth = await b2Authorize(env);
  const upload = await b2GetUploadUrl(auth, env.B2_BUCKET_ID ?? "");
  const file = await b2Upload(upload, objectKey, bodyText, {
    report_id: reportId,
    received_at_unix_ms: String(receivedAt),
    trigger: safeToken(payload.trigger, "report"),
    bookclerk_version: truncate(String(payload.version || ""), 64),
  });

  // The sender's access code (report-access.ts). Only its hash is kept,
  // and only in D1; a failure costs the code, never the report.
  const db = env.DASHBOARD_DB;
  let accessCode: string | null = null;
  if (db) {
    // B2 already holds the object. When uploads that were under way together
    // took the last of the quota, the separate reconciliation allowance can admit it without issuing an access code or indexing it here.
    try {
      const recorded = await admit(
        db,
        [{ ...file, fileName: objectKey, uploadTimestamp: receivedAt }],
        Date.now(),
        queueCap(env, "submit"),
      );
      if (!recorded) return json({ error: "daily ingest limit reached" }, 429);
    } catch (err) {
      console.error(`ingest queue unavailable: ${errorText(err)}`);
      return json({ error: "ingest queue unavailable" }, 503);
    }
    const code = newAccessCode();
    try {
      const stored = await storeAccess(
        db,
        { report_id: reportId, object_key: objectKey, created_at: receivedAt },
        code,
        indexCap(env),
      );
      if (stored) accessCode = code;
    } catch (err) {
      console.error(`access code failed: ${errorText(err)}`);
    }
  }

  // Best-effort dashboard index row; a failure leaves the report for the
  // owner's reindex and never fails the upload.
  if (db) {
    ctx.waitUntil(
      dashboardIndexSubmitted({ ...env, DASHBOARD_DB: db }, enriched, objectKey).catch(() => {}),
    );
  }

  return json(
    {
      ok: true,
      report_id: reportId,
      key: objectKey,
      received_at_unix_ms: receivedAt,
      ...(accessCode ? { access_code: accessCode } : {}),
    },
    201,
  );
}

/**
 * `POST /checkin`: one install's opt-in weekly usage check-in (checkin.ts).
 *
 * @param request - The client's request.
 * @param env - Worker bindings.
 * @returns 204 when stored or already counted this week, 400 for a body
 *   that is refused, 413 for one too long, 429 past the sender's limit or
 *   when today's cap is reached and 503 without the dashboard database.
 */
async function handleCheckin(request: Request, env: Env): Promise<Response> {
  const db = env.DASHBOARD_DB;
  if (!db) return json({ error: "usage counting is not configured" }, 503);
  const len = Number(request.headers.get("content-length") || "0");
  if (len > MAX_CHECKIN_CHARS * 4) return json({ error: "payload too large" }, 413);
  const text = await readCapped(request, MAX_CHECKIN_CHARS * 4);
  if (text === null) return json({ error: "payload too large" }, 413);
  const checkin = parseCheckin(text);
  if (!checkin) return json({ error: "invalid check-in" }, 400);
  if (!(await withinSenderLimit(env.CHECKIN_LIMIT, request)))
    return json({ error: "too many check-ins from your network; wait a minute" }, 429);
  const outcome = await recordCheckin(
    db,
    checkin,
    Date.now(),
    checkinDailyRows(env.CHECKIN_DAILY_ROWS),
  );
  if (outcome === "capped") return json({ error: "daily check-in cap reached" }, 429);
  return new Response(null, { status: 204 });
}

/**
 * `GET /report`: the ingest Action pulls the stored reports after a cursor,
 * passing over versions older than the latest stable release and, with
 * `unfiled=1`, reports an issue already lists or tracks by signature and
 * reports whose signature a member muted.
 *
 * @param request - The Action's request (needs the report key).
 * @param env - Worker bindings.
 * @param url - The request URL.
 * @returns The reports and the next cursor, or an error answer.
 */
async function handleReport(request: Request, env: Env, url: URL): Promise<Response> {
  if (!requireReportAuth(request, env)) {
    return json({ error: "unauthorized" }, 401);
  }

  let since: number;
  let afterName: string;
  let cursorSource: "stored" | "query";
  if (url.searchParams.get("cursor") === "stored" && !url.searchParams.has("since")) {
    if (!env.DASHBOARD_DB) return json({ error: "no DASHBOARD_DB binding holding a cursor" }, 503);
    ({ since, after: afterName } = await readCursor(env.DASHBOARD_DB));
    cursorSource = "stored";
  } else {
    const sinceRaw = url.searchParams.get("since");
    since = sinceRaw != null && sinceRaw !== "" ? Number(sinceRaw) : 0;
    if (!Number.isFinite(since) || since < 0) {
      return json({ error: "invalid since" }, 400);
    }
    // Secondary cursor: exclusive fileName within the same uploadTimestamp as `since`.
    afterName = url.searchParams.get("after") || "";
    cursorSource = "query";
  }
  // Reports an issue already lists are passed over (and the cursor moves past
  // them) so a re-pull cannot file them a second time. Off when the dashboard
  // database is not bound: nothing records the links then.
  const queued = url.searchParams.get("queue") === "1";
  if (queued && !env.DASHBOARD_DB) return json({ error: "no ingest queue binding" }, 503);

  const batch =
    queued && env.DASHBOARD_DB
      ? await pending(env.DASHBOARD_DB, Date.now(), queueCap(env, "ack"))
      : null;
  if (batch?.capped) return json({ error: "daily acknowledgement limit reached" }, 429);

  // Optional override for tests/ops; otherwise resolve latest stable from GitHub.
  let baselineVersion: string | null = null;
  let baselineSource = "all";
  if (url.searchParams.has("baseline_version")) {
    const raw = url.searchParams.get("baseline_version") ?? "";
    baselineVersion = normalizeVersion(raw);
    baselineSource = baselineVersion ? "query" : "all";
  } else {
    const resolved = await resolveLatestStableBaseline(env);
    baselineVersion = resolved.version;
    baselineSource = resolved.source;
  }

  let auth: B2Auth | undefined;
  let listTruncated = false;
  let newer: B2File[];
  if (batch) {
    newer = batch.files;
  } else {
    auth = await b2Authorize(env);
    const listed = await b2ListIncoming(auth, env.B2_BUCKET_ID ?? "");
    listTruncated = listed.listTruncated;
    newer = listed.files
      .filter((f) => f.action === "upload" && isAfterCursor(f, since, afterName))
      .sort(compareUploadOrder);
  }
  const filed =
    url.searchParams.get("unfiled") === "1"
      ? await dashboardFiledReportIds(
          env,
          Date.now(),
          batch?.files.map((f) => reportIdOf(f.fileName)).filter((id) => id !== null),
        )
      : null;

  // First pass: pick the objects this pull covers and move the cursor past
  // them; downloads wait until the dashboard has had a chance to link some
  // of them to an issue by signature, which needs only the index.
  const picked: { f: B2File; ts: number; objectVersion: string | null; listedId: string | null }[] =
    [];
  let maxTs = since;
  let nextAfter = afterName;
  let skippedVersion = 0;
  let skippedFiled = 0;
  let truncated = false;
  for (const f of newer) {
    const ts = Number(f.uploadTimestamp);
    const objectVersion = extractVersionFromKey(f.fileName);
    if (!versionAcceptable(objectVersion, baselineVersion)) {
      // Advance past rejected versions while scanning so they are not stuck forever.
      ({ maxTs, nextAfter } = advanceCursor(maxTs, nextAfter, ts, f.fileName));
      skippedVersion += 1;
      continue;
    }
    const listedId = reportIdOf(f.fileName);
    if (filed && listedId && filed.has(listedId)) {
      ({ maxTs, nextAfter } = advanceCursor(maxTs, nextAfter, ts, f.fileName));
      skippedFiled += 1;
      continue;
    }
    if (picked.length >= MAX_REPORT_FILES) {
      truncated = true;
      break;
    }
    ({ maxTs, nextAfter } = advanceCursor(maxTs, nextAfter, ts, f.fileName));
    picked.push({ f, ts, objectVersion, listedId });
  }

  // Reports an open issue already tracks by signature join that issue here
  // and are not returned: nothing to triage. Only with the filed filter on,
  // so a `force_full` run still re-triages everything.
  let linkedBySignature = new Map<string, number>();
  if (filed) {
    try {
      linkedBySignature = await dashboardLinkBySignature(
        env,
        picked.map((p) => p.listedId).filter((id) => id !== null),
        Date.now(),
      );
    } catch (err) {
      // The pull needs only B2; without the links these reports go to
      // triage as before.
      console.error(
        `signature linking failed: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  // The rest are sorted against closed issues: a report from the version
  // that fixed one, or later, is returned as a regression of it for ingest
  // to open a new issue over; one from an older build on the same version
  // line joins the closed issue quietly and is not returned.
  let closed: Awaited<ReturnType<typeof dashboardMatchClosed>> = {
    regressions: new Map(),
    linked: new Map(),
  };
  if (filed) {
    try {
      closed = await dashboardMatchClosed(
        env,
        picked
          .map((p) => p.listedId)
          .filter((id): id is string => id !== null && !linkedBySignature.has(id)),
        Date.now(),
      );
    } catch (err) {
      console.error(
        `closed-issue matching failed: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  const reports: PulledReport[] = [];
  const linked: LinkedReport[] = [];
  let regressions = 0;
  let skippedCorrupt = 0;
  for (const { f, ts, objectVersion, listedId } of picked) {
    if (listedId && linkedBySignature.has(listedId)) {
      linked.push({ report_id: listedId, issue: linkedBySignature.get(listedId), state: "open" });
      continue;
    }
    if (listedId && closed.linked.has(listedId)) {
      linked.push({ report_id: listedId, issue: closed.linked.get(listedId), state: "closed" });
      continue;
    }
    auth ??= await b2Authorize(env);
    let downloaded: string;
    try {
      downloaded = await b2DownloadById(auth, f.fileId);
    } catch (err) {
      if (!batch || !(err instanceof UpstreamError) || !err.missingFile) throw err;
      // Lifecycle expiry or sender erasure after the queue read.
      skippedCorrupt += 1;
      continue;
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(downloaded);
    } catch {
      // Corrupt objects must not stall the cursor (it is already past them).
      skippedCorrupt += 1;
      continue;
    }
    const regression = listedId ? closed.regressions.get(listedId) : undefined;
    if (regression) regressions += 1;
    reports.push({
      report_id: asObject(parsed).report_id || null,
      file_name: f.fileName,
      file_id: f.fileId,
      upload_timestamp_ms: ts,
      content_length: f.contentLength,
      object_version: objectVersion,
      // The closed issue this report regresses, for ingest to name in the
      // issue it opens (scripts/regression_issue.py); absent otherwise.
      regression_of: regression
        ? {
            issue: regression.issue,
            fixed_in: regression.fixedIn,
            pr_number: regression.prNumber,
            title: regression.title,
          }
        : null,
      report: parsed,
      triage_item: await triageItem(
        String(asObject(parsed).report_id || f.fileName),
        f.fileName,
        parsed,
      ),
    });
  }

  const advanced = picked.length > 0 || skippedVersion > 0 || skippedFiled > 0;
  return json({
    ok: true,
    since,
    after: afterName,
    cursor_source: cursorSource,
    next_since: advanced ? maxTs : since,
    next_after: advanced ? nextAfter : afterName,
    count: reports.length,
    ...(batch
      ? { queue_through: batch.through, oldest_pending_ms: batch.age, examined: batch.files.length }
      : {}),
    truncated: truncated || listTruncated || !!batch?.more,
    list_truncated: listTruncated,
    baseline_version: baselineVersion || null,
    baseline_source: baselineSource,
    skipped_version: skippedVersion,
    skipped_corrupt: skippedCorrupt,
    skipped_filed: skippedFiled,
    filed_filter: filed ? "on" : "off",
    linked_signature: linked.length,
    linked,
    regressions,
    reports,
  } satisfies ReportAnswer);
}

/**
 * Whether an object comes after the cursor in upload order.
 *
 * @param file - A listed object.
 * @param since - Cursor upload time, in milliseconds.
 * @param afterName - Last object name read at `since`.
 * @returns True when the object is newer.
 */
function isAfterCursor(file: B2File, since: number, afterName: string): boolean {
  const ts = Number(file.uploadTimestamp);
  if (ts > since) return true;
  if (ts === since && file.fileName > afterName) return true;
  return false;
}

/**
 * Orders listed objects by upload time, then by name.
 *
 * @param a - One object.
 * @param b - Another.
 * @returns Negative, zero or positive, as for `Array.prototype.sort`.
 */
function compareUploadOrder(a: B2File, b: B2File): number {
  const dt = Number(a.uploadTimestamp) - Number(b.uploadTimestamp);
  if (dt !== 0) return dt;
  if (a.fileName < b.fileName) return -1;
  if (a.fileName > b.fileName) return 1;
  return 0;
}

/**
 * Moves the cursor past one object when it is later than the cursor.
 *
 * @param maxTs - Cursor upload time, in milliseconds.
 * @param nextAfter - Cursor object name.
 * @param ts - The object's upload time, in milliseconds.
 * @param fileName - The object's name.
 * @returns The cursor after the object.
 */
function advanceCursor(
  maxTs: number,
  nextAfter: string,
  ts: number,
  fileName: string,
): { maxTs: number; nextAfter: string } {
  if (ts > maxTs) {
    return { maxTs: ts, nextAfter: fileName };
  }
  if (ts === maxTs && fileName > nextAfter) {
    return { maxTs, nextAfter: fileName };
  }
  return { maxTs, nextAfter };
}

/**
 * Latest non-prerelease GitHub release tag, or null when none exist yet.
 *
 * @param env - Worker bindings.
 * @returns The normalized version and where it came from.
 */
async function resolveLatestStableBaseline(
  env: Env,
): Promise<{ version: string | null; source: string }> {
  const repo = (env.GITHUB_REPOSITORY || "").trim();
  if (!repo || !/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo)) {
    return { version: null, source: "all" };
  }

  const headers: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "bookclerk-diagnostics-worker",
    "X-GitHub-Api-Version": "2022-11-28",
  };
  if (env.GITHUB_TOKEN) {
    headers.Authorization = `Bearer ${env.GITHUB_TOKEN}`;
  }

  const res = await upstreamFetch(
    "github releases/latest",
    `https://api.github.com/repos/${repo}/releases/latest`,
    {
      headers,
    },
  );

  // No releases published yet → ingest every version.
  if (res.status === 404) {
    return { version: null, source: "all" };
  }
  if (!res.ok) {
    throw new UpstreamError("github releases/latest", res.status);
  }

  const data: unknown = await res.json();
  if (!isObject(data) || data.prerelease || data.draft) {
    return { version: null, source: "all" };
  }
  const version = normalizeVersion(typeof data.tag_name === "string" ? data.tag_name : "");
  if (!version) {
    return { version: null, source: "all" };
  }
  return { version, source: "github_latest_stable" };
}

/**
 * Whether a request carries the report key, as a Bearer token or in
 * `X-Bookclerk-Report-Key`.
 *
 * @param request - Incoming request.
 * @param env - Worker bindings.
 * @returns False as well when the Worker has no key of at least 16
 *   characters.
 */
function requireReportAuth(request: Request, env: Env): boolean {
  const expected = env.REPORT_API_KEY;
  if (!expected || typeof expected !== "string" || expected.length < 16) {
    return false;
  }
  const header = request.headers.get("authorization") || "";
  const bearer = header.toLowerCase().startsWith("bearer ") ? header.slice(7).trim() : "";
  const alt = (request.headers.get("x-bookclerk-report-key") || "").trim();
  return timingSafe.equal(bearer, expected) || timingSafe.equal(alt, expected);
}

/** Constant-time string compare for equal-length secrets. */
const timingSafe = {
  /**
   * Compares two strings in time that depends only on their length.
   *
   * @param a - One string.
   * @param b - Another.
   * @returns True when both are strings and equal.
   */
  equal(a: unknown, b: unknown): boolean {
    if (typeof a !== "string" || typeof b !== "string" || a.length !== b.length) {
      return false;
    }
    let out = 0;
    for (let i = 0; i < a.length; i++) {
      out |= a.charCodeAt(i) ^ b.charCodeAt(i);
    }
    return out === 0;
  },
};

/**
 * A lowercase token for B2 file info.
 *
 * @param s - Any value.
 * @param fallback - Used when nothing is left after cleaning.
 * @returns At most 48 characters of `[a-z0-9_-]`.
 */
function safeToken(s: unknown, fallback: string = "report"): string {
  const cleaned = String(s || "")
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return cleaned || fallback;
}

/**
 * Preserve semver-ish characters (dots, plus) in B2 path segments.
 *
 * @param s - The client's version.
 * @returns At most 64 characters, "unknown" when nothing is left.
 */
function versionPathToken(s: unknown): string {
  const cleaned = String(s || "")
    .trim()
    .replace(/^v(?=\d)/i, "")
    .toLowerCase()
    .replace(/[^a-z0-9._+-]+/g, "-")
    .replace(/^[-.]+|[-.]+$/g, "")
    .slice(0, 64);
  return cleaned || "unknown";
}

/**
 * Percent-encode a B2 object key, keeping `/` as the folder delimiter.
 *
 * @param fileName - Object key.
 * @returns The encoded key.
 */
function b2EncodeFileName(fileName: string): string {
  return String(fileName)
    .split("/")
    .map((segment) => encodeURIComponent(segment))
    .join("/");
}

/**
 * The first characters of a string.
 *
 * @param s - Text.
 * @param n - Most UTF-16 units kept.
 * @returns The text, cut to `n`.
 */
function truncate(s: string, n: number): string {
  return s.length <= n ? s : s.slice(0, n);
}

/**
 * Authorizes the B2 account.
 *
 * @param env - Worker bindings.
 * @returns API and download URLs and the token.
 * @throws {UpstreamError} Without credentials or when B2 refuses.
 */
async function b2Authorize(env: Env): Promise<B2Auth> {
  const endpoint = (env.B2_ENDPOINT || "https://api.backblazeb2.com").replace(/\/$/, "");
  const id = env.B2_KEY_ID;
  const key = env.B2_APPLICATION_KEY;
  if (!id || !key || !env.B2_BUCKET_ID) {
    throw new UpstreamError("b2 credentials check");
  }
  const basic = btoa(`${id}:${key}`);
  const res = await upstreamFetch("b2 authorize", `${endpoint}/b2api/v2/b2_authorize_account`, {
    headers: { Authorization: `Basic ${basic}` },
  });
  if (!res.ok) throw await b2Error("b2 authorize", res);
  const data = asObject(await res.json());
  return {
    apiUrl: String(data.apiUrl),
    authorizationToken: String(data.authorizationToken),
    downloadUrl: String(data.downloadUrl),
  };
}

/** Where and with which token to upload one object. */
type B2Upload = {
  /** Upload URL. */
  uploadUrl: string;
  /** Token for the upload. */
  authorizationToken: string;
};

/** One object as `b2_list_file_names` lists it. */
type B2File = {
  /** Object key. */
  fileName: string;
  /** B2 file ID, for downloads. */
  fileId: string;
  /** Upload time, in milliseconds. */
  uploadTimestamp: number;
  /** "upload" for a stored object (others are hide markers and folders). */
  action: string;
  /** Size in bytes. */
  contentLength: number;
};

/**
 * An upload URL for the bucket.
 *
 * @param auth - Authorization.
 * @param bucketId - Bucket.
 * @returns URL and token.
 * @throws {UpstreamError} When B2 refuses.
 */
async function b2GetUploadUrl(auth: B2Auth, bucketId: string): Promise<B2Upload> {
  const res = await upstreamFetch(
    "b2 get_upload_url",
    `${auth.apiUrl}/b2api/v2/b2_get_upload_url`,
    {
      method: "POST",
      headers: {
        Authorization: auth.authorizationToken,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ bucketId }),
    },
  );
  if (!res.ok) throw await b2Error("b2 get_upload_url", res);
  const data = asObject(await res.json());
  return { uploadUrl: String(data.uploadUrl), authorizationToken: String(data.authorizationToken) };
}

/**
 * Uploads one object.
 *
 * @param upload - From `b2GetUploadUrl`.
 * @param fileName - Object key.
 * @param body - Content: JSON text, or bytes.
 * @param info - B2 file info, sent as `X-Bz-Info-*` headers.
 * @param contentType - The object's media type.
 * @returns The stored object's file ID and size.
 * @throws {UpstreamError} When B2 refuses.
 */
async function b2Upload(
  upload: B2Upload,
  fileName: string,
  body: string | Uint8Array,
  info: Record<string, string> = {},
  contentType = "application/json",
): Promise<{ fileId: string; contentLength: number }> {
  const bytes = typeof body === "string" ? new TextEncoder().encode(body) : body;
  const hashBuffer = await crypto.subtle.digest("SHA-1", bytes);
  const sha1 = [...new Uint8Array(hashBuffer)].map((b) => b.toString(16).padStart(2, "0")).join("");

  const headers: Record<string, string> = {
    Authorization: upload.authorizationToken,
    // B2: percent-encode UTF-8 but leave `/` as the path delimiter.
    "X-Bz-File-Name": b2EncodeFileName(fileName),
    "Content-Type": contentType,
    "Content-Length": String(bytes.byteLength),
    "X-Bz-Content-Sha1": sha1,
  };
  for (const [k, v] of Object.entries(info)) {
    headers[`X-Bz-Info-${k}`] = encodeURIComponent(String(v));
  }

  const res = await upstreamFetch("b2 upload", upload.uploadUrl, {
    method: "POST",
    headers,
    body: bytes,
  });
  if (!res.ok) throw await b2Error("b2 upload", res);
  const text = await readCapped(res, MAX_B2_RECEIPT_BYTES).catch(() => null);
  const fileId = parseB2UploadReceipt(text);
  if (fileId === null) throw new UpstreamError("b2 upload receipt");
  return { fileId, contentLength: bytes.length };
}

/**
 * Every object under the diagnostics prefix, page by page.
 *
 * @param auth - Authorization.
 * @param bucketId - Bucket.
 * @returns The objects, and whether the page cap cut the listing short.
 * @throws {UpstreamError} When B2 refuses.
 */
async function b2ListIncoming(
  auth: B2Auth,
  bucketId: string,
  startFileName: string | null = null,
  maxPages = 500,
  pageSize = 1000,
): Promise<{ files: B2File[]; listTruncated: boolean; next: string | null }> {
  const files: B2File[] = [];
  // Paginate until exhausted. Soft cap avoids runaway Worker CPU on huge buckets;
  // /report surfaces list_truncated when hit so ingest can alert.
  for (let i = 0; i < maxPages; i++) {
    const body: { bucketId: string; prefix: string; maxFileCount: number; startFileName?: string } =
      {
        bucketId,
        prefix: DIAGNOSTICS_PREFIX,
        maxFileCount: pageSize,
      };
    if (startFileName) body.startFileName = startFileName;
    const res = await upstreamFetch("b2 list", `${auth.apiUrl}/b2api/v2/b2_list_file_names`, {
      method: "POST",
      headers: {
        Authorization: auth.authorizationToken,
        "Content-Type": "application/json",
      },
      body: JSON.stringify(body),
    });
    if (!res.ok) throw await b2Error("b2 list", res);
    const data = asObject(await res.json());
    for (const entry of Array.isArray(data.files) ? data.files : []) {
      const f = asObject(entry);
      // An entry without a string name and ID cannot be downloaded or
      // matched against the cursor, so it is skipped.
      if (typeof f.fileName !== "string" || typeof f.fileId !== "string") continue;
      files.push({
        fileName: f.fileName,
        fileId: f.fileId,
        uploadTimestamp: Number(f.uploadTimestamp),
        action: String(f.action),
        contentLength: Number(f.contentLength),
      });
    }
    if (!data.nextFileName) {
      return { files, listTruncated: false, next: null };
    }
    startFileName = String(data.nextFileName);
  }
  return { files, listTruncated: true, next: startFileName };
}

/** Repair one page of unrecorded uploads per cron tick, advancing only after all inserts commit. */
export async function reconcileQueue(env: Env, db: D1Database): Promise<void> {
  const stateKey = "ingest_reconcile_next";
  const start = await db
    .prepare("SELECT value FROM sync_state WHERE key = ?")
    .bind(stateKey)
    .first<string>("value");
  const legacy = await readCursor(db);
  const auth = await b2Authorize(env);
  const page = await b2ListIncoming(
    auth,
    env.B2_BUCKET_ID ?? "",
    start || null,
    1,
    MAX_REPORT_FILES,
  );
  const now = Date.now();
  const retentionFloor = now - 180 * 86_400_000;
  const files = page.files.filter(
    (f) =>
      f.action === "upload" &&
      Number.isSafeInteger(f.contentLength) &&
      f.contentLength >= 0 &&
      f.uploadTimestamp >= retentionFloor &&
      reportIdOf(f.fileName) &&
      isAfterCursor(f, legacy.since, legacy.after),
  );
  await repairPage(db, files, now, env, start ?? "", page.next ?? "");
}

/**
 * Downloads one object's text.
 *
 * @param auth - Authorization.
 * @param fileId - B2 file ID.
 * @returns The content.
 * @throws {UpstreamError} When B2 refuses.
 */
async function b2DownloadById(auth: B2Auth, fileId: string): Promise<string> {
  return (await b2Download(auth, fileId)).text();
}

/**
 * Downloads one object's bytes.
 *
 * @param auth - Authorization.
 * @param fileId - B2 file ID.
 * @returns The content.
 * @throws {UpstreamError} When B2 refuses.
 */
async function b2DownloadBytesById(auth: B2Auth, fileId: string): Promise<Uint8Array> {
  return new Uint8Array(await (await b2Download(auth, fileId)).arrayBuffer());
}

/**
 * Downloads a byte range of one object.
 *
 * @param auth - Authorization.
 * @param fileId - B2 file ID.
 * @param start - First byte.
 * @param length - Bytes wanted (at least 1).
 * @returns At most `length` bytes from `start`.
 * @throws {UpstreamError} When B2 refuses.
 */
async function b2DownloadRange(
  auth: B2Auth,
  fileId: string,
  start: number,
  length: number,
): Promise<Uint8Array> {
  const res = await b2Download(auth, fileId, `bytes=${start}-${start + length - 1}`);
  return rangeBody(res, length);
}

/**
 * Reads a ranged download's body without ever holding more than the range.
 * A server that ignores `Range` answers 200 with the whole object: that is
 * refused with its body cancelled unread, as is a 206 longer than asked.
 * Which bytes came back is checked by the sealed index's AES-GCM, so a
 * misplaced range fails to decrypt.
 *
 * @param res - B2's successful answer, body unread.
 * @param length - Bytes asked for.
 * @returns At most `length` bytes.
 * @throws {UpstreamError} For any status but 206, or a longer body.
 */
export async function rangeBody(res: Response, length: number): Promise<Uint8Array> {
  if (res.status !== 206) {
    await res.body?.cancel();
    throw new UpstreamError("b2 ranged download", res.status, "range_ignored");
  }
  const bytes = await readBytesCapped(res, length);
  if (bytes === null) throw new UpstreamError("b2 ranged download", res.status, "range_too_long");
  return bytes;
}

/**
 * Starts one object's download.
 *
 * @param auth - Authorization.
 * @param fileId - B2 file ID.
 * @param range - A `Range` header value, or undefined for the whole object.
 * @returns B2's successful answer, body unread.
 * @throws {UpstreamError} When B2 refuses.
 */
async function b2Download(auth: B2Auth, fileId: string, range?: string): Promise<Response> {
  const res = await upstreamFetch(
    "b2 download",
    `${auth.downloadUrl}/b2api/v2/b2_download_file_by_id?fileId=${encodeURIComponent(fileId)}`,
    {
      headers: {
        Authorization: auth.authorizationToken,
        ...(range === undefined ? {} : { Range: range }),
      },
    },
  );
  if (!res.ok) throw await b2Error("b2 download", res);
  return res;
}

/**
 * Deletes every version of one object, hide markers included.
 *
 * @param auth - Authorization.
 * @param bucketId - Bucket.
 * @param objectKey - The object.
 * @throws {UpstreamError} When B2 refuses a listing or a deletion (a version
 *   that is already gone is not an error).
 */
async function b2DeleteObject(auth: B2Auth, bucketId: string, objectKey: string): Promise<void> {
  let startFileId: string | null = null;
  // An object has one version unless it was uploaded again; ten pages of
  // 100 is far beyond any real case and bounds the subrequests.
  for (let page = 0; page < 10; page++) {
    const body: Record<string, unknown> = {
      bucketId,
      prefix: objectKey,
      startFileName: objectKey,
      maxFileCount: 100,
    };
    if (startFileId) body.startFileId = startFileId;
    const res = await upstreamFetch(
      "b2 list versions",
      `${auth.apiUrl}/b2api/v2/b2_list_file_versions`,
      {
        method: "POST",
        headers: { Authorization: auth.authorizationToken, "Content-Type": "application/json" },
        body: JSON.stringify(body),
      },
    );
    if (!res.ok) throw await b2Error("b2 list versions", res);
    const data: unknown = await res.json().catch(() => null);
    const { fileIds, more } = decodeVersionPage(data, objectKey);
    for (const fileId of fileIds) {
      const del = await upstreamFetch(
        "b2 delete",
        `${auth.apiUrl}/b2api/v2/b2_delete_file_version`,
        {
          method: "POST",
          headers: { Authorization: auth.authorizationToken, "Content-Type": "application/json" },
          body: JSON.stringify({ fileName: objectKey, fileId }),
        },
      );
      if (!del.ok) {
        const err = await b2Error("b2 delete", del);
        if (!err.message.endsWith(": file_not_present")) throw err;
      }
    }
    if (!more) return;
    startFileId = asObject(data).nextFileId as string;
  }
}

/**
 * A JSON answer that is never cached.
 *
 * @param obj - Body.
 * @param status - HTTP status.
 * @returns The response.
 */
function json(obj: unknown, status: number = 200): Response {
  return new Response(JSON.stringify(obj), {
    status,
    headers: {
      "Content-Type": "application/json",
      "Cache-Control": CACHE_CONTROL.noStore,
    },
  });
}
