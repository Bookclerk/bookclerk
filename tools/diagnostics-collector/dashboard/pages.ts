/**
 * Dashboard page templates. Pure functions from query results to markup;
 * every value is interpolated through `html`, which escapes it.
 */

import { ASSET_URLS } from "./asset-urls.ts";
import { histogram, meter, sparkline, stackedBars } from "./charts.ts";
import {
  DETAIL_LINKS as DETAIL_LINKS_SHOWN,
  RANGES,
  type AccessRow,
  type BucketCount,
  type FixStatus,
  type IssueDetail,
  type IssueListRow,
  type IssueOption,
  type IssueRow,
  type OverviewStats,
  type PrRow,
  type RangeId,
  REPORT_SOURCES,
  type ReportSource,
  type ReportBriefRow,
  type ReportFilter,
  type ReportListRow,
  type TopRow,
  type TopSignature,
} from "./db.ts";
import { fmtDay, fmtInt, fmtTime, html, isoTime, raw, type SafeHtml } from "./html.ts";
import type { UsageStats } from "../checkin.ts";
import type { DemoStats } from "../demo-runs.ts";
import {
  UNKNOWN_COUNTRY,
  UNKNOWN_LANGUAGE,
  VISIT_DAILY_LIMITS,
  VISIT_SITES,
  type SiteCounts,
  type VisitRow,
  type VisitSite,
  type VisitStats,
} from "../visits.ts";
import { storedTriggerSummary, type EventGroup } from "./signature.ts";
import type { SignatureMute } from "./triage-state.ts";
import type { Proposal } from "./triage-now.ts";
import type { Env } from "../env.ts";
import { MAX_SUBMIT_EVENTS } from "../submit.ts";
import { telemetryOf, windowSeries, type TelemetryUnit } from "../report-telemetry.ts";
import type { Member } from "./session.ts";
import { asObject, type JsonObject } from "../json.ts";

/** The repository pages link to. */
export type Repo = {
  /** Owner. */
  owner: string;
  /** Name. */
  repo: string;
};

/** What every member page is given. */
type MemberPage = {
  /** Repository for GitHub links. */
  cfg: Repo;
  /** The signed-in member. */
  member: Member;
};

/** Query results for the overview (`overviewPage`). */
export type OverviewData = MemberPage & {
  /** The request URL, for the range picker. */
  url: URL;
  /** Unix ms. */
  now: number;
  /** Active range. */
  rangeId: RangeId;
  /** Active filter (version only). */
  filter: ReportFilter;
  /** Headline counts. */
  stats: OverviewStats;
  /** Reports per bucket and trigger. */
  counts: BucketCount[];
  /** Top platforms. */
  platforms: TopRow[];
  /** Top versions. */
  versions: TopRow[];
  /** Top signatures. */
  signatures: TopSignature[];
  /** Newest reports that need triage. */
  queue: ReportListRow[];
  /** Issue → fix. */
  afterFix: Map<number, FixStatus>;
  /** Today's triage neurons, its cap, and the last seven days' total. */
  budget: { spent: number; cap: number; week: number };
  /** Versions offered in the filter. */
  versionOptions: string[];
  /** Whether today's index cap is reached. */
  capReached: boolean;
  /** Active installs from usage check-ins. */
  usage: UsageStats;
  /** Newest access-log rows (owners only, else empty). */
  access: AccessRow[];
  /** Result of the owner's last reindex or sync. */
  reindexNote: string;
  /** Reports per day, last 14 days. */
  totalSeries: number[];
};

/** Query results for the reports explorer (`reportsPage`). */
export type ReportsData = MemberPage & {
  /** The request URL, for the pager and range picker. */
  url: URL;
  /** Active range. */
  rangeId: RangeId;
  /** Active filters. */
  filter: ReportFilter;
  /** Values offered in the filter menus. */
  options: { versions: string[]; platforms: string[]; triggers: string[] };
  /** 1-based page. */
  page: number;
  /** Rows per page. */
  pageSize: number;
  /** This page's reports. */
  rows: ReportListRow[];
  /** Matching reports. */
  total: number;
};

/** A fix shown on a report page, with the issue it belongs to. */
export type ReportFix = FixStatus & {
  /** The issue whose fix it is. */
  issue: number;
};

/** Query results for one report (`reportPage`). */
export type ReportData = MemberPage & {
  /** The indexed report. */
  report: ReportListRow;
  /** The stored report, or null when unread (or a live refresh). */
  stored: JsonObject | null;
  /** Issues listing it, tracking issue first. */
  issues: (IssueRow & { source: string })[];
  /** Their pull requests. */
  prs: PrRow[];
  /** The fix that applies, or null. */
  fix: ReportFix | null;
  /** Whether the report runs the fixed version or later. */
  regression: boolean;
  /** Other reports with the same signature. */
  similar: ReportBriefRow[];
  /** The signature's last 14 days. */
  sigDays: { label: string; n: number; after: boolean }[];
  /** Where the fix merged on the histogram, or null. */
  sigMarker: { index: number; label: string } | null;
  /** Issues offered to attach an untracked report to. */
  openIssues: IssueOption[];
  /** Issues tracking the report's signature, offered first. */
  signatureIssues: number[];
  /** The mute in force on its signature, or null. */
  mute: SignatureMute | null;
  /** Distinct installs (by monthly install key) behind its signature. */
  installs: number;
  /** What the last **Triage now** press on this report said, if recent. */
  triageNote: string | null;
  /** The triage proposal waiting for a member to file, if any. */
  proposal: ProposalView | null;
  /** Unix ms. */
  now: number;
};

/** A triage proposal as the report page shows it. */
export type ProposalView = {
  /** What triage proposes. */
  proposal: Proposal;
  /** For an attachment, the issue's indexed title, if known. */
  issueTitle: string | null;
};

/** Query results for the issues board (`issuesPage`). */
export type IssuesData = MemberPage & {
  /** Unix ms. */
  now: number;
  /** Which issues. */
  state: "open" | "closed" | "all";
  /** The issues. */
  issues: IssueListRow[];
  /** Issue → fix. */
  afterFix: Map<number, FixStatus>;
  /** Last issue sync, Unix ms, or null. */
  syncedAt: number | null;
};

/** Query results for one issue (`issuePage`). */
export type IssueData = MemberPage & {
  /** Unix ms. */
  now: number;
  /** The issue and its ledger. */
  detail: IssueDetail;
  /** Its fix, or null. */
  fix: FixStatus | null;
  /** The owner's last "Update GitHub now" note for it, or null. */
  updateNote: { at: number; text: string } | null;
  /** Other open issues, for the move and merge pickers. */
  openIssues: IssueOption[];
};

/** One sealed CI report as the maintainers' list shows it (`sealedReportsPage`). */
export type SealedListRow = {
  /** Report ID. */
  id: string;
  /** What the report holds. */
  label: string;
  /** The workflow file that uploaded it. */
  workflow: string;
  /** The branch ref the workflow ran from. */
  ref: string;
  /** The workflow run. */
  run_id: number;
  /** The run's attempt. */
  run_attempt: number;
  /** Plaintext size, bytes. */
  size: number;
  /** Upload time, Unix ms. */
  created_at: number;
  /** When it is deleted, Unix ms. */
  expires_at: number;
  /** Its kind, a key of `SEALED_KINDS`. */
  kind: string;
  /** Advisories it backs, as the cron last read them (fuzz triage only). */
  records: { ghsa: string; state: string }[];
};

/** One kind of report, as the list groups them. */
export type SealedKindSection = {
  /** Kind name. */
  kind: string;
  /** What its reports hold. */
  label: string;
  /** When they are deleted, in a sentence. */
  lifetime: string;
  /** True to show the advisories each report backs. */
  advisories: boolean;
};

/** Query results for the sealed CI reports list. */
export type SealedReportsData = {
  /** The signed-in maintainer. */
  member: Member;
  /** `owner/name`, for links to workflow runs and advisories. */
  repository: string;
  /** The kinds, in the order the page shows them. */
  kinds: SealedKindSection[];
  /** Unexpired reports, newest first. */
  reports: SealedListRow[];
  /** True when the list hit its row limit, so older reports are not shown. */
  truncated: boolean;
  /** Unix ms, for "in N days". */
  now: number;
};

/** Stack order and color class for known triggers; others draw as "other". */
export const TRIGGER_SERIES = [
  { key: "error_burst", cls: "fill-brick" },
  { key: "warn_burst", cls: "fill-amber" },
  { key: "manual", cls: "fill-ink" },
  { key: "other", cls: "fill-muted" },
];

/** The Bookclerk mark (assets/brand/svg/bookclerk-mark.svg, unaltered). */
const MARK = raw('<img class="mark" src="/static/mark.svg" width="28" height="28" alt="">');

/**
 * Full HTML document.
 *
 * @param p - Page title, signed-in member (shows the header), active nav item, body.
 * @returns The document.
 */
export function layout(p: {
  title: string;
  member?: Member | null;
  nav?: string;
  body: SafeHtml;
  bodyClass?: string;
  /** False to leave out dashboard.js (the public lookup pages need none). */
  script?: boolean;
}): SafeHtml {
  const navItem = (id: string, label: string, href: string): SafeHtml =>
    html`<a href="${href}"${p.nav === id ? raw(' class="on" aria-current="page"') : ""}>${label}</a>`;
  const header = p.member
    ? html`<header class="band"><div class="wrap band-row">
        <a class="brand" href="/dash">${MARK}<span>Bookclerk</span> <small>Diagnostics</small></a>
        <nav aria-label="Dashboard">${navItem("overview", "Overview", "/dash")}${navItem("reports", "Reports", "/reports")}${navItem("issues", "Issues", "/issues")}${navItem("demo", "Demo", "/demo")}${navItem("visits", "Visits", "/visits")}</nav>
        <span class="spacer"></span>
        <span class="live" id="live" hidden title="This page updates on its own when reports or issue links change">Live</span>
        <div class="who"><span>${p.member.login}${p.member.role === "admin" ? " · owner" : ""}</span>
          <form method="post" action="/auth/logout"><button type="submit">Sign out</button></form></div>
      </div></header>`
    : "";
  return html`<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<title>${p.title} · Bookclerk Diagnostics</title>
<link rel="stylesheet" href="${ASSET_URLS["dashboard.css"]}"><link rel="icon" href="/static/mark.svg" type="image/svg+xml">
${p.script === false ? "" : html`<script src="${ASSET_URLS["dashboard.js"]}" defer></script>`}</head>
<body${p.bodyClass ? html` class="${p.bodyClass}"` : ""}>${header}<main>${p.body}</main></body></html>`;
}

/**
 * When a sealed report is deleted, with the year, and how far off that is.
 *
 * @param expiresAt - Unix ms.
 * @param now - Unix ms.
 * @returns `2027-03-14 (in 88 days)`, `(today)` within a day.
 */
export function sealedDeletion(expiresAt: number, now: number): string {
  if (!Number.isFinite(expiresAt)) return "";
  const days = Math.floor((expiresAt - now) / 86_400_000);
  const when = days < 1 ? "today" : days === 1 ? "in 1 day" : `in ${days} days`;
  return `${isoTime(expiresAt).slice(0, 10)} (${when})`;
}

/**
 * The maintainers' list of sealed CI reports: private output of the
 * scheduled fuzzing and OSV advisory workflows, one panel per kind with
 * how long its reports are kept, each report with its run, its deletion
 * date and a download link, and for fuzz triage the advisories it backs
 * (see dashboard/sealed.ts).
 *
 * @param d - Rows, kinds and the signed-in maintainer.
 * @returns The document.
 */
