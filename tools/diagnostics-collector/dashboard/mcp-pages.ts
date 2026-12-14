/**
 * The MCP server's two dashboard pages (docs/adr/diagnostics-mcp.md): the
 * consent page an agent's sign-in opens, and Connected agents, where a
 * member sees and revokes the clients they approved.
 */

import { fmtTime, html, type SafeHtml } from "./html.ts";
import { layout } from "./pages.ts";
import type { Member } from "./session.ts";

/** What the consent page shows. */
export type ConsentData = {
  /** The signed-in member. */
  member: Member;
  /** The transaction handle the form posts back. */
  handle: string;
  /** The client's name from its metadata document (client text, shown escaped). */
  clientName: string;
  /** The host of the client's id URL. */
  clientDomain: string;
  /** The host the browser returns to. */
  redirectHost: string;
  /** Whether that host is this computer. */
  redirectIsLoopback: boolean;
  /** Whether the member may grant sealed report access. */
  maintainer: boolean;
  /** Whether the client asked for sealed report access. */
  sealedRequested: boolean;
  /** `owner/repo`. */
  repository: string;
};

/**
 * The consent page.
 *
 * @param d - What to show.
 * @returns The document.
 */
export function consentPage(d: ConsentData): SafeHtml {
  return layout({
    title: "Connect an agent",
    member: d.member,
    script: false,
    body: html`<div class="wrap">
      <section class="panel">
        <h1>Connect ${d.clientDomain} to Bookclerk Diagnostics?</h1>
        <p>An agent that calls itself <b>${d.clientName}</b>, published at <b class="mono">${d.clientDomain}</b>,
          asks to read diagnostics as <b>${d.member.login}</b>. After you allow it, the browser returns to
          <b class="mono">${d.redirectHost}</b>${d.redirectIsLoopback ? " (this computer)" : ""}.</p>
        <p>It will be able to:</p>
        <ul>
          <li>list and read diagnostics reports, their issue links and the reports an issue tracks;</li>
          ${
            d.maintainer
              ? html`<li><label><input type="checkbox" name="sealed" form="consent">
                  also read sealed CI reports, while you hold the maintain or admin role on ${d.repository}</label>
                  <p class="notice">${d.sealedRequested ? "The agent asks for this. " : ""}Leave it unticked unless
                  you mean to share them: sealed reports hold fuzz crashes, triage output and unpublished OSV
                  findings, and the agent and the provider of the model it runs on will receive what it reads.
                  Allowing with the box unticked grants ordinary access only.</p></li>`
              : ""
          }
        </ul>
        <p class="notice">Access is read only. Each token lasts an hour and the connection ends after 90 days unused
          or when you revoke it on <a href="/agents">Connected agents</a>. Report text comes from anonymous
          submissions: the agent receives it marked as untrusted data, but only allow agents you trust not to
          act on it.</p>
        <form method="post" action="/oauth/consent" id="consent" class="inline">
          <input type="hidden" name="handle" value="${d.handle}">
          <button class="button" type="submit" name="decision" value="approve">Allow</button>
          <button class="button outline" type="submit" name="decision" value="deny">Deny</button>
        </form>
      </section></div>`,
  });
}

/** One approved client on Connected agents. */
export type AgentRow = {
  /** Approval id (32 hex), posted back to revoke it. */
  approvalId: string;
  /** Host of the client id URL. */
  clientDomain: string;
  /** Scopes granted. */
  scope: string[];
  /** When approved, Unix ms. */
  createdAt: number;
  /** When the connection ends, Unix ms, or null. */
  expiresAt: number | null;
  /** When the client last called, Unix ms, or null. */
  lastUsedAt: number | null;
};

/**
 * Connected agents.
 *
 * @param member - The signed-in member.
 * @param rows - Their grants.
 * @returns The document.
 */
export function agentsPage(member: Member, rows: AgentRow[]): SafeHtml {
  return layout({
    title: "Connected agents",
    member,
    body: html`<div class="wrap">
      <div class="toolbar"><h1>Connected agents</h1></div>
      <section class="panel"><h2>Agents that can read diagnostics as you <span class="note">read only; revoking ends every token at once</span></h2>
        <div class="tbl stack" tabindex="0"><table><thead><tr><th>Agent</th><th>Access</th><th>Connected</th><th>Last used</th><th>Ends</th><th></th></tr></thead><tbody>${
          rows.length
            ? rows.map(
                (r) => html`<tr>
                <td class="mono" data-label="Agent">${r.clientDomain}</td>
                <td data-label="Access">${r.scope.includes("sealed:read") ? "Reports and sealed CI reports" : "Reports"}</td>
                <td class="num" data-label="Connected">${fmtTime(r.createdAt)} UTC</td>
                <td class="num" data-label="Last used">${r.lastUsedAt === null ? "never" : html`${fmtTime(r.lastUsedAt)} UTC`}</td>
                <td class="num" data-label="Ends">${r.expiresAt === null ? "" : html`${fmtTime(r.expiresAt)} UTC`}</td>
                <td><form method="post" action="/agents/revoke" class="inline"><input type="hidden" name="approval" value="${r.approvalId}"><button class="button small danger" type="submit">Revoke</button></form></td></tr>`,
              )
            : html`<tr><td colspan="6" class="empty">No agent is connected. Point an MCP client at this site's /mcp address to connect one.</td></tr>`
        }</tbody></table></div>
      </section></div>`,
  });
}
