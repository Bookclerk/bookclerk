/**
 * The maintainers' sealed CI reports pages (docs/adr/sealed-ci-reports.md).
 *
 * GET /sealed       — the list of unexpired reports.
 * GET /sealed/<id>  — downloads one report, decrypted, and logs the download
 *     in the access log under the maintainer's name.
 *
 * Both need a dashboard session and, checked again on every request, the
 * repository role "admin" or "maintain" on GitHub, so a maintainer who
 * steps down loses access at once rather than when the session ends.
 */

import type { DashboardEnv, Env } from "../env.ts";
import { parseRecords } from "../sealed-meta.ts";
import {
  LIST_LIMIT,
  SEALED_ID,
  SEALED_KINDS,
  listSealed,
  openSealed,
  type SealedStore,
} from "../sealed-reports.ts";
import { safeNext } from "./auth.ts";
import { metered } from "./budget.ts";
import { logAccess } from "./db.ts";
import { repoRole } from "./github.ts";
import { SECURITY_HEADERS, html, htmlResponse, redirect } from "./html.ts";
import { messagePage, sealedReportsPage } from "./pages.ts";
import { crossSiteNavigation, dashboardConfig, homeWith, sameSiteReload } from "./routes.ts";
import { currentMember } from "./session.ts";

/** `/sealed/<id>`. */
const REPORT_PATH = /^\/sealed\/([0-9a-f-]{36})$/;

/**
 * Whether a path is one of these pages.
 *
 * @param path - Normalized path.
 * @returns True for `/sealed` and `/sealed/<id>`.
 */
export function isSealedPath(path: string): boolean {
  return path === "/sealed" || REPORT_PATH.test(path);
}

/**
 * The file name a downloaded report is saved under.
 *
 * @param kind - Report kind.
 * @param runId - Workflow run.
 * @param id - Report ID.
 * @returns `<kind>-<run>-<first 8 of id>.tar.gz`, which only ever holds
 *   characters safe in a quoted `Content-Disposition` value.
 */
export function sealedFileName(kind: string, runId: number, id: string): string {
  const safeKind = /^[a-z-]{1,40}$/.test(kind) ? kind : "report";
  const safeRun = Number.isSafeInteger(runId) && runId > 0 ? String(runId) : "0";
  return `${safeKind}-${safeRun}-${id.slice(0, 8).replace(/[^0-9a-f]/g, "")}.tar.gz`;
}

/**
 * Answers the maintainers' sealed report pages.
 *
 * @param request - The request.
 * @param bindings - Worker bindings.
 * @param path - Normalized path.
 * @param store - Object storage.
 * @param now - Unix ms.
 * @returns The page or download; null for any other path, or when the
 *   dashboard is off.
 */
export async function sealedFetch(
  request: Request,
  bindings: Env,
  path: string,
  store: SealedStore,
  now: number = Date.now(),
): Promise<Response | null> {
  const cfg = dashboardConfig(bindings);
  if (!cfg || !bindings.DASHBOARD_DB || !isSealedPath(path)) return null;
  if (request.method !== "GET") {
    return htmlResponse(messagePage("Not allowed", html`<p>These pages are read only.</p>`), 405, {
      Allow: "GET",
    });
  }
  // One D1 call budget for the whole request, as on the other pages.
  const env: DashboardEnv = { ...bindings, DASHBOARD_DB: metered(bindings.DASHBOARD_DB) };
  const db = env.DASHBOARD_DB;
  const member = await currentMember(db, request, now);
  if (!member) {
    const here = safeNext(path);
    if (here && crossSiteNavigation(request)) return sameSiteReload(here);
    return redirect(homeWith(here));
  }

  let role: "admin" | "maintain" | null;
  try {
    role = await repoRole(cfg, { id: member.userId, login: member.login }, now);
  } catch {
    return htmlResponse(
      messagePage(
        "GitHub unavailable",
        html`<p>Your repository role could not be checked with GitHub. Try again in a few minutes.</p>`,
      ),
      503,
    );
  }
  if (!role) {
    return htmlResponse(
      messagePage(
        "Maintainers only",
        html`<p>Sealed CI reports hold unfixed security findings, so only people with the
          maintain or admin role on ${cfg.owner}/${cfg.repo} can open them.</p>`,
      ),
      403,
    );
  }

  const repository = `${cfg.owner}/${cfg.repo}`;
  if (path === "/sealed") {
    const rows = await listSealed(db, now);
    return htmlResponse(
      sealedReportsPage({
        member,
        repository,
        now,
        truncated: rows.length >= LIST_LIMIT,
        kinds: Object.entries(SEALED_KINDS).map(([kind, k]) => ({
          kind,
          label: k.label,
          lifetime: k.lifetime,
          advisories: k.tracksAdvisories,
        })),
        reports: rows.map((r) => ({
          id: r.id,
          kind: r.kind,
          label: Object.hasOwn(SEALED_KINDS, r.kind)
            ? (SEALED_KINDS[r.kind]?.label ?? r.kind)
            : r.kind,
          workflow: r.workflow,
          ref: r.ref,
          run_id: Number(r.run_id),
          run_attempt: Number(r.run_attempt),
          size: Number(r.size),
          created_at: Number(r.created_at),
          expires_at: Number(r.expires_at),
          records: parseRecords(r.records),
        })),
      }),
    );
  }

  const id = REPORT_PATH.exec(path)?.[1] ?? "";
  const found = SEALED_ID.test(id) ? await openSealed(env, store, id, now) : null;
  if (found === "unconfigured") {
    return htmlResponse(
      messagePage("Not configured", html`<p>This deployment has no sealing key.</p>`),
      503,
    );
  }
  if (!found) {
    return htmlResponse(
      messagePage("Not found", html`<p>No sealed report has this ID; it may have expired.</p>`),
      404,
    );
  }
  if (found.bytes === null) {
    return htmlResponse(
      messagePage(
        "Unreadable report",
        html`<p>The stored report does not decrypt with this deployment's key.</p>`,
      ),
      500,
    );
  }
  await logAccess(db, member, "open-sealed", id, now);
  return new Response(found.bytes, {
    headers: {
      ...SECURITY_HEADERS,
      "Content-Type": "application/gzip",
      "Content-Disposition": `attachment; filename="${sealedFileName(found.row.kind, Number(found.row.run_id), id)}"`,
    },
  });
}