export function sealedReportsPage(d: SealedReportsData): SafeHtml {
  const advisoryLink = (r: { ghsa: string; state: string }): SafeHtml =>
    html`${externalLink(`https://github.com/${d.repository}/security/advisories/${r.ghsa}`, r.ghsa, "quiet mono")} <span class="fine">${r.state}</span>`;
  const section = (k: SealedKindSection): SafeHtml => {
    const rows = d.reports.filter((r) => r.kind === k.kind);
    const cols = k.advisories ? 7 : 6;
    return html`<section class="panel"><h2>${k.label} <span class="note">${rows.length === 1 ? "1 report" : `${fmtInt(rows.length)} reports`}</span></h2>
        <p class="fine">${k.lifetime}</p>
        <div class="tbl stack" tabindex="0"><table><thead><tr><th>Report</th><th>Workflow run</th><th>Branch</th><th class="r">Size</th><th>Uploaded</th><th>Deleted</th>${k.advisories ? html`<th>Advisories</th>` : ""}</tr></thead><tbody>${
          rows.length
            ? rows.map(
                (r) => html`<tr>
                <td data-label="Report"><a href="/sealed/${r.id}" download><b>Download</b></a> <span class="mono fine">${r.id.slice(0, 8)}</span></td>
                <td data-label="Workflow run">${externalLink(`https://github.com/${d.repository}/actions/runs/${r.run_id}/attempts/${r.run_attempt}`, `${r.workflow.replace(/^\.github\/workflows\//, "")} #${r.run_id}`, "quiet")}</td>
                <td class="mono" data-label="Branch">${r.ref.replace(/^refs\/heads\//, "")}</td>
                <td class="r num" data-label="Size">${fmtInt(r.size)} B</td>
                <td class="num" data-label="Uploaded">${fmtTime(r.created_at)} UTC</td>
                <td class="num" data-label="Deleted">${sealedDeletion(r.expires_at, d.now)}</td>${
                  k.advisories
                    ? html`<td data-label="Advisories">${
                        r.records.length
                          ? r.records.map((x, i) => html`${i ? ", " : ""}${advisoryLink(x)}`)
                          : html`<span class="fine">not checked yet</span>`
                      }</td>`
                    : ""
                }</tr>`,
              )
            : html`<tr><td colspan="${cols}" class="empty">None kept right now.</td></tr>`
        }</tbody></table></div>
      </section>`;
  };
  return layout({
    title: "Sealed reports",
    member: d.member,
    body: html`<div class="wrap">
      <div class="toolbar"><h1>Sealed CI reports</h1></div>
      <p class="fine">Private workflow output, kept only while a maintainer may need it. Maintainers only; each download is logged.${
        d.truncated ? " Only the newest reports are listed: older ones are kept but not shown." : ""
      }</p>
      ${d.kinds.map(section)}</div>`,
  });
}

/**
 * A centered card page for sign-in states and errors.
 *
 * @param title - Heading.
 * @param body - Paragraphs.
 * @returns The document.
 */
export function messagePage(title: string, body: SafeHtml): SafeHtml {
  return layout({
    title,
    bodyClass: "center",
    body: html`<div class="card signin">
      <div class="brand ink">${MARK}<span>Bookclerk</span> <small>Diagnostics</small></div>
      <h1>${title}</h1>${body}<a class="button" href="/">Back to sign-in</a></div>`,
  });
}

/**
 * The website's privacy page, which the sign-in page links to.
 *
 * @param env - Worker bindings.
 * @returns `<origin>/privacy` when `SITE_URL` is an https origin (a trailing
 *   slash is allowed; a path, query, fragment or credentials are not);
 *   otherwise null.
 */
export function privacyUrl(env: Pick<Env, "SITE_URL">): string | null {
  const site = typeof env.SITE_URL === "string" ? env.SITE_URL.trim() : "";
  let url: URL;
  try {
    url = new URL(site);
  } catch {
    return null;
  }
  const bare = url.pathname === "/" && !url.search && !url.hash && !url.username && !url.password;
  return url.protocol === "https:" && bare ? `${url.origin}/privacy` : null;
}

/**
 * The sign-in page.
 *
 * @param cfg - Organization shown in the copy.
 * @param next - Page to return to after sign-in, from
 *   `safeNext` in auth.ts, or null for the overview.
 * @param privacy - The website's privacy page (see privacyUrl), or null for no link.
 * @returns The document.
 */
export function signInPage(
  cfg: { owner: string },
  next: string | null = null,
  privacy: string | null = null,
): SafeHtml {
  const start = next ? `/auth/github?next=${encodeURIComponent(next)}` : "/auth/github";
  const policy = privacy ? html` ${externalLink(privacy, "Privacy")}` : "";
  return layout({
    title: "Sign in",
    bodyClass: "center",
    body: html`<div class="card signin">
      <div class="brand ink">${MARK}<span>Bookclerk</span> <small>Diagnostics</small></div>
      <h1>Diagnostics reports</h1>
      <p>Reports that Bookclerk users choose to share, grouped with the issues and pull requests that track them. Open to members of the ${cfg.owner} organization on GitHub.</p>
      <a class="button gh" href="${start}">${raw(
        '<svg width="20" height="20" viewBox="0 0 16 16" aria-hidden="true"><path fill="currentColor" d="M8 0a8 8 0 0 0-2.53 15.59c.4.07.55-.17.55-.38v-1.33c-2.23.48-2.7-1.07-2.7-1.07-.36-.92-.89-1.17-.89-1.17-.73-.5.06-.49.06-.49.8.06 1.23.83 1.23.83.72 1.22 1.87.87 2.33.66.07-.52.28-.87.5-1.07-1.78-.2-3.65-.89-3.65-3.95 0-.87.31-1.59.83-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82a7.6 7.6 0 0 1 4 0c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.28.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48v2.2c0 .21.15.46.55.38A8 8 0 0 0 8 0Z"/></svg>',
      )}Sign in with GitHub</a>
      <p class="fine">GitHub asks only to confirm who you are. Bookclerk checks your organization membership on its side and does not keep your GitHub token. Sessions last 8 hours.${policy}</p>
    </div>
    <section class="lookup-cta" aria-labelledby="lookup-cta-title">
      <h2 id="lookup-cta-title">Looking for a report you sent?</h2>
      <p>Open it with the report ID and access code Bookclerk gave you. No sign-in needed.</p>
      <a class="button outline" href="/lookup">Look up your report</a>
    </section>`,
  });
}

/**
 * Link to an issue or pull request on GitHub, built from numbers only.
 *
 * @param cfg - Repository.
 * @param kind - Path segment.
 * @param n - Number.
 * @returns URL.
 */
function ghUrl(cfg: { owner: string; repo: string }, kind: "issues" | "pull", n: number): string {
  return `https://github.com/${cfg.owner}/${cfg.repo}/${kind}/${Number(n)}`;
}

/**
 * Link that leaves the dashboard, for example to GitHub or the website.
 *
 * It opens in a new tab so the dashboard page stays where it was, with
 * `noopener` (the new page gets no `window.opener` handle on this one) and
 * `noreferrer` (no `Referer` header, as the pages' `Referrer-Policy:
 * no-referrer` already asks). A visually hidden note tells screen-reader
 * users about the new tab.
 *
 * @param href - Absolute URL outside the dashboard.
 * @param body - Link text or markup; text is escaped.
 * @param className - Classes for the anchor, or "" for none.
 * @returns The anchor.
 */
export function externalLink(href: string, body: unknown, className: string = ""): SafeHtml {
  const cls = className ? html` class="${className}"` : "";
  return html`<a${cls} href="${href}" target="_blank" rel="noopener noreferrer">${body}<span class="vh"> (opens in a new tab)</span></a>`;
}

/**
 * Chip after an issue's title saying what kind of issue it is: an untriaged
 * batch, or a regression issue linking the closed issue it goes back to.
 *
 * @param cfg - Dashboard config (for the GitHub URL).
 * @param i - Issue row (`kind`, `regression_of`).
 * @returns The chip, or "" for a
 *   plain triage issue.
 */
function issueKindChip(cfg: Repo, i: Pick<IssueRow, "kind" | "regression_of">): SafeHtml | string {
  if (i.kind === "fallback") return html` <span class="chip none">untriaged batch</span>`;
  if (i.regression_of != null)
    return html` ${externalLink(ghUrl(cfg, "issues", i.regression_of), `regression of #${i.regression_of}`, "chip crit")}`;
  return "";
}

/**
 * Chip linking to an issue, or a "Not filed" chip.
 *
 * @param cfg - Repository.
 * @param n - Issue number.
 * @param state - Issue state.
 * @returns The chip.
 */
function issueChip(
  cfg: { owner: string; repo: string },
  n: number | null | undefined,
  state: string | null | undefined,
): SafeHtml {
  if (!n) return html`<span class="chip none">Not filed</span>`;
  return externalLink(
    ghUrl(cfg, "issues", n),
    `#${n}`,
    `chip ${state === "open" ? "open" : "closed"}`,
  );
}

/**
 * "+N" after a report's issue chip when issues besides the tracking one list
 * it; the report's own page names them all and flags the conflict.
 *
 * @param r - Report row.
 * @returns The link, or nothing.
 */
function moreIssues(r: { report_id: string; issue_count?: number | null }): SafeHtml | string {
  const more = Number(r.issue_count ?? 0) - 1;
  if (!(more > 0)) return "";
  return html` <a class="quiet" href="/reports/${r.report_id}" title="Listed in ${more + 1} issues">+${more}</a>`;
}

/**
 * How an issue's fix reads next to its pull request: the version it shipped
 * in, or that it has not shipped yet.
 *
 * @param fix - The issue's entry from `fixStatus`.
 * @returns Short text, empty when there is nothing to add.
 */
function fixNote(fix: { fixedIn: string | null; source: string | null } | undefined): string {
  if (!fix) return "";
  if (fix.fixedIn) return `fixed in ${fix.fixedIn}${fix.source === "manual" ? " (label)" : ""}`;
  return fix.source === "unreleased" ? "merged, not in a release yet" : "";
}

/**
 * How many reports came after an issue's fix, and what "after" means for it.
 *
 * @param fix - The issue's entry from `fixStatus`.
 * @returns One sentence.
 */
function afterFixText(fix: {
  fixedIn: string | null;
  fixAt: number | null;
  after: number;
}): string {
  const n = `${fmtInt(fix.after)} ${fix.after === 1 ? "report" : "reports"} with this signature`;
  if (fix.fixedIn) return `${n} from ${fix.fixedIn} or later`;
  return fix.fixAt
    ? `${n} since the fix merged on ${fmtDay(fix.fixAt)}, before any release carries it`
    : n;
}

/** How a report's link to its tracking issue was made, by ledger `source`. */
const LINK_SOURCE: Readonly<Record<string, string>> = {
  filed: "listed when filed",
  signature: "linked by signature",
  triage: "attached by triage",
  manual: "attached by a member",
};

/**
 * A one-button form that posts a ledger correction to `/issues/link`.
 *
 * @param f - The correction. `options` adds a picker: for `move` and `merge` it
 *   chooses the `to` issue next to the fixed `issue`; for `attach` with no
 *   `issue` it chooses the issue itself.
 * @returns The form.
 */
function linkForm(f: {
  action: "attach" | "detach" | "move" | "merge";
  issue?: number;
  report?: string | null;
  back: string;
  label: string;
  danger?: boolean;
  options?: Array<{ number: number; title: string }>;
  pickerLabel?: string;
  preferred?: number[];
}): SafeHtml {
  const field = f.issue === undefined ? "issue" : "to";
  const id = `${field}-${f.action}-${f.issue ?? "pick"}-${f.report ?? "all"}`;
  // A typed issue number with suggestions, and no default: a member picks
  // the issue on purpose. Issues tracking the same signature come first.
  const preferred = new Set(f.preferred ?? []);
  const options = f.options
    ? [
        ...f.options.filter((o) => preferred.has(o.number)),
        ...f.options.filter((o) => !preferred.has(o.number)),
      ]
    : [];
  const picker = f.options
    ? html`<label class="sr" for="${id}">${f.pickerLabel ?? "Issue"}</label>
        <input class="sel picker-input" id="${id}" name="${field}" list="${id}-list" required inputmode="numeric" pattern="[1-9][0-9]{0,9}" placeholder="Issue number" autocomplete="off"><datalist id="${id}-list">${options.map(
          (o) =>
            html`<option value="${o.number}">#${o.number} ${o.title.slice(0, 60)}${preferred.has(o.number) ? " (same signature)" : ""}</option>`,
        )}</datalist>`
    : "";
  return html`<form method="post" action="/issues/link" class="inline"><input type="hidden" name="action" value="${f.action}">${f.issue === undefined ? "" : html`<input type="hidden" name="issue" value="${f.issue}">`}${f.report ? html`<input type="hidden" name="report" value="${f.report}">` : ""}<input type="hidden" name="back" value="${f.back}">${picker}<button class="button small${f.danger ? " danger" : ""}" type="submit">${f.label}</button></form>`;
}

/** A row of the issue page's report tables: a ledger row or a suggestion. */
type LedgerView = ReportBriefRow & {
  /** `report_issue.source`, or "none" for a suggestion. */
  source: string;
  /** Member who made a manual change. */
  linked_by?: string | null;
  /** When a member made it, Unix ms. */
  linked_at?: number | null;
  /** Whether the report counts under this issue (1 / true) or another. */
  tracked: number | boolean;
};

/** How a ledger row reads, by `source` ("none" for a suggestion). */
const LINK_HOW: Readonly<Record<string, string>> = {
  filed: "filed",
  signature: "signature",
  triage: "triage",
  manual: "attached",
  excluded: "detached",
  none: "not linked",
};

/**
 * How a ledger row reads: its source and, for a member's change, who made
 * it and when.
 *
 * @param l - Ledger row.
 * @returns Short text.
 */
function linkHow(l: {
  source: string;
  linked_by?: string | null;
  linked_at?: number | null;
}): string {
  const base = LINK_HOW[l.source] ?? "";
  if ((l.source === "manual" || l.source === "excluded") && l.linked_by)
    return `${base} by ${l.linked_by}${l.linked_at ? ` on ${fmtDay(l.linked_at)}` : ""}`;
  return base;
}

/**
 * Range picker links that keep the other query parameters.
 *
 * @param url - Current URL.
 * @param current - Active range id.
 * @returns The picker.
 */
function rangePicker(url: URL, current: RangeId): SafeHtml {
  return html`<nav class="picker" aria-label="Time range">${Object.entries(RANGES).map(
    ([id, range]) => {
      const u = new URL(url);
      u.searchParams.set("range", id);
      u.searchParams.delete("page");
      return html`<a href="${u.pathname}${u.search}"${id === current ? raw(' aria-current="true"') : ""}>${range.label}</a>`;
    },
  )}</nav>`;
}

/**
 * Bucket labels and values for a range, oldest first, from the bucket that
 * holds the range start (often partial) to the current one, so every report
 * the range's totals count has a bar.
 *
 * @param now - Unix time in milliseconds.
 * @param range - Range.
 * @param byBucket - Bucket index → values.
 * @returns One per bucket.
 */
export function buckets(
  now: number,
  range: { ms: number; bucket: number },
  byBucket: Map<number, Record<string, number>>,
): { label: string; values: Record<string, number> }[] {
  const last = Math.floor(now / range.bucket);
  const out: { label: string; values: Record<string, number> }[] = [];
  for (let b = Math.floor((now - range.ms) / range.bucket); b <= last; b++) {
    const t = b * range.bucket;
    const label =
      range.bucket < 86_400_000
        ? `${String(new Date(t).getUTCHours()).padStart(2, "0")}:00`
        : fmtDay(t);
    out.push({ label, values: byBucket.get(b) ?? {} });
  }
  return out;
}

/**
 * Daily values for the last `days` days ending today, oldest first.
 *
 * @param now - Unix time in milliseconds.
 * @param days - Number of days.
 * @param byDay - Day index → count.
 * @returns Counts.
 */
export function dailySeries(now: number, days: number, byDay: Map<number, number>): number[] {
  const today = Math.floor(now / 86_400_000);
  const out: number[] = [];
  for (let d = today - days + 1; d <= today; d++) out.push(byDay.get(d) ?? 0);
  return out;
}

/**
 * Report table rows.
 *
 * @param cfg - Repository.
 * @param rows - Report rows with issue columns.
 * @param full - Explorer columns (errors, warnings) rather than the
 *   overview's event count.
 * @returns `<tr>` elements.
 */
function reportRows(cfg: Repo, rows: ReportListRow[], full: boolean): SafeHtml {
  return html`${rows.map(
    (r) => html`<tr>
      ${full ? html`<td class="pick" data-label="Select"><input type="checkbox" form="bulk-triage" name="report" value="${r.report_id}" aria-label="Select report ${String(r.report_id).slice(0, 8)}"></td>` : ""}
      <td class="num" data-label="Received (UTC)">${fmtTime(r.received_at)}</td>
      <td data-label="Report"><a class="mono" href="/reports/${r.report_id}">${String(r.report_id).slice(0, 8)}</a>${reportChips(r)}</td>
      <td class="mono" data-label="Version">${r.version}</td>
      <td data-label="Platform">${`${r.os} ${r.arch}`.trim()}</td>
      <td data-label="Trigger">${r.trigger}</td>
      <td class="mono wrap-any" data-label="What tripped it">${targetBreaks(reportName(r) || "none")}</td>
      ${
        full
          ? html`<td class="r num" data-label="Errors">${r.errors}</td><td class="r num" data-label="Warnings">${r.warnings}</td><td class="r num" data-label="Slowest">${r.peak_latency_ms == null ? "" : fmtMs(r.peak_latency_ms)}</td>`
          : html`<td class="r num" data-label="Events">${r.events}</td>`
      }
      <td data-label="Issue">${issueChip(cfg, r.issue_number, r.issue_state)}${moreIssues(r)}</td></tr>`,
  )}`;
}

/**
 * What a report is called: what tripped it, or its signature's label until
 * it is summarized by the current rules.
 *
 * @param r - The report.
 * @returns The name, or "" for a report without errors and warnings.
 */
function reportName(r: ReportListRow): string {
  return r.title ?? r.signature_label ?? "";
}

/**
 * The report page's panel on what tripped the report: the groups of events
 * its trigger counted, then the other errors and warnings it logged.
 *
 * @param r - The report.
 * @returns The panel, or "" when nothing is known to have tripped it.
 */
function trippedPanel(r: ReportListRow): SafeHtml | string {
  const t = storedTriggerSummary(r.tripped);
  if (t === null || t.groups.length === 0) return "";
  const rows = (groups: readonly EventGroup[]): SafeHtml =>
    html`${groups.map(
      (g) =>
        html`<tr><td class="mono wrap-any" data-label="Event">${targetBreaks(g.label)}</td><td class="r num" data-label="Times">${fmtInt(g.count)}</td><td class="r num" data-label="Slowest">${g.peakLatencyMs === null ? "" : fmtMs(g.peakLatencyMs)}</td></tr>`,
    )}`;
  const table = (label: string, groups: readonly EventGroup[]): SafeHtml =>
    html`<div class="tbl stack" tabindex="0"><table><thead><tr><th>${label}</th><th class="r">Times</th><th class="r">Slowest</th></tr></thead><tbody>${rows(groups)}</tbody></table></div>`;
  const others = `${plural(t.otherErrors, "other error")}, ${plural(t.otherWarnings, "other warning")}`;
  return html`<section class="panel s12"><h2>${t.basis === "first" ? "First problem logged" : "What tripped it"} <span class="note">${plural(t.events, "event")}</span></h2>
    ${table("Event", t.groups)}
    ${t.context.length ? table(`Also logged: ${others}`, t.context) : ""}</section>`;
}

/**
 * Chips after a report link: demo, triage state and mute.
 *
 * @param r - The report.
 * @returns The chips, or nothing.
 */
function reportChips(r: ReportListRow): SafeHtml {
  return html`${r.deployment === "demo" ? html` <span class="chip none" title="Sent by the hosted demo">Demo</span>` : ""}${r.triage_state === "seen" ? html` <span class="chip none" title="Marked seen${r.triaged_by ? ` by ${r.triaged_by}` : ""}">Seen</span>` : ""}${r.triage_state === "noise" ? html` <span class="chip none" title="Marked noise${r.triaged_by ? ` by ${r.triaged_by}` : ""}">Noise</span>` : ""}${Number(r.muted) > 0 ? html` <span class="chip none" title="Its signature is muted">Muted</span>` : ""}`;
}

/**
 * A duration for a table cell.
 *
 * @param ms - Milliseconds.
 * @returns For example `850 ms` or `2.9 s`.
 */
function fmtMs(ms: number): string {
  const n = Number(ms);
  return n < 1000 ? `${fmtInt(n)} ms` : `${(n / 1000).toFixed(1)} s`;
}

/**
 * The source filter: real installs, the hosted demo, or both.
 *
 * @param url - The request URL; other parameters are kept.
 * @param source - The active source.
 * @returns A link group.
 */
function sourcePicker(url: URL, source: ReportSource): SafeHtml {
  const labels: Record<ReportSource, string> = { all: "All", installs: "Installs", demo: "Demo" };
  return html`<nav class="picker" aria-label="Report source">${REPORT_SOURCES.map((s) => {
    const u = new URL(url);
    // Always explicit: the dashboard remembers the last choice, so leaving
    // the parameter out would mean "the remembered one", not "All".
    u.searchParams.set("source", s);
    u.searchParams.delete("page");
    return html`<a href="${u.pathname}${u.search}"${s === source ? raw(' aria-current="true"') : ""}>${labels[s]}</a>`;
  })}</nav>`;
}

/**
 * The overview page.
 *
 * @param d - Query results assembled by routes.ts.
 * @returns The document.
 */
export function overviewPage(d: OverviewData): SafeHtml {
  const range = RANGES[d.rangeId];
  const byBucket = new Map<number, Record<string, number>>();
  for (const row of d.counts) {
    const key = TRIGGER_SERIES.some((s) => s.key === row.trigger && s.key !== "other")
      ? row.trigger
      : "other";
    const vals = byBucket.get(Number(row.bucket)) ?? {};
    vals[key] = (vals[key] ?? 0) + Number(row.n);
    byBucket.set(Number(row.bucket), vals);
  }
  const series = TRIGGER_SERIES.filter((s) =>
    d.counts.some((c) =>
      s.key === "other" ? !TRIGGER_SERIES.some((t) => t.key === c.trigger) : c.trigger === s.key,
    ),
  );
  const delta = d.stats.last24h - d.stats.prev24h;
  const platMax = Math.max(1, ...d.platforms.map((p) => Number(p.n)));
  const verMax = Math.max(1, ...d.versions.map((p) => Number(p.n)));
  const afterFixIssues = [...d.afterFix.values()].filter((a) => a.after > 0).length;
  const budgetFrac = d.budget.cap > 0 ? d.budget.spent / d.budget.cap : 0;
  const source = d.filter.source ?? "all";
  const sourceParam = `&source=${source}`;
  const versionForm = html`<form class="inline" method="get" action="/dash">
      <input type="hidden" name="range" value="${d.rangeId}"><input type="hidden" name="source" value="${source}">
      <label class="sr" for="ov-version">Version</label>
      <select id="ov-version" name="version" class="sel autosubmit"><option value="">All versions</option>${d.versionOptions.map(
        (v) =>
          html`<option value="${v}"${v === d.filter.version ? raw(" selected") : ""}>${v}</option>`,
      )}</select><noscript><button type="submit" class="sel">Apply</button></noscript></form>`;
  const owner =
    d.member.role === "admin"
      ? html`<section class="panel s12" aria-labelledby="owner-h"><h2 id="owner-h">Owner tools</h2>
        <div class="owner-row">
          <form method="post" action="/admin/reindex"><button class="button small" type="submit">Index older reports from storage</button></form>
          <form method="post" action="/admin/sync"><button class="button small" type="submit">Sync issues from GitHub now</button></form>
          <form method="post" action="/admin/sign-out-all"><button class="button small danger" type="submit">Sign out everyone</button></form>
          <span class="fine">${d.reindexNote}</span>
        </div>
        <div class="tbl" tabindex="0"><table><thead><tr><th>Time (UTC)</th><th>Member</th><th>Action</th><th>Report</th></tr></thead><tbody>${d.access.map(
          (a) =>
            html`<tr><td class="num">${fmtTime(a.at)}</td><td>${a.login}</td><td>${a.action}</td><td>${a.report_id ? html`<a class="mono" href="/${a.action === "open-sealed" ? "sealed" : "reports"}/${a.report_id}">${String(a.report_id).slice(0, 8)}</a>` : ""}</td></tr>`,
        )}</tbody></table></div></section>`
      : "";
  return layout({
    title: "Overview",
    member: d.member,
    nav: "overview",
    body: html`<div class="wrap">
      <div data-live="cap">${d.capReached ? html`<p class="banner">Today's indexing limit is reached. New reports are stored but not shown here until an owner presses Index older reports.</p>` : ""}</div>
      <div class="toolbar"><h1>Overview</h1>${versionForm}${sourcePicker(d.url, source)}${rangePicker(d.url, d.rangeId)}</div>
      <div class="grid" data-live="overview">
        <section class="panel stat s2"><h2>Reports, 24h</h2><div class="v">${fmtInt(d.stats.last24h)}</div><div class="d">${delta >= 0 ? "+" : "−"}${fmtInt(Math.abs(delta))} on the day before</div></section>
        <section class="panel stat s2"><h2>Reports, ${range.label}</h2><div class="v">${fmtInt(d.stats.total)}</div>${sparkline(d.totalSeries, "teal", 120, 28, true)}</section>
        <section class="panel stat warn s2"><h2><a class="quiet" href="/reports?range=${d.rangeId}&amp;triage=needs${sourceParam}">Needs triage</a></h2><div class="v">${fmtInt(d.stats.needsTriage)}</div><div class="d">no issue, not marked, not muted</div></section>
        <section class="panel stat s2"><h2>Active installs</h2><div class="v">${fmtInt(d.usage.weekly)}</div><div class="d">this week · ${fmtInt(d.usage.monthly)} this month${d.usage.byKind.length ? ` · ${d.usage.byKind.map((k) => `${fmtInt(k.n)} ${k.kind}`).join(", ")}` : ""}</div></section>
        <section class="panel stat${afterFixIssues ? " crit" : ""} s2"><h2>After a fix</h2><div class="v">${fmtInt(afterFixIssues)}</div><div class="d">of ${fmtInt(d.stats.openIssues)} open issues seen again from the fixed version on</div></section>
        <section class="panel stat s2"><h2>Triage budget</h2><div class="v small">${fmtInt(d.budget.spent)}<span class="of"> / ${fmtInt(d.budget.cap)}</span></div>${meter(budgetFrac, "fill-amber", `${Math.round(budgetFrac * 100)} percent of today's neurons used`)}<div class="d">neurons used today (UTC), ${fmtInt(d.budget.week)} in the last 7 days</div></section>

        <section class="panel s8"><h2>Reports per ${range.bucket < 86_400_000 ? "hour" : "day"}, by trigger <span class="legend">${series.map((s) => html`<span><i class="${s.cls}"></i>${s.key}</span>`)}</span></h2>
          ${stackedBars(buckets(d.now, range, byBucket), series.length ? series : TRIGGER_SERIES.slice(0, 1), "Stacked bars of reports per time bucket by trigger")}</section>
        <section class="panel s4"><h2>Platforms</h2><div class="tbl" tabindex="0"><table><thead><tr><th>OS / arch</th><th class="r">Reports</th><th><span class="sr">Share</span></th></tr></thead><tbody>${d.platforms.map(
          (p) =>
            html`<tr><td>${String(p.key).trim() || "unknown"}</td><td class="r num">${fmtInt(p.n)}</td><td class="bar-cell">${meter(Number(p.n) / platMax)}</td></tr>`,
        )}</tbody></table></div></section>

        <section class="panel s7"><h2>Top error signatures <a href="/reports?range=${d.rangeId}${sourceParam}">Explore</a></h2><div class="tbl stack" tabindex="0"><table><thead><tr><th>Signature</th><th class="r">${range.label}</th><th>Trend</th><th>Tracked by</th></tr></thead><tbody>${d.signatures.map(
          (s) =>
            html`<tr><td class="mono wrap-any" data-label="Signature"><a class="quiet" href="/reports?range=${d.rangeId}&amp;signature=${s.signature}${sourceParam}">${targetBreaks(String(s.label))}</a></td><td class="r num" data-label="${range.label}">${fmtInt(s.n)}</td><td data-label="Trend">${sparkline(dailySeries(d.now, 14, s.days), s.issue ? "muted" : "amber")}</td><td data-label="Tracked by">${issueChip(d.cfg, s.issue?.number, s.issue?.state)}</td></tr>`,
        )}</tbody></table></div></section>
        <section class="panel s5"><h2>Versions</h2><div class="tbl" tabindex="0"><table><thead><tr><th>Version</th><th class="r">Reports</th><th class="r">Errors + warnings / report</th><th><span class="sr">Share</span></th></tr></thead><tbody>${d.versions.map(
          (v) =>
            html`<tr><td class="mono">${String(v.key) || "unknown"}</td><td class="r num">${fmtInt(v.n)}</td><td class="r num">${(Number(v.errors ?? 0) + Number(v.warnings ?? 0)).toFixed(1)}</td><td class="bar-cell">${meter(Number(v.n) / verMax)}</td></tr>`,
        )}</tbody></table></div></section>

        <section class="panel s12"><h2>Needs triage <a href="/reports?range=${d.rangeId}&amp;triage=needs${sourceParam}">Open the queue</a></h2><div class="tbl stack" tabindex="0"><table><thead><tr><th>Received (UTC)</th><th>Report</th><th>Version</th><th>Platform</th><th>Trigger</th><th>What tripped it</th><th class="r">Events</th><th>Issue</th></tr></thead><tbody>${d.queue.length ? reportRows(d.cfg, d.queue, false) : html`<tr><td colspan="8" class="empty">Nothing needs triage in this range.</td></tr>`}</tbody></table></div></section>
        ${owner}
      </div></div>`,
  });
}

/**
 * The reports explorer.
 *
 * @param d - Query results assembled by routes.ts.
 * @returns The document.
 */
export function reportsPage(d: ReportsData): SafeHtml {
  const sel = (
    id: string,
    name: string,
    label: string,
    options: [string, string][],
    value: string,
  ): SafeHtml => html`<label class="sr" for="${id}">${label}</label>
    <select id="${id}" name="${name}" class="sel autosubmit">${options.map(
      ([v, text]) =>
        html`<option value="${v}"${v === value ? raw(" selected") : ""}>${text}</option>`,
    )}</select>`;
  const pages = Math.max(1, Math.ceil(d.total / d.pageSize));
  const pageLink = (p: number, text: string): SafeHtml => {
    const u = new URL(d.url);
    u.searchParams.set("page", String(p));
    return html`<a class="button small" href="${u.pathname}${u.search}">${text}</a>`;
  };
  return layout({
    title: "Reports",
    member: d.member,
    nav: "reports",
    body: html`<div class="wrap">
      <div class="toolbar"><h1>Reports</h1>${sourcePicker(d.url, d.filter.source ?? "all")}${rangePicker(d.url, d.rangeId)}</div>
      <section class="panel">
        <form class="filters" method="get" action="/reports">
          <input type="hidden" name="range" value="${d.rangeId}">
          <input type="hidden" name="source" value="${d.filter.source ?? "all"}">
          ${d.filter.signature ? html`<input type="hidden" name="signature" value="${d.filter.signature}">` : ""}
          ${sel("f-ver", "version", "Version", [["", "All versions"], ...d.options.versions.map((v): [string, string] => [v, v])], d.filter.version ?? "")}
          ${sel("f-os", "platform", "Platform", [["", "All platforms"], ...d.options.platforms.map((v): [string, string] => [v, v])], d.filter.platform ?? "")}
          ${sel("f-trig", "trigger", "Trigger", [["", "All triggers"], ...d.options.triggers.map((v): [string, string] => [v, v])], d.filter.trigger ?? "")}
          ${sel(
            "f-filed",
            "filed",
            "Filed",
            [
              ["", "Filed or not"],
              ["no", "Not filed"],
              ["yes", "Filed"],
            ],
            d.filter.filed ?? "",
          )}
          ${sel(
            "f-triage",
            "triage",
            "Triage",
            [
              ["", "Any triage state"],
              ["needs", "Needs triage"],
              ["seen", "Seen"],
              ["noise", "Noise"],
            ],
            d.filter.triage ?? "",
          )}
          <noscript><button class="button small" type="submit">Apply</button></noscript>
          <span class="fine" data-live="total">${fmtInt(d.total)} reports · page ${d.page} of ${pages}${d.filter.signature ? html` · signature <span class="mono">${d.filter.signature}</span> <a href="/reports?range=${d.rangeId}&amp;source=${d.filter.source ?? "all"}">clear</a>` : ""}</span>
        </form>
        <form id="bulk-triage" class="bulk" method="post" action="/reports/triage">
          <input type="hidden" name="back" value="${d.url.pathname}${d.url.search}">
          <span class="fine">Selected reports:</span>
          <button class="button small" type="submit" name="state" value="seen">Mark seen</button>
          <button class="button small" type="submit" name="state" value="noise">Mark noise</button>
          <button class="button small" type="submit" name="state" value="clear">Back to the queue</button>
        </form>
        <div class="tbl stack" tabindex="0" data-live="rows"><table><thead><tr><th class="pick"><span class="sr">Select</span></th><th>Received (UTC)</th><th>Report</th><th>Version</th><th>Platform</th><th>Trigger</th><th>What tripped it</th><th class="r">Errors</th><th class="r">Warnings</th><th class="r">Slowest</th><th>Issue</th></tr></thead>
          <tbody>${d.rows.length ? reportRows(d.cfg, d.rows, true) : html`<tr><td colspan="11" class="empty">No reports match these filters.</td></tr>`}</tbody></table></div>
        <div class="pager" data-live="pager">${d.page > 1 ? pageLink(d.page - 1, "Newer") : ""}${d.page < pages ? pageLink(d.page + 1, "Older") : ""}</div>
      </section></div>`,
  });
}

/**
 * A count with its noun, singular for one.
 *
 * @param n - Count.
 * @param noun - Singular noun.
 * @returns For example `1 error`, `3 errors`.
 */
function plural(n: number, noun: string): string {
  return `${fmtInt(n)} ${noun}${Number(n) === 1 ? "" : "s"}`;
}

/**
 * Bounded text for an untrusted JSON value: strings as they are, anything
 * else as JSON. Never throws (objects from storage may carry keys such as
 * `toString` that break `String()`).
 *
 * @param value - Field key or value from storage.
 * @param max - Longest result, in characters.
 * @returns The text, or an empty string when it cannot be shown.
 */
function fieldText(value: unknown, max: number): string {
  if (typeof value === "string") return value.slice(0, max);
  try {
    return String(JSON.stringify(value) ?? "").slice(0, max);
  } catch {
    return "";
  }
}

/**
 * The source commit a report names, shown after its version.
 *
 * @param p - The stored payload (untrusted).
 * @param indexed - The index's copy, used once the stored copy is deleted.
 * @returns ` (abc1234)` for a 7 to 40 digit hex commit, else nothing.
 */
function buildCommit(p: JsonObject, indexed: string): SafeHtml | string {
  const stored = p.build_commit;
  const commit = typeof stored === "string" && stored !== "" ? stored : indexed;
  if (!/^[0-9a-f]{7,40}$/.test(commit)) return "";
  return html` <span class="fine">(${commit.slice(0, 12)})</span>`;
}

/**
 * The rustc release and channel a report's client was built with.
 *
 * @param p - The stored payload (untrusted), empty once deleted.
 * @param indexed - The index's copy (reports indexed before it kept one
 *   have "").
 * @param deleted - Whether the sender deleted the stored copy.
 * @returns The text for the row.
 */
function rustcText(p: JsonObject, indexed: string, deleted: boolean): string {
  if (typeof p.rustc_release === "string" && p.rustc_release) {
    const channel = typeof p.rustc_channel === "string" ? p.rustc_channel.slice(0, 32) : "";
    return `${p.rustc_release.slice(0, 64)} ${channel}`.trim();
  }
  if (indexed) return indexed.slice(0, 100);
  return deleted ? "deleted with the stored copy" : "not reported";
}

/**
 * The CPU and memory limits a report's node ran under, as one row.
 *
 * @param p - The stored payload (untrusted).
 * @returns A row such as "0.25 CPU, 1 GiB", or nothing when none is reported.
 */
function nodeLimits(p: JsonObject): SafeHtml | string {
  const limits = asObject(p.limits);
  const parts: string[] = [];
  const cpu = limits.cpu_millis;
  if (typeof cpu === "number" && Number.isSafeInteger(cpu) && cpu > 0) {
    parts.push(`${(cpu / 1000).toFixed(2).replace(/\.?0+$/, "")} CPU`);
  }
  const memory = limits.memory_bytes;
  if (typeof memory === "number" && Number.isSafeInteger(memory) && memory > 0) {
    const mib = memory / 1024 / 1024;
    parts.push(
      mib >= 1024 ? `${(mib / 1024).toFixed(1).replace(/\.0$/, "")} GiB` : `${Math.round(mib)} MiB`,
    );
  }
  const cpus = limits.cpus;
  if (typeof cpus === "number" && Number.isSafeInteger(cpus) && cpus > 0) {
    parts.push(`${cpus} visible ${cpus === 1 ? "CPU" : "CPUs"}`);
  }
  if (!parts.length) return "";
  return html`<div><dt>Node limits</dt><dd>${parts.join(", ")}</dd></div>`;
}

/** Event levels the log shows, most severe first. */
const LEVELS = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"] as const;

/** One of `LEVELS`. */
type Level = (typeof LEVELS)[number];

/** Button text for each level's filter. */
const LEVEL_NAMES: Readonly<Record<Level, string>> = {
  ERROR: "Errors",
  WARN: "Warnings",
  INFO: "Info",
  DEBUG: "Debug",
  TRACE: "Trace",
};

/**
 * Whether text names one of `LEVELS`.
 *
 * @param level - Uppercase level text.
 * @returns True for a level the log shows.
 */
function isLevel(level: string): level is Level {
  return (LEVELS as readonly string[]).includes(level);
}

/** Shortest run of DEBUG/TRACE rows from one crate that is folded away. */
export const RUN_MIN = 5;

/** Pause between two events, in milliseconds, that the log marks. */
export const GAP_MS = 50;

/** Most crates offered as toggles; the rest stay on. */
const MAX_CRATES = 12;

/**
 * The crate an event target names: the text before the first `::`.
 *
 * @param target - Event target.
 * @returns At most 64 characters, or "unknown".
 */
export function crateOf(target: string): string {
  return target.split("::", 1)[0]?.slice(0, 64) || "unknown";
}

/**
 * An event target with a line-break opportunity after each `::`, so a long
 * module path wraps between its parts instead of mid-word.
 *
 * @param target - Event target (untrusted; each part is escaped).
 * @returns The parts joined by `::<wbr>`.
 */
export function targetBreaks(target: string): SafeHtml {
  return html`${target.split("::").map((part, i) => (i === 0 ? html`${part}` : html`::<wbr>${part}`))}`;
}

/**
 * Event log rows for a stored report, with level counts, the crates seen
 * and the first warning or error.
 *
 * Runs of {@link RUN_MIN} or more DEBUG/TRACE rows in a row from the same
 * crate fold into a `<details>` that names the crate and the count, so a
 * flood of protocol frames does not bury the lines around it. A pause of
 * more than {@link GAP_MS} between two events gets a marker. The first
 * ERROR or WARN row carries the id `first-problem`.
 *
 * @param events - `payload.events` from storage (untrusted).
 * @returns Counts by level, crates by row count (most first, at most
 *   twelve), whether a problem row exists, and the rows.
 */
export function eventLog(events: unknown): {
  counts: Record<Level, number>;
  crates: Array<{ crate: string; n: number }>;
  problem: boolean;
  rows: SafeHtml;
} {
  const list: unknown[] = Array.isArray(events) ? events.slice(0, MAX_SUBMIT_EVENTS) : [];
  const counts: Record<Level, number> = { ERROR: 0, WARN: 0, INFO: 0, DEBUG: 0, TRACE: 0 };
  const crateCounts = new Map<string, number>();
  let problem = false;
  const parsed = list.map((ev) => {
    const e = asObject(ev);
    const levelText = typeof e.level === "string" ? e.level.toUpperCase() : "";
    const named = levelText === "WARNING" ? "WARN" : levelText;
    const level: Level = isLevel(named) ? named : "INFO";
    counts[level] += 1;
    const target = typeof e.target === "string" ? e.target.slice(0, 256) : "";
    const crate = crateOf(target);
    crateCounts.set(crate, (crateCounts.get(crate) ?? 0) + 1);
    const ms =
      typeof e.ts_unix_ms === "number" && Number.isSafeInteger(e.ts_unix_ms) ? e.ts_unix_ms : null;
    const fields = Array.isArray(e.fields)
      ? e.fields
          .slice(0, 20)
          .filter((f: unknown): f is [unknown, unknown] => Array.isArray(f) && f.length === 2)
          .map(([k, v]: [unknown, unknown]) => `${fieldText(k, 64)}=${fieldText(v, 256)}`)
          .join(" ")
      : "";
    const message = typeof e.message === "string" ? e.message.slice(0, 8000) : "";
    const first = !problem && (level === "ERROR" || level === "WARN");
    if (first) problem = true;
    const row = html`<div class="row lv-${level.toLowerCase()}" data-crate="${crate}"${first ? raw(' id="first-problem"') : ""}><span class="t">${isoTime(e.ts_unix_ms).slice(11, 23)}</span><span class="lv">${level}</span><span class="tg">${targetBreaks(target)}</span><span class="msg">${message}${fields ? html` <span class="fields">${fields}</span>` : ""}</span></div>`;
    return { level, crate, ms, row };
  });
  const out: SafeHtml[] = [];
  let prevMs: number | null = null;
  for (let i = 0; i < parsed.length;) {
    const head = parsed[i];
    if (!head) break;
    if (head.ms !== null && prevMs !== null && head.ms - prevMs > GAP_MS) {
      out.push(html`<div class="gap" aria-hidden="true">+${fmtMs(head.ms - prevMs)}</div>`);
    }
    const quiet = (x: (typeof parsed)[number] | undefined): boolean =>
      x !== undefined && (x.level === "DEBUG" || x.level === "TRACE") && x.crate === head.crate;
    let end = i;
    while (quiet(parsed[end])) end += 1;
    if (end - i >= RUN_MIN) {
      const run = parsed.slice(i, end);
      const levels = new Set(run.map((x) => x.level.toLowerCase()));
      const only = levels.size === 1 ? ` only-${[...levels][0]}` : "";
      out.push(
        html`<details class="run${only}" data-crate="${head.crate}"><summary>${fmtInt(run.length)} debug and trace lines from ${head.crate}</summary>${run.map((x) => x.row)}</details>`,
      );
      prevMs = run[run.length - 1]?.ms ?? prevMs;
      i = end;
    } else {
      out.push(head.row);
      prevMs = head.ms ?? prevMs;
      i += 1;
    }
  }
  const crates = [...crateCounts]
    .map(([crate, n]) => ({ crate, n }))
    .sort((a, b) => b.n - a.n || a.crate.localeCompare(b.crate))
    .slice(0, MAX_CRATES);
  return { counts, crates, problem, rows: html`${out}` };
}

/**
 * A triage proposal on a report page, with the button that files it.
 *
 * @param report - Report ID.
 * @param view - The proposal.
 * @returns The panel part.
 */
function proposalPanel(report: string, view: ProposalView): SafeHtml {
  const p = view.proposal;
  const file = (label: string) =>
    html`<form method="post" action="/reports/ai-triage/file"><input type="hidden" name="report" value="${report}"><button type="submit" class="button small">${label}</button></form>`;
  switch (p.kind) {
    case "issue":
      return html`<div class="proposal"><h3>Proposed issue</h3><p><strong>${p.title}</strong>${p.bug ? html` <span class="chip open">bug</span>` : ""}</p><pre class="proposal-body">${p.body}</pre>${file("Open issue")}<p class="fine">Files this on GitHub with this report listed, as the daily run would.</p></div>`;
    case "attach":
      return html`<div class="proposal"><h3>Proposed issue</h3><p>Triage says this report belongs to <a href="/issues/${p.issue}">#${p.issue}${view.issueTitle ? ` ${view.issueTitle}` : ""}</a>.</p>${file(`Attach to #${p.issue}`)}</div>`;
    case "none":
      return html`<div class="proposal"><p class="fine">Triage judged this report noise: nothing to file. Mark it noise to take it out of the queue.</p></div>`;
  }
}

/**
 * One report.
 *
 * @param d - Query results assembled by routes.ts.
 * @returns The document.
 */
export function reportPage(d: ReportData): SafeHtml {
  const r = d.report;
  const p = asObject(d.stored?.payload);
  const log = eventLog(p.events);
  const title = reportName(r) || "Report";
  const fix = d.fix;
  const filters = LEVELS.filter((l) => log.counts[l] > 0).map(
    (l) =>
      html`<button type="button" class="lvl-toggle" data-level="${l.toLowerCase()}" aria-pressed="${l === "DEBUG" || l === "TRACE" ? "false" : "true"}">${LEVEL_NAMES[l]} ${log.counts[l]}</button>`,
  );
  return layout({
    title: `Report ${String(r.report_id).slice(0, 8)}`,
    member: d.member,
    nav: "reports",
    body: html`<div class="wrap">
      <div class="toolbar column"><span class="crumb"><a href="/reports">Reports</a> / <span class="mono">${r.report_id}</span></span>
        <h1 data-live="title">${title}</h1><span class="fine">Your view of this report is recorded in the access log.</span></div>
      <div class="grid">
        <section class="panel s8"><h2>Report</h2><dl class="meta">
          <div><dt>Received</dt><dd class="num">${fmtTime(r.received_at)} UTC</dd></div>
          <div><dt>Version</dt><dd class="mono">${r.version}${buildCommit(p, String(r.build_commit ?? ""))}</dd></div>
          <div><dt>Platform</dt><dd>${`${r.os} ${r.arch}`.trim()}${r.distro ? `, ${r.distro}` : ""}</dd></div>
          ${nodeLimits(p)}
          <div><dt>rustc</dt><dd class="mono">${rustcText(p, String(r.rustc ?? ""), Boolean(r.deleted_at))}</dd></div>
          <div><dt>Trigger</dt><dd>${r.trigger}</dd></div>
          <div><dt>Events</dt><dd class="num">${fmtInt(r.events)} (${plural(r.errors, "error")}, ${plural(r.warnings, "warning")})</dd></div>
          <div><dt>Signature</dt><dd class="mono">${r.signature ? html`<a href="/reports?range=90d&amp;signature=${r.signature}">${r.signature}</a>` : "none"}${r.signature ? html` <span class="fine">${d.installs ? `from ${plural(d.installs, "install")} that share usage` : "no install that shares usage reported it"}</span>` : ""}</dd></div>
          ${r.route ? html`<div><dt>Route</dt><dd class="mono">${r.route}</dd></div>` : ""}
          ${r.peak_latency_ms == null ? "" : html`<div><dt>Slowest request</dt><dd class="num">${fmtMs(r.peak_latency_ms)}</dd></div>`}
          ${r.deployment === "demo" ? html`<div><dt>Source</dt><dd><span class="chip none">Demo</span> <span class="fine">sent by the hosted demo, not a real install</span></dd></div>` : ""}
        </dl></section>
        <section class="panel s4" data-live="tracked"><h2>Tracked by</h2><div class="links">
          ${
            d.issues.length
              ? d.issues.map(
                  (i, n) =>
                    html`<div class="link-item"><span class="chip ${i.state === "open" ? "open" : "closed"}">${i.state === "open" ? "Open" : "Closed"}</span><a href="/issues/${i.number}">#${i.number} ${i.title}</a>${issueKindChip(d.cfg, i)} <span class="fine">${n === 0 ? (LINK_SOURCE[i.source] ?? "") : "also lists it"}</span> ${linkForm({ action: "detach", issue: Number(i.number), report: String(r.report_id), back: `/reports/${r.report_id}`, label: "Detach" })}</div>`,
                )
              : html`<p class="fine">No issue lists this report yet. Triage may have judged it noise, or ingest has not run since it arrived.</p>`
          }
          ${d.issues.length === 0 && !r.deleted_at ? html`<form class="link-item" method="post" action="/reports/ai-triage"><input type="hidden" name="report" value="${r.report_id}"><button type="submit" class="button small outline">Triage now</button> <span class="fine">Asks the triage model about this report; you file what it proposes.</span></form>` : ""}
          ${d.triageNote ? html`<p class="fine" role="status">${d.triageNote}</p>` : ""}
          ${d.issues.length === 0 && d.proposal ? proposalPanel(String(r.report_id), d.proposal) : ""}
          ${d.issues.length === 0 && d.openIssues?.length ? html`<div class="link-item">${linkForm({ action: "attach", report: String(r.report_id), back: `/reports/${r.report_id}`, label: "Attach", options: d.openIssues, pickerLabel: "Attach to issue", preferred: d.signatureIssues })}</div>` : ""}
          ${d.issues.length > 1 ? html`<p class="fine"><span class="chip crit">Conflict</span> ${d.issues.length} issues list this report; it counts under #${d.issues[0]?.number} until a member detaches it from the others.</p>` : ""}
          ${d.prs.map((pr) => html`<div class="link-item"><span class="chip ${pr.state}">${{ open: "Open", closed: "Closed", merged: "Merged" }[pr.state] ?? pr.state}</span>${externalLink(ghUrl(d.cfg, "pull", pr.pr_number), `#${pr.pr_number} ${pr.title}`)}</div>`)}
          ${fix && fixNote(fix) ? html`<div class="link-item"><span class="chip ${fix.fixedIn ? "merged" : "none"}">${fix.fixedIn ? "Fixed" : "Merged"}</span><span class="fine">${fixNote(fix)}${d.issues.some((i) => Number(i.number) === fix.issue) ? "" : html`, per ${externalLink(ghUrl(d.cfg, "issues", fix.issue), `#${fix.issue}`)}, which tracks this signature`}</span></div>` : ""}
          ${fix && (d.regression || fix.after > 0) ? html`<div class="link-item"><span class="chip crit">${d.regression ? "Regression" : "Seen after fix"}</span><span class="fine">${d.regression ? `this report runs ${r.version}, after the fix; ` : ""}${afterFixText(fix)}</span></div>` : ""}
        </div></section>
        ${triagePanel(d)}
        ${d.stored ? unitsPanel(p) : ""}
        ${trippedPanel(r)}
        <section class="panel s12"><h2>Event log <span class="note">secrets were redacted on the client before upload</span></h2>
          ${
            d.stored
              ? html`<div class="log-tools"><div class="filters" role="group" aria-label="Levels">${filters}</div>${log.crates.length > 1 ? html`<div class="filters crate-tools" role="group" aria-label="Crates" hidden>${log.crates.map((c) => html`<button type="button" class="lvl-toggle crate-toggle" data-crate="${c.crate}" aria-pressed="true">${c.crate} ${c.n}</button>`)}</div>` : ""}${log.problem ? html`<a class="fine" href="#first-problem">Jump to the first warning or error</a>` : ""}<div class="copy-tools" hidden><button type="button" class="log-copy" data-copy="shown">Copy shown</button><button type="button" class="log-copy" data-copy="all">Copy all</button><button type="button" class="log-copy" data-copy="issue" title="Markdown for a GitHub issue: the report's facts and the shown lines">Copy for issue</button><span class="fine" id="copy-status" role="status"></span></div></div><div class="log" id="log" tabindex="0" role="log" aria-label="Report events" data-report="${r.report_id}" data-version="${r.version}" data-platform="${`${r.os} ${r.arch}`.trim()}" data-trigger="${r.trigger}" data-signature="${r.signature_label ?? ""}" data-route="${r.route}">${log.rows}</div>`
              : r.deleted_at
                ? html`<p class="banner">The report's sender deleted its stored copy on ${fmtTime(Number(r.deleted_at))} UTC. The index entry and the issue links above stay, so the report still counts.</p>`
                : html`<p class="banner">The stored report could not be read from storage. The index entry above is all that is available.</p>`
          }
        </section>
        <section class="panel s6" data-live="sig-days"><h2>Same signature, last 14 days</h2>${r.signature ? histogram(d.sigDays, d.sigMarker, "Reports per day with this signature") : html`<p class="fine">This report has no errors or warnings to group by.</p>`}</section>
        <section class="panel s6" data-live="similar"><h2>Similar reports</h2><div class="tbl" tabindex="0"><table><thead><tr><th>Received (UTC)</th><th>Report</th><th>Version</th><th>Platform</th></tr></thead><tbody>${
          d.similar.length
            ? d.similar.map(
                (s) =>
                  html`<tr><td class="num">${fmtTime(s.received_at)}</td><td><a class="mono" href="/reports/${s.report_id}">${String(s.report_id).slice(0, 8)}</a></td><td class="mono">${s.version}</td><td>${`${s.os} ${s.arch}`.trim()}</td></tr>`,
              )
            : html`<tr><td colspan="4" class="empty">No other report shares this signature.</td></tr>`
        }</tbody></table></div></section>
      </div></div>`,
  });
}

/** Most series the units-of-work panel lists. */
const MAX_PANEL_SERIES = 15;

/** Plain names of the unit kinds a report counts. */
const UNIT_KINDS: Record<string, string> = {
  request: "Request",
  job: "Job",
  event: "Event",
  scheduled: "Scheduled",
  plugin_call: "Plugin call",
};

/**
 * A unit kind's plain name.
 *
 * @param kind - The report's kind (untrusted).
 * @returns The name, or the kind as sent.
 */
function unitKind(kind: string): string {
  return Object.hasOwn(UNIT_KINDS, kind) ? (UNIT_KINDS[kind] ?? kind) : kind;
}

/**
 * An outcome chip: plain text for `ok`, marked otherwise.
 *
 * @param outcome - The report's outcome (untrusted).
 * @returns The cell content.
 */
function outcomeChip(outcome: string): SafeHtml | string {
  return outcome === "ok" ? "ok" : html`<span class="chip crit">${outcome}</span>`;
}

/**
 * The clock part of a Unix time in UTC, read after the `T` of its ISO form so
 * an expanded year (`+275760-…`) cannot shift it.
 *
 * @param ms - Milliseconds since the Unix epoch.
 * @param length - Characters to keep: 5 for `HH:MM`, 8 for `HH:MM:SS`.
 * @returns The clock text, or "" when the time is not a valid date.
 */
function clockOf(ms: number, length: number): string {
  const iso = isoTime(ms);
  return iso.slice(iso.indexOf("T") + 1).slice(0, length);
}

/**
 * Rows of failed or slowest units.
 *
 * @param units - The units.
 * @param empty - Text when there are none.
 * @returns Table rows.
 */
function unitRows(units: readonly TelemetryUnit[], empty: string): SafeHtml | SafeHtml[] {
  return units.length
    ? units.map(
        (u) =>
          html`<tr><td class="num">${clockOf(u.end_unix_ms, 8)}</td><td>${unitKind(u.kind)}</td><td class="mono">${u.op ?? ""}${u.status === undefined ? "" : ` ${u.status}`}</td><td class="mono">${u.plugin ?? ""}</td><td>${outcomeChip(u.outcome)}</td><td class="num">${fmtMs(u.duration_ms)}</td><td class="mono" title="${u.trace_id}">${u.trace_id.slice(0, 8)}</td></tr>`,
      )
    : html`<tr><td colspan="7" class="empty">${empty}</td></tr>`;
}

/**
 * The units-of-work panel: the report's per-minute totals summed over its
 * window, and its failed and slowest units with their trace ids (the log
 * lines of the same trace carry them too). Empty when the report has no
 * `telemetry` section (older clients) or it is malformed.
 *
 * @param payload - The stored report body (untrusted).
 * @returns The panel, or "".
 */
export function unitsPanel(payload: JsonObject): SafeHtml | string {
  const t = telemetryOf(payload);
  if (t === null) return "";
  const first = t.minutes[0]?.start_unix_ms;
  const last = t.minutes[t.minutes.length - 1]?.start_unix_ms;
  const span =
    first === undefined || last === undefined
      ? "no units in the window"
      : `${fmtTime(first)} to ${clockOf(last + t.interval_ms, 5)} UTC`;
  const overflow = t.minutes.reduce((n, m) => n + (m.overflow ?? 0), 0);
  const series = windowSeries(t, MAX_PANEL_SERIES);
  return html`<section class="panel s12"><h2>Units of work <span class="note">${span}; durations are upper bounds of their bucket</span></h2>
    <div class="tbl" tabindex="0"><table><thead><tr><th>Kind</th><th>Operation</th><th>Plugin</th><th>Outcome</th><th class="r">Units</th><th class="r">Worst minute p95</th><th class="r">Longest</th><th class="r">Total</th></tr></thead><tbody>${
      series.length
        ? series.map(
            (s) =>
              html`<tr><td>${unitKind(s.kind)}</td><td class="mono">${s.op ?? ""}${s.status === undefined ? "" : ` ${s.status}`}</td><td class="mono">${s.plugin ?? ""}</td><td>${outcomeChip(s.outcome)}</td><td class="r num">${fmtInt(s.count)}</td><td class="r num">${fmtMs(s.worst_p95_ms)}</td><td class="r num">${fmtMs(s.max_ms)}</td><td class="r num">${fmtMs(s.total_ms)}</td></tr>`,
          )
        : html`<tr><td colspan="8" class="empty">No unit of work finished in the window.</td></tr>`
    }</tbody></table></div>
    ${overflow > 0 ? html`<p class="fine">${plural(overflow, "more unit")} fell in series past the client's per-minute limit.</p>` : ""}
    <h3>Failed</h3><div class="tbl" tabindex="0"><table><thead><tr><th>Ended (UTC)</th><th>Kind</th><th>Operation</th><th>Plugin</th><th>Outcome</th><th class="r">Took</th><th>Trace</th></tr></thead><tbody>${unitRows(
      t.failed,
      t.trimmed === true ||
        overflow > 0 ||
        t.minutes.some((m) => m.series.some((s) => s.outcome !== "ok"))
        ? "No failed unit was kept in the report."
        : "Every unit ended ok.",
    )}</tbody></table></div>
    <h3>Slowest</h3><div class="tbl" tabindex="0"><table><thead><tr><th>Ended (UTC)</th><th>Kind</th><th>Operation</th><th>Plugin</th><th>Outcome</th><th class="r">Took</th><th>Trace</th></tr></thead><tbody>${unitRows(t.slowest, "No unit of work finished in the window.")}</tbody></table></div>
  </section>`;
}

/**
 * The report page's triage panel: its triage state with buttons to change
 * it, and the mute on its signature with a form to set or lift one.
 *
 * @param d - The report page's data.
 * @returns The panel.
 */
function triagePanel(d: ReportData): SafeHtml {
  const r = d.report;
  const back = `/reports/${r.report_id}`;
  const mark = (state: string, label: string): SafeHtml =>
    html`<form method="post" action="/reports/triage" class="inline"><input type="hidden" name="report" value="${r.report_id}"><input type="hidden" name="back" value="${back}"><input type="hidden" name="state" value="${state}"><button class="button small" type="submit">${label}</button></form>`;
  const state =
    r.triage_state === "seen" || r.triage_state === "noise"
      ? html`<span class="chip none">${r.triage_state === "seen" ? "Seen" : "Noise"}</span> <span class="fine">${r.triaged_by ? `marked by ${r.triaged_by}` : ""}</span> ${mark("clear", "Back to the queue")}`
      : html`<span class="fine">${d.issues.length ? "An issue tracks it." : d.mute ? "Its signature is muted." : "It needs triage."}</span> ${mark("seen", "Mark seen")} ${mark("noise", "Mark noise")}`;
  const sig = r.signature;
  const mute = d.mute;
  const muteRow = !sig
    ? html`<p class="fine">No signature to mute.</p>`
    : mute
      ? html`<div class="link-item"><span class="chip none">Muted</span><span class="fine">by ${mute.muted_by}, ${fmtTime(mute.muted_at)} UTC: ${mute.reason}. ${mute.until ? `Ends ${fmtTime(mute.until)} UTC.` : ""}${mute.until_version ? `Ends when a report from ${mute.until_version} or later arrives.` : ""}</span>
          <form method="post" action="/signatures/mute" class="inline"><input type="hidden" name="action" value="unmute"><input type="hidden" name="signature" value="${sig}"><input type="hidden" name="back" value="${back}"><button class="button small" type="submit">Unmute</button></form></div>`
      : html`<form method="post" action="/signatures/mute" class="mute-form"><input type="hidden" name="action" value="mute"><input type="hidden" name="signature" value="${sig}"><input type="hidden" name="back" value="${back}">
          <label for="mute-reason">Mute this signature</label><input class="sel" id="mute-reason" name="reason" required maxlength="200" placeholder="Why (for example: demo CPU starvation)">
          <label class="sr" for="mute-days">Days</label><input class="sel narrow" id="mute-days" name="days" inputmode="numeric" pattern="[1-9][0-9]{0,2}" placeholder="Days">
          <span class="fine">or</span>
          <label class="sr" for="mute-version">Until version</label><input class="sel narrow" id="mute-version" name="until_version" placeholder="Until version">
          <button class="button small" type="submit">Mute</button>
          <span class="fine">Muted reports leave the triage queue, and ingest files no issue for them.</span></form>`;
  return html`<section class="panel s12" data-live="triage"><h2>Triage</h2><div class="links">
    <div class="link-item">${state}</div>
    ${muteRow}
  </div></section>`;
}

/**
 * A git command that starts a branch for an issue: `fix/<number>-<slug>`,
 * the slug from the title (lowercase ASCII words, at most 40 characters).
 *
 * @param n - Issue number.
 * @param title - Issue title.
 * @returns The command.
 */
export function branchCommand(n: number, title: string): string {
  const slug = title
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40)
    .replace(/-+$/, "");
  return `git switch -c fix/${n}${slug ? `-${slug}` : ""} origin/main`;
}

/**
 * The owner's close buttons for an open issue: as not planned, or as fixed
 * in a version (which sets its `fixed-in:` label).
 *
 * @param n - Issue number.
 * @returns The forms.
 */
function closeForms(n: number): SafeHtml {
  return html`<div class="owner-row close-row">
    <form method="post" action="/admin/close-issue" class="inline"><input type="hidden" name="issue" value="${n}"><input type="hidden" name="how" value="not_planned"><button class="button small" type="submit">Close as not planned</button></form>
    <form method="post" action="/admin/close-issue" class="inline"><input type="hidden" name="issue" value="${n}"><input type="hidden" name="how" value="fixed"><label class="sr" for="close-version">Fixed in version</label><input class="sel narrow" id="close-version" name="version" required placeholder="Version, like 0.4.2" pattern="v?[0-9]+\\.[0-9]+\\.[0-9]+(-[0-9A-Za-z.\\-]+)?"><button class="button small" type="submit">Close as fixed in</button></form>
  </div>`;
}

/**
 * The issues and fixes board.
 *
 * @param d - Query results assembled by routes.ts.
 * @returns The document.
 */
export function issuesPage(d: IssuesData): SafeHtml {
  const tab = (id: IssuesData["state"], label: string): SafeHtml =>
    html`<a href="/issues?state=${id}"${id === d.state ? raw(' aria-current="true"') : ""}>${label}</a>`;
  return layout({
    title: "Issues",
    member: d.member,
    nav: "issues",
    body: html`<div class="wrap">
      <div class="toolbar"><h1>Issues and fixes</h1><nav class="picker" aria-label="Issue state">${tab("open", "Open")}${tab("closed", "Closed")}${tab("all", "All")}</nav></div>
      <section class="panel" data-live="issues"><h2>Diagnostics issues <span class="note">${d.syncedAt ? `synced from GitHub ${fmtTime(d.syncedAt)} UTC` : "not synced from GitHub yet"}</span></h2>
        <div class="tbl stack" tabindex="0"><table><thead><tr><th>Issue</th><th>State</th><th class="r">Reports</th><th>Activity, 14d</th><th>First seen</th><th>Last seen</th><th>Fix</th><th class="r">After fix</th></tr></thead><tbody>${
          d.issues.length
            ? d.issues.map((i) => {
                const fix = d.afterFix.get(Number(i.number));
                const merged = i.prs.find((p) => p.state === "merged");
                const open = i.prs.find((p) => p.state === "open");
                const pr = merged ?? open;
                return html`<tr>
                <td class="issue-cell" data-label="Issue"><a href="/issues/${i.number}"><b>#${i.number}</b> ${i.title}</a>${issueKindChip(d.cfg, i)} ${externalLink(ghUrl(d.cfg, "issues", i.number), "GitHub", "quiet")}</td>
                <td data-label="State"><span class="chip ${i.state === "open" ? "open" : "closed"}">${i.state === "open" ? "Open" : "Closed"}</span></td>
                <td class="r num" data-label="Reports">${fmtInt(i.reports)}</td>
                <td data-label="Activity, 14d">${sparkline(dailySeries(d.now, 14, i.days), fix && fix.after > 0 ? "brick" : "teal")}</td>
                <td class="num" data-label="First seen">${i.first_seen ? html`${fmtDay(i.first_seen)} · <span class="mono">${i.first_version}</span>` : ""}</td>
                <td class="num" data-label="Last seen">${i.last_seen ? html`${fmtDay(i.last_seen)} · <span class="mono">${i.last_version}</span>` : ""}</td>
                <td data-label="Fix">${pr ? html`${externalLink(ghUrl(d.cfg, "pull", pr.pr_number), `PR #${pr.pr_number} ${pr.state}`, `chip ${pr.state}`)}` : html`<span class="fine">none linked</span>`}${fixNote(fix) ? html` <span class="fine">${fixNote(fix)}</span>` : ""}</td>
                <td class="r num" data-label="After fix">${!fix ? html`<span class="fine">no fix yet</span>` : fix.after > 0 ? html`<span class="chip crit" title="${afterFixText(fix)}">${fmtInt(fix.after)} ${fix.fixedIn ? "regressions" : "since merge"}</span>` : "0"}</td></tr>`;
              })
            : html`<tr><td colspan="8" class="empty">No diagnostics issues in this view.</td></tr>`
        }</tbody></table></div>
      </section></div>`,
  });
}

/**
 * One issue: its GitHub state and fix, the reports it tracks, the ledger
 * rows a member can correct (detach, move), reports that share a tracked
 * signature without an issue (attach, dismiss), a merge into another issue,
 * and for owners the changes GitHub has not seen with a button that starts
 * the ingest run.
 *
 * @param d - Query results assembled by routes.ts.
 * @returns The document.
 */
export function issuePage(d: IssueData): SafeHtml {
  const { detail: t, fix } = d;
  const i = t.issue;
  const n = Number(i.number);
  const back = `/issues/${n}`;
  const merged = t.prs.find((p) => p.state === "merged");
  const filed = t.links.filter((l) => l.source === "filed");
  const correlated = t.links.filter(
    (l) => l.source === "signature" || l.source === "triage" || l.source === "manual",
  );
  const excluded = t.links.filter((l) => l.source === "excluded");
  const breakdown = (list: Array<{ key: string; n: number }>): SafeHtml | SafeHtml[] =>
    list.length
      ? list.map(
          (v) =>
            html`<span class="chip none">${v.key || "unknown"} <b class="num">${fmtInt(v.n)}</b></span>`,
        )
      : html`<span class="fine">none</span>`;
  const row = (l: LedgerView, actions: SafeHtml): SafeHtml => html`<tr>
    <td class="num" data-label="Received (UTC)">${fmtTime(l.received_at)}</td>
    <td data-label="Report"><a class="mono" href="/reports/${l.report_id}">${String(l.report_id).slice(0, 8)}</a></td>
    <td class="mono" data-label="Version">${l.version}</td>
    <td data-label="Platform">${`${l.os} ${l.arch}`.trim()}</td>
    <td class="fine" data-label="How">${linkHow(l)}${l.source !== "excluded" && !l.tracked ? html` · <span class="chip crit" title="An older issue also lists this report, so it counts there">counts elsewhere</span>` : ""}</td>
    <td class="actions" data-label="Actions">${actions}</td></tr>`;
  const table = (rows: SafeHtml[], empty: string): SafeHtml =>
    html`<div class="tbl stack" tabindex="0"><table><thead><tr><th>Received (UTC)</th><th>Report</th><th>Version</th><th>Platform</th><th>How</th><th>Actions</th></tr></thead><tbody>${rows.length ? rows : html`<tr><td colspan="6" class="empty">${empty}</td></tr>`}</tbody></table></div>`;
  const moveForm = (l: { report_id: string }): SafeHtml | string =>
    d.openIssues.length
      ? linkForm({
          action: "move",
          issue: n,
          report: String(l.report_id),
          back,
          label: "Move",
          options: d.openIssues,
          pickerLabel: "Move to issue",
        })
      : "";
  const owner = d.member.role === "admin";
  return layout({
    title: `Issue #${n}`,
    member: d.member,
    nav: "issues",
    body: html`<div class="wrap">
      <div class="toolbar column"><span class="crumb"><a href="/issues">Issues</a> / #${n}</span>
        <h1>#${n} ${i.title}</h1>
        <span class="links-row"><span class="chip ${i.state === "open" ? "open" : "closed"}">${i.state === "open" ? "Open" : "Closed"}</span>${issueKindChip(d.cfg, i)} ${externalLink(ghUrl(d.cfg, "issues", n), "Open on GitHub")}
          <button type="button" class="button small copy-text" hidden data-copy-text="${branchCommand(n, String(i.title))}" title="Copies a git command that starts a branch for this issue">Copy branch command</button><span class="fine" role="status" data-copy-status></span></span>
        ${owner && i.state === "open" ? closeForms(n) : ""}</div>
      <div data-live="pending">${
        t.outdated || d.updateNote
          ? html`<div class="banner">${
              t.outdated
                ? html`The summary comment on GitHub is out of date${t.summarySentAt ? ` (last written ${fmtTime(t.summarySentAt)} UTC` : " (never written"}${t.pending > 0 ? `; ${plural(t.pending, "ledger change")} since)` : ")"}; the next ingest run rewrites it.
        ${owner ? html`<form method="post" action="/admin/update-issue" class="inline"><input type="hidden" name="issue" value="${n}"><input type="hidden" name="back" value="${back}"><button class="button small" type="submit">Update GitHub now</button></form>` : ""}`
                : ""
            }
        ${d.updateNote ? html` <span class="fine">${fmtTime(d.updateNote.at)} UTC: ${d.updateNote.text}</span>` : ""}</div>`
          : ""
      }</div>
      <div class="grid">
        <section class="panel s7" data-live="stats"><h2>Reports tracked</h2><dl class="meta">
          <div><dt>Reports</dt><dd class="num">${fmtInt(t.reports)}${t.installs ? html` <span class="fine">from ${plural(t.installs, "install")} that share usage</span>` : ""}</dd></div>
          <div><dt>First seen</dt><dd class="num">${t.first_seen ? `${fmtTime(t.first_seen)} UTC` : "no report yet"}</dd></div>
          <div><dt>Last seen</dt><dd class="num">${t.last_seen ? `${fmtTime(t.last_seen)} UTC` : ""}</dd></div>
          <div><dt>Last 14 days</dt><dd>${sparkline(dailySeries(d.now, 14, t.days), fix && fix.after > 0 ? "brick" : "teal")}</dd></div>
          <div><dt>Versions</dt><dd class="chips">${breakdown(t.versions)}</dd></div>
          <div><dt>Platforms</dt><dd class="chips">${breakdown(t.platforms)}</dd></div>
        </dl></section>
        <section class="panel s5"><h2>Fix</h2><div class="links">
          ${
            t.prs.length
              ? t.prs.map(
                  (pr) =>
                    html`<div class="link-item"><span class="chip ${pr.state}">${{ open: "Open", closed: "Closed", merged: "Merged" }[pr.state] ?? pr.state}</span>${externalLink(ghUrl(d.cfg, "pull", pr.pr_number), `#${pr.pr_number} ${pr.title}`)}</div>`,
                )
              : html`<p class="fine">No pull request references this issue.</p>`
          }
          ${fix && fixNote(fix) ? html`<div class="link-item"><span class="chip ${fix.fixedIn ? "merged" : "none"}">${fix.fixedIn ? "Fixed" : "Merged"}</span><span class="fine">${fixNote(fix)}</span></div>` : ""}
          ${fix && fix.after > 0 ? html`<div class="link-item"><span class="chip crit">${fix.fixedIn ? "Regressions" : "Seen after fix"}</span><span class="fine">${afterFixText(fix)}</span></div>` : ""}
          ${merged && i.state === "open" ? html`<p class="fine">The fix merged; the issue is still open on GitHub.</p>` : ""}
        </div></section>
        <section class="panel s12" data-live="links"><h2>Filed <span class="note">listed in the issue body when it was filed</span></h2>
          ${table(
            filed.map((l) =>
              row(
                l,
                html`${linkForm({ action: "detach", issue: n, report: String(l.report_id), back, label: "Detach", danger: true })} ${moveForm(l)}`,
              ),
            ),
            "The issue body lists no indexed report.",
          )}
          <h2>Correlated <span class="note">linked later by signature, triage or a member</span></h2>
          ${table(
            correlated.map((l) =>
              row(
                l,
                html`${linkForm({ action: "detach", issue: n, report: String(l.report_id), back, label: "Detach", danger: true })} ${moveForm(l)}`,
              ),
            ),
            "No report was linked after filing.",
          )}
          ${
            excluded.length
              ? html`<details><summary class="fine">${plural(excluded.length, "report")} detached from this issue (nothing links them to it again unless a member does)</summary>
            ${table(
              excluded.map((l) =>
                row(
                  l,
                  linkForm({
                    action: "attach",
                    issue: n,
                    report: String(l.report_id),
                    back,
                    label: "Attach again",
                  }),
                ),
              ),
              "",
            )}</details>`
              : ""
          }
          ${t.links.length >= DETAIL_LINKS_SHOWN ? html`<p class="fine">Only the newest ${fmtInt(DETAIL_LINKS_SHOWN)} ledger rows are shown.</p>` : ""}
        </section>
        <section class="panel s12" data-live="suggested"><h2>Suggested <span class="note">unlinked reports with a signature this issue tracks</span></h2>
          ${table(
            t.suggested.map((l) =>
              row(
                { ...l, source: "none", tracked: true },
                html`${linkForm({ action: "attach", issue: n, report: String(l.report_id), back, label: "Attach" })} ${linkForm({ action: "detach", issue: n, report: String(l.report_id), back, label: "Dismiss" })}`,
              ),
            ),
            "Every report with these signatures is linked to an issue.",
          )}
        </section>
        ${
          filed.length + correlated.length > 0 && d.openIssues.length
            ? html`<section class="panel s12"><h2>Merge</h2><div class="owner-row">${linkForm({ action: "merge", issue: n, back, label: "Merge into", danger: true, options: d.openIssues, pickerLabel: "Merge into issue" })}
              <span class="fine">Every report linked here is attached to the chosen issue and detached from this one; close this issue on GitHub as a duplicate yourself.</span></div></section>`
            : ""
        }
      </div></div>`,
  });
}

/** Day ranges the Demo page offers. */
export const DEMO_RANGES = [30, 90, 365] as const;

/** How demo runs ended, as chart series, bottom first. */
export const DEMO_SERIES = [
  { key: "visitor", label: "left", cls: "fill-teal" },
  { key: "idle", label: "idle", cls: "fill-ink" },
  { key: "time", label: "time limit", cls: "fill-amber" },
  { key: "failed", label: "failed", cls: "fill-brick" },
  { key: "other", label: "other", cls: "fill-muted" },
];

/** What the Demo page needs. */
export type DemoData = {
  /** Signed-in member. */
  member: Member;
  /** Current time, Unix ms. */
  now: number;
  /** Days shown, one of {@link DEMO_RANGES}. */
  days: number;
  /** Runs and live use. */
  stats: DemoStats;
};

/**
 * Minutes and seconds, or hours and minutes past an hour.
 *
 * @param seconds - A length in seconds.
 * @returns The length.
 */
function fmtLength(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  if (s >= 3600) return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
  if (s >= 60) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return `${s} s`;
}

/**
 * The hosted demo's runs: live use now, and runs and use per day.
 *
 * @param d - Query results assembled by routes.ts.
 * @returns The document.
 */
export function demoPage(d: DemoData): SafeHtml {
  const nowS = Math.floor(d.now / 1000);
  const today = Math.floor(nowS / 86_400);
  const byDay = new Map(d.stats.days.map((x) => [x.day, x]));
  const sum = (pick: (x: DemoStats["days"][number]) => number, from: number): number =>
    d.stats.days.filter((x) => x.day >= from).reduce((acc, x) => acc + pick(x), 0);
  const first = today - d.days + 1;
  const runs = sum((x) => x.runs, first);
  const timed = sum((x) => x.timed, first);
  const seconds = sum((x) => x.seconds, first);
  const startups = sum((x) => x.startups, first);
  const startupSum = sum((x) => x.startupSum, first);
  const missed = sum((x) => x.byReason.missed ?? 0, first);
  const todayRow = byDay.get(today);
  const label = (day: number): string => fmtDay(day * 86_400_000);
  const series = (day: number): Record<string, number> => {
    const r = byDay.get(day)?.byReason ?? {};
    const out: Record<string, number> = {};
    for (const [reason, n] of Object.entries(r)) {
      const key = DEMO_SERIES.some((s) => s.key === reason && s.key !== "other") ? reason : "other";
      out[key] = (out[key] ?? 0) + n;
    }
    return out;
  };
  const dayList: number[] = [];
  for (let day = first; day <= today; day++) dayList.push(day);
  const runBars = dayList.map((day) => ({ label: label(day), values: series(day) }));
  const hourBars = dayList.map((day) => ({
    label: label(day),
    values: { hours: Math.round(((byDay.get(day)?.seconds ?? 0) / 3600) * 10) / 10 },
  }));
  const recent = [...d.stats.days].filter((x) => x.day >= today - 13).reverse();
  const picker = html`<nav class="picker" aria-label="Time range">${DEMO_RANGES.map(
    (n) =>
      html`<a href="/demo?days=${n}"${n === d.days ? raw(' aria-current="true"') : ""}>${n} days</a>`,
  )}</nav>`;
  return layout({
    title: "Demo",
    member: d.member,
    nav: "demo",
    body: html`<div class="wrap">
      <div class="toolbar"><h1>Hosted demo</h1>${picker}</div>
      <div class="grid" data-live="demo">
        <section class="panel stat s2"><h2>Live now</h2><div class="v">${fmtInt(d.stats.live.length)}</div><div class="d">runs open at ${fmtTime(d.now)} UTC</div></section>
        <section class="panel stat s2"><h2>Runs today</h2><div class="v">${fmtInt(todayRow?.runs ?? 0)}</div><div class="d">${fmtLength(todayRow?.seconds ?? 0)} of use (UTC day)</div></section>
        <section class="panel stat s2"><h2>Runs, ${d.days} days</h2><div class="v">${fmtInt(runs)}</div>${sparkline(
          dayList.map((day) => byDay.get(day)?.runs ?? 0),
          "teal",
          120,
          28,
          true,
        )}</section>
        <section class="panel stat s2"><h2>Use, ${d.days} days</h2><div class="v small">${fmtLength(seconds)}</div><div class="d">in ${fmtInt(timed)} runs that stopped normally</div></section>
        <section class="panel stat s2"><h2>Average run</h2><div class="v small">${timed ? fmtLength(seconds / timed) : "none"}</div><div class="d">${fmtInt(missed)} runs had no stop and are left out</div></section>
        <section class="panel stat s2"><h2>Average startup</h2><div class="v small">${startups ? fmtLength(startupSum / startups) : "none"}</div><div class="d">from Start to the copy answering</div></section>

        <section class="panel s12"><h2>Runs per day, by how they ended <span class="legend">${DEMO_SERIES.map((s) => html`<span><i class="${s.cls}"></i>${s.label}</span>`)}</span></h2>
          ${stackedBars(runBars, DEMO_SERIES, "Stacked bars of demo runs per day by how they ended")}</section>
        <section class="panel s12"><h2>Hours of use per day</h2>
          ${stackedBars(hourBars, [{ key: "hours", cls: "fill-teal" }], "Bars of demo hours of use per day")}</section>

        <section class="panel s5"><h2>Live runs</h2><div class="tbl" tabindex="0"><table><thead><tr><th>Started (UTC)</th><th class="r">Running</th><th class="r">Startup</th><th>Version</th></tr></thead><tbody>${
          d.stats.live.length
            ? d.stats.live.map(
                (r) =>
                  html`<tr><td class="num">${fmtTime(r.started_at * 1000)}</td><td class="r num">${fmtLength(nowS - r.started_at)}</td><td class="r num">${r.startup_seconds === null ? "starting" : fmtLength(r.startup_seconds)}</td><td class="mono">${r.version || "unknown"}</td></tr>`,
              )
            : html`<tr><td colspan="4" class="empty">No run is open.</td></tr>`
        }</tbody></table></div></section>
        <section class="panel s7"><h2>Last 14 days</h2><div class="tbl" tabindex="0"><table><thead><tr><th>Day (UTC)</th><th class="r">Runs</th><th class="r">Use</th><th class="r">Average run</th><th class="r">Average startup</th><th class="r">Failed</th><th class="r">No stop</th></tr></thead><tbody>${
          recent.length
            ? recent.map(
                (x) =>
                  html`<tr><td class="num">${label(x.day)}</td><td class="r num">${fmtInt(x.runs)}</td><td class="r num">${fmtLength(x.seconds)}</td><td class="r num">${x.timed ? fmtLength(x.seconds / x.timed) : "none"}</td><td class="r num">${x.startups ? fmtLength(x.startupSum / x.startups) : "none"}</td><td class="r num">${fmtInt(x.byReason.failed ?? 0)}</td><td class="r num">${fmtInt(x.byReason.missed ?? 0)}</td></tr>`,
              )
            : html`<tr><td colspan="7" class="empty">No demo runs in the last 14 days.</td></tr>`
        }</tbody></table></div></section>
      </div></div>`,
  });
}

/** Day ranges the Visits page offers. */
export const VISIT_RANGES = [30, 90, 365] as const;

/** Most countries or languages listed; the rest are added up in one row. */
const MAX_VISIT_ROWS = 40;

/** How each site is named and drawn on the Visits page. */
const VISIT_SITE_LOOK: Record<VisitSite, { label: string; cls: string }> = {
  website: { label: "Website", cls: "fill-teal" },
  demo: { label: "Demo", cls: "fill-ink" },
  "sign-in": { label: "Sign-in relay", cls: "fill-amber" },
  reports: { label: "Report lookup", cls: "fill-muted" },
};

/** What the Visits page needs. */
export type VisitsData = {
  /** Signed-in member. */
  member: Member;
  /** Current time, Unix ms. */
  now: number;
  /** Days shown, one of {@link VISIT_RANGES}. */
  days: number;
  /** The totals. */
  stats: VisitStats;
};

/**
 * The English name of a counted country or language.
 *
 * @param kind - What the code is.
 * @param code - The stored code.
 * @returns The name, or the code when it has none.
 */
function visitName(kind: "region" | "language", code: string): string {
  if (code === (kind === "region" ? UNKNOWN_COUNTRY : UNKNOWN_LANGUAGE)) return "Unknown";
  if (kind === "region" && code === "T1") return "Tor network";
  try {
    return new Intl.DisplayNames(["en"], { type: kind }).of(code) ?? code;
  } catch {
    return code;
  }
}

/**
 * One table of the Visits page.
 *
 * @param kind - What the rows are.
 * @param rows - The rows, most visits first.
 * @returns The table.
 */
function visitTable(kind: "region" | "language", rows: readonly VisitRow[]): SafeHtml {
  const total = rows.reduce((acc, r) => acc + r.total, 0);
  const most = rows[0]?.total ?? 1;
  const rest = rows.slice(MAX_VISIT_ROWS);
  const restOf = (pick: (r: VisitRow) => number): number =>
    rest.reduce((acc, r) => acc + pick(r), 0);
  const share = (n: number): string => `${((n / Math.max(1, total)) * 100).toFixed(1)}%`;
  return html`<div class="tbl" tabindex="0"><table><thead><tr><th>${kind === "region" ? "Country" : "Language"}</th>${VISIT_SITES.map((s) => html`<th class="r">${VISIT_SITE_LOOK[s].label}</th>`)}<th class="r">All</th><th class="r">Share</th><th></th></tr></thead><tbody>${
    rows.length
      ? rows
          .slice(0, MAX_VISIT_ROWS)
          .map(
            (r) =>
              html`<tr><td>${visitName(kind, r.value)} <span class="mono">${r.value}</span></td>${VISIT_SITES.map((s) => html`<td class="r num">${fmtInt(r.sites[s])}</td>`)}<td class="r num">${fmtInt(r.total)}</td><td class="r num">${share(r.total)}</td><td class="bar-cell">${meter(r.total / most)}</td></tr>`,
          )
      : html`<tr><td colspan="${VISIT_SITES.length + 4}" class="empty">No visits counted in this range.</td></tr>`
  }${
    rest.length
      ? html`<tr><td>${fmtInt(rest.length)} more</td>${VISIT_SITES.map((s) => html`<td class="r num">${fmtInt(restOf((r) => r.sites[s]))}</td>`)}<td class="r num">${fmtInt(restOf((r) => r.total))}</td><td class="r num">${share(restOf((r) => r.total))}</td><td></td></tr>`
      : ""
  }</tbody></table></div>`;
}

/**
 * Visits to the public sites: per day, by language and by country.
 *
 * @param d - Query results assembled by routes.ts.
 * @returns The document.
 */
export function visitsPage(d: VisitsData): SafeHtml {
  const dayMs = 86_400_000;
  const list = Array.from({ length: d.days }, (_, i) => d.now - (d.days - 1 - i) * dayMs);
  const on = (ms: number): SiteCounts | undefined =>
    d.stats.days.get(new Date(ms).toISOString().slice(0, 10));
  const total = (site: VisitSite): number =>
    list.reduce((acc, ms) => acc + (on(ms)?.[site] ?? 0), 0);
  const capped = (site: VisitSite): number =>
    list.filter((ms) => (on(ms)?.[site] ?? 0) >= VISIT_DAILY_LIMITS[site]).length;
  const series = VISIT_SITES.map((key) => ({ key, ...VISIT_SITE_LOOK[key] }));
  const picker = html`<nav class="picker" aria-label="Time range">${VISIT_RANGES.map(
    (n) =>
      html`<a href="/visits?days=${n}"${n === d.days ? raw(' aria-current="true"') : ""}>${n} days</a>`,
  )}</nav>`;
  return layout({
    title: "Visits",
    member: d.member,
    nav: "visits",
    body: html`<div class="wrap">
      <div class="toolbar"><h1>Visits</h1>${picker}</div>
      <div class="grid">
        ${series.map((s) => {
          const days = capped(s.key);
          return html`<section class="panel stat s6"><h2>${s.label}, ${d.days} days</h2><div class="v">${fmtInt(total(s.key))}</div><div class="d">${
            days
              ? html`reached the daily limit of ${fmtInt(VISIT_DAILY_LIMITS[s.key])} on ${fmtInt(days)} ${days === 1 ? "day" : "days"}, so more came`
              : s.key === "demo"
                ? "demos started"
                : "arrivals from outside the site"
          }</div></section>`;
        })}
        <section class="panel s12"><h2>Visits per day <span class="legend">${series.map((s) => html`<span><i class="${s.cls}"></i>${s.label}</span>`)}</span></h2>
          ${stackedBars(
            list.map((ms) => ({ label: fmtDay(ms), values: { ...on(ms) } })),
            series,
            "Stacked bars of visits per day by site",
          )}</section>
        <section class="panel s12"><h2>By browser language</h2>${visitTable("language", d.stats.languages)}</section>
        <section class="panel s12"><h2>By country</h2>${visitTable("region", d.stats.countries)}</section>
      </div></div>`,
  });
}

/** What a sender's lookup shows (lookup.ts). */
export type LookupView = {
  /** The report's ID. */
  reportId: string;
  /** Its access code, canonical, for the delete form's hidden field. */
  code: string;
  /** When it arrived, Unix ms. */
  receivedAt: number;
  /** When its sender deleted the stored copy, Unix ms, or null. */
  deletedAt: number | null;
  /** The stored report, or null when deleted or unreadable. */
  stored: JsonObject | null;
  /** Issues tracking it, tracking issue first. */
  issues: { number: number; title: string; state: "open" | "closed"; url: string }[];
  /** The tracking issue's fix, or null. */
  fix: { prNumber: number | null; prUrl: string | null; fixedIn: string | null } | null;
};

/**
 * A public card page (lookup, deleted, errors): no dashboard header and no
 * script.
 *
 * @param title - Heading.
 * @param body - Content.
 * @param wide - Whether to use the full page width (a report) rather than a card.
 * @returns The document.
 */
function publicPage(title: string, body: SafeHtml, wide: boolean = false): SafeHtml {
  const brand = html`<div class="brand ink">${MARK}<span>Bookclerk</span> <small>Diagnostics</small></div>`;
  return layout({
    title,
    script: false,
    bodyClass: wide ? "" : "center",
    body: wide
      ? html`<div class="wrap"><div class="toolbar column">${brand}<h1>${title}</h1></div>${body}</div>`
      : html`<div class="card signin">${brand}<h1>${title}</h1>${body}</div>`,
  });
}

/**
 * The lookup form: a report ID and its access code.
 *
 * @param message - A notice above the form (a refusal), or null.
 * @param values - Values to fill back in after a refusal.
 * @returns The document.
 */
export function lookupFormPage(
  message: string | null = null,
  values: { reportId?: string } = {},
): SafeHtml {
  return publicPage(
    "Look up your report",
    html`<p>Bookclerk gives each problem report it sends an ID and an access code. Find both in Bookclerk under Settings, Problem reports, or in <code>diagnostics/reports.json</code> in Bookclerk's files folder. This command lists them too:</p>
      <pre class="command" aria-label="Command that lists your reports"><code>bookclerk diagnostics reports</code></pre>
      ${message ? html`<p class="banner" role="alert">${message}</p>` : ""}
      <form method="post" action="/lookup" class="lookup-form">
        <label for="report_id">Report ID</label>
        <input class="sel" id="report_id" name="report_id" required autocomplete="off" spellcheck="false" maxlength="64" placeholder="3f2a9c4e-7b1d-4e8a-9c0f-1a2b3c4d5e6f" value="${values.reportId ?? ""}">
        <label for="access_code">Access code</label>
        <input class="sel" id="access_code" name="access_code" required autocomplete="off" spellcheck="false" maxlength="64" placeholder="K7QM-3XRD-PW9T-H2CF">
        <button class="button" type="submit">Look up</button>
      </form>
      <p class="fine">Only the access code opens a report. The report ID alone, as it appears on GitHub, does not.</p>`,
  );
}

/**
 * A report as its sender sees it, with a form to delete the stored copy.
 *
 * @param v - The lookup's results.
 * @returns The document.
 */
export function lookupResultPage(v: LookupView): SafeHtml {
  const p = asObject(v.stored?.payload);
  const text = (value: unknown, max: number): string =>
    typeof value === "string" ? value.slice(0, max) : "";
  const log = eventLog(p.events);
  const platform = `${text(p.os, 32)} ${text(p.arch, 32)}`.trim();
  const fix = v.fix;
  const fixLine = fix
    ? html`<div class="link-item"><span class="chip ${fix.fixedIn ? "merged" : "none"}">${fix.fixedIn ? "Fixed" : "Fix merged"}</span><span class="fine">${fix.fixedIn ? `in Bookclerk ${fix.fixedIn}` : "not in a release yet"}${fix.prNumber !== null && fix.prUrl ? html`, by ${externalLink(fix.prUrl, `#${fix.prNumber}`)}` : ""}</span></div>`
    : "";
  return publicPage(
    `Report ${v.reportId.slice(0, 8)}`,
    html`<div class="grid">
      <section class="panel s8"><h2>Report</h2><dl class="meta">
        <div><dt>ID</dt><dd class="mono">${v.reportId}</dd></div>
        <div><dt>Received</dt><dd class="num">${fmtTime(v.receivedAt)} UTC</dd></div>
        ${v.stored ? html`<div><dt>Version</dt><dd class="mono">${text(p.version, 64)}</dd></div><div><dt>Platform</dt><dd>${platform}${text(p.distro, 64) ? `, ${text(p.distro, 64)}` : ""}</dd></div><div><dt>Trigger</dt><dd>${text(p.trigger, 32)}</dd></div>` : ""}
      </dl></section>
      <section class="panel s4"><h2>Tracked by</h2><div class="links">
        ${
          v.issues.length
            ? v.issues.map(
                (i) =>
                  html`<div class="link-item"><span class="chip ${i.state}">${i.state === "open" ? "Open" : "Closed"}</span>${externalLink(i.url, `#${i.number} ${i.title}`)}</div>`,
              )
            : html`<p class="fine">No issue lists this report yet. Reports are grouped into issues once a day, and some are judged noise.</p>`
        }
        ${fixLine}
      </div></section>
      ${v.deletedAt === null && v.stored ? unitsPanel(p) : ""}
      <section class="panel s12"><h2>Event log <span class="note">secrets were removed before the report left your computer</span></h2>
        ${
          v.deletedAt !== null
            ? html`<p class="banner">You deleted this report on ${fmtTime(v.deletedAt)} UTC. Its event log is gone; the issue links above stay.</p>`
            : v.stored
              ? html`<div class="log" tabindex="0" role="log" aria-label="Report events">${log.rows}</div>`
              : html`<p class="banner">The stored report could not be read just now. Try again in a minute.</p>`
        }
      </section>
      ${
        v.deletedAt === null
          ? html`<section class="panel s12"><h2>Delete this report</h2>
        <p>Deleting removes the stored report and its event log for good. The project keeps a one-line summary (version, system and type of error, without the log) and the link to its issue, so the problem still counts.</p>
        <form method="post" action="/lookup/delete" class="delete-form">
          <input type="hidden" name="report_id" value="${v.reportId}"><input type="hidden" name="access_code" value="${v.code}">
          <label><input type="checkbox" name="confirm" value="yes" required> I want to delete this report</label>
          <button class="button danger" type="submit">Delete report</button>
        </form></section>`
          : ""
      }
    </div>`,
    true,
  );
}

/**
 * The page after a deletion.
 *
 * @param reportId - The deleted report.
 * @returns The document.
 */
export function lookupDeletedPage(reportId: string): SafeHtml {
  return publicPage(
    "Report deleted",
    html`<p>The stored copy of report <span class="mono">${reportId}</span> and its event log are deleted. The issue it was filed under, if any, still lists its ID.</p><a class="button" href="/lookup">Look up another report</a>`,
  );
}

/**
 * A refusal or failure on the public lookup pages.
 *
 * @param title - Heading.
 * @param message - What happened.
 * @returns The document.
 */
export function lookupMessagePage(title: string, message: string): SafeHtml {
  return publicPage(
    title,
    html`<p>${message}</p><a class="button" href="/lookup">Back to lookup</a>`,
  );
}
