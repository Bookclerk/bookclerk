import { useCallback, useEffect, useRef, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  approveLibraryConsent,
  isApiError,
  listLibraryConsents,
  revokeLibraryConsent,
  type LibraryLinkView,
  type RemoteConsentState,
  type RemoteConsentView,
  type RemoteGrantView,
} from "@/lib/api";
import { ConsentScopes } from "@/components/ConsentScopes";
import {
  Actions,
  Fields,
  Group,
  PageMessages,
  PickField,
  Row,
  Tick,
} from "@/components/settings/rows";
import { JoinWizard } from "@/components/JoinWizard";
import { clerkErrorMessage, startClerkSignIn } from "@/lib/clerk";
import { seedScopes } from "@/lib/consentScopes";
import { bindingText, hostValueReasons } from "@/lib/hostGrants";
import {
  fetchBranchSharing,
  fetchJoinStatus,
  jobShareSummary,
  fingerprintGroups,
  joinErrorMessage,
  leaveLibrary,
  MAX_OFFERED_JOB_CAP,
  setBranchJobCap,
  setBranchSharing,
  setLinkKeepCopies,
  setMembersListing,
  type BranchWorkSettings,
} from "@/lib/join";
import { backoffDelay, useLiveRefresh } from "@/lib/live";
import { domainLabel } from "@/lib/networkGrant";
import { pluginLabel, pluginOrigin } from "@/lib/pluginNames";
import { cn } from "@/lib/utils";
import { useKeyChanged, useLoad } from "@/lib/hooks";

/** Poll interval while the live socket is down. */
const REFRESH_MS = 15_000;

const STATE_LABEL: Record<RemoteConsentState, string> = {
  consented: "Approved",
  awaiting_host_consent: "Awaiting approval",
  awaiting_host_reapproval: "Asks for more",
  invalid_grant: "Invalid request",
};

function StateBadge({ state }: { state: RemoteConsentState }) {
  return (
    <Badge
      className={cn(
        "normal-case tracking-normal",
        state === "consented"
          ? "bg-teal/10 text-ink/70"
          : state === "invalid_grant"
            ? "bg-brick/10 text-brick-text"
            : "bg-fold text-ink/80",
      )}
    >
      {STATE_LABEL[state] ?? state}
    </Badge>
  );
}

/** A library's name for the sharing settings: the host of its address. */
function libraryLabel(origin: string): string {
  try {
    return new URL(origin).host || origin;
  } catch {
    return origin;
  }
}

/**
 * What this server does for one library it is a branch of. Each change is
 * saved at once and sends only itself, so it never writes back values
 * another session has since changed.
 *
 * @param props - `onSaved` reads the libraries again.
 */
function LinkSettings({ link, onSaved }: { link: LibraryLinkView; onSaved: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const library = libraryLabel(link.owner_origin);
  const share = link.share_books ?? true;
  const include = link.include_branches ?? true;
  const workForMembers = link.work_for_members ?? false;
  const keepCopies = link.keep_copies ?? true;
  const cap = link.max_jobs ?? null;
  const caps = Array.from({ length: MAX_OFFERED_JOB_CAP + 1 }, (_, n) => n);
  if (cap !== null && !caps.includes(cap)) caps.push(cap);

  async function save(change: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await change();
      onSaved();
    } catch (err) {
      setError(joinErrorMessage(err, "Could not save."));
    } finally {
      setBusy(false);
    }
  }

  const saveSharing = (nextShare: boolean, nextInclude: boolean, work?: BranchWorkSettings) =>
    void save(() => setBranchSharing(link.library_id, nextShare, nextInclude, work));

  return (
    <>
      <Tick
        label="Keep copies on this computer"
        sub={
          keepCopies
            ? `Your books in ${library} are copied to this server's own storage.`
            : `Your books stay in ${library} only. This server still does its work and shows its books in Library.`
        }
        checked={keepCopies}
        disabled={busy}
        onChange={(next) => void save(() => setLinkKeepCopies(link, next))}
      />
      <Tick
        label={`Share this branch's books with ${library}`}
        sub="Book details and files, as its owner's. Never a store account or a patron of this server. Off, nothing new is sent, and what the library already has stays there."
        checked={share}
        disabled={busy}
        onChange={(next) => saveSharing(next, include)}
      />
      <Tick
        label="Pass on books from my own branches"
        sub="As this branch's. The library never learns about those branches."
        checked={include}
        disabled={busy || !share}
        onChange={(next) => saveSharing(share, next)}
      />
      <Tick
        label={`List my members' books to ${library}`}
        sub="When it asks about a title, it hears that this branch can supply it if one of your members has it. Your own books are always listed, and each member can keep theirs out in their account settings. Turning this off can take two days to reach the library."
        checked={link.list_members_books ?? true}
        disabled={busy}
        onChange={(next) => void save(() => setMembersListing(link, next))}
      />
      <Tick
        label={`Download for other members of ${library}`}
        sub="Where the library trusts this server to. Off, it downloads only the books of the person who joined it to the library."
        checked={workForMembers}
        disabled={busy}
        onChange={(next) =>
          saveSharing(share, include, {
            workForMembers: next,
            // Copies follow the work: turning it off turns them off too.
            ...(next ? {} : { keepMemberCopies: false }),
          })
        }
      />
      <Tick
        label="Keep copies of other members' books"
        sub="Books downloaded here for them also go to this server's own storage. Off, they go only to the library."
        checked={link.keep_member_copies ?? false}
        disabled={busy || !workForMembers}
        onChange={(next) => saveSharing(share, include, { keepMemberCopies: next })}
      />
      <Fields>
        <PickField
          label={`Work for ${library} on this computer`}
          value={cap === null ? "" : String(cap)}
          disabled={busy}
          onChange={(e) => {
            const next = e.target.value === "" ? null : Number(e.target.value);
            void save(() => setBranchJobCap(link.library_id, next));
          }}
        >
          <option value="">Equal share</option>
          {caps.map((n) => (
            <option key={n} value={String(n)}>
              {n === 0 ? "None" : n === 1 ? "Up to 1 job" : `Up to ${n} jobs`}
            </option>
          ))}
        </PickField>
      </Fields>
      <p className="max-w-[70ch] text-ink/70">
        {jobShareSummary(cap, link.job_share)}. This server&apos;s own work comes first; the
        libraries it is a branch of share the rest equally.
      </p>
      {error ? <PageMessages error={error} /> : null}
    </>
  );
}

/**
 * One library this server is or was a branch of.
 *
 * @param props - `canLeave` is the operator's: an Owner sees only what is
 *   shared.
 */
function LibraryRow({
  link,
  onLeft,
  canLeave,
}: {
  link: LibraryLinkView;
  onLeft: () => void;
  canLeave: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const active = link.state === "active";

  async function onLeave() {
    if (
      !window.confirm(
        `Leave ${link.owner_origin}? This server stops running its work, its branch keys are deleted, and the library is told. Joining again needs a new sign-in or invite.`,
      )
    ) {
      return;
    }
    setBusy(true);
    setNote(null);
    try {
      const left = await leaveLibrary(link.library_id);
      setNote(
        left.owner_notified
          ? null
          : "Left. The library could not be told; remove this branch there.",
      );
      onLeft();
    } catch (err) {
      setNote(joinErrorMessage(err, "Could not leave the library."));
    } finally {
      setBusy(false);
    }
  }

  // The card replaces the branch: the library signs you in, hands over a
  // card, and then this server leaves it as a branch.
  async function onUseCard() {
    if (
      !window.confirm(
        `Keep only a library card for ${link.owner_origin}? You sign in with your account there; once the library hands over the card, this server leaves it as a branch: it stops running its work, its branch keys are deleted, and your books there show through the card.`,
      )
    ) {
      return;
    }
    setBusy(true);
    setNote(null);
    try {
      const started = await startClerkSignIn({ from_branch: link.library_id, clerk_name: "" });
      // The library sends the browser back to this server's /clerk/callback.
      window.location.assign(started.authorize_url);
    } catch (err) {
      setNote(
        isApiError(err) && err.code === "not_found"
          ? "This server is no longer a branch of that library, so there is no branch to swap for a card. Sign in with a library card from its address instead."
          : clerkErrorMessage(err, "Could not start the sign-in."),
      );
      setBusy(false);
    }
  }

  return (
    <Row
      label={libraryLabel(link.owner_origin)}
      value={active ? "Live" : link.state === "left" ? "Left" : "Removed by the library"}
    >
      {active ? <LinkSettings link={link} onSaved={onLeft} /> : null}
      <p className="text-ink/70 [overflow-wrap:anywhere]">
        Joined {new Date(link.enrolled_at).toLocaleString()} from {link.owner_origin}
        {link.pinned ? ", with its own certificate pinned" : ""}. The library is{" "}
        <span className="font-mono text-[0.9375rem]">{link.library_id}</span> and knows this server
        as <span className="font-mono text-[0.9375rem]">{link.node_id}</span>.
        {link.library_key ? (
          <>
            {" "}
            Its key is{" "}
            <span className="font-mono text-[0.9375rem]">
              {fingerprintGroups(link.library_key).join(" ")}
            </span>
            .
          </>
        ) : null}
      </p>
      {active && canLeave ? (
        <Actions>
          <Button type="button" variant="ghost" disabled={busy} onClick={() => void onUseCard()}>
            Use a library card instead
          </Button>
          <Button type="button" variant="danger" disabled={busy} onClick={() => void onLeave()}>
            Leave this library
          </Button>
        </Actions>
      ) : null}
      {note ? (
        <p className="font-semibold text-brick-text" role="status">
          {note}
        </p>
      ) : null}
    </Row>
  );
}

/** Read-only lines of a grant that cannot be narrowed here. */
function GrantFacts({ grant }: { grant: RemoteGrantView }) {
  const facts: string[] = [];
  if (grant.tcp?.length) {
    facts.push(`TCP: ${grant.tcp.map((t) => `${t.host}:${t.ports.join(",")}`).join(", ")}`);
  }
  if (grant.addressCidrs?.length) facts.push(`Addresses: ${grant.addressCidrs.join(", ")}`);
  if (grant.allowUndeclaredPublicRedirects) {
    facts.push("Redirects: may follow redirects to public hosts it did not declare");
  }
  if (grant.ownUserAgentHosts?.length) {
    const reason = grant.ownUserAgentReason ? ` (${grant.ownUserAgentReason})` : "";
    facts.push(
      `Asks to send its own User-Agent instead of Bookclerk's to: ${grant.ownUserAgentHosts.join(", ")}${reason}`,
    );
  }
  if (grant.jobs?.length) facts.push(`Jobs: ${grant.jobs.join(", ")}`);
  if (grant.entrypoints?.length) facts.push(`Entrypoints: ${grant.entrypoints.join(", ")}`);
  if (grant.compatibilityFlags?.length) {
    facts.push(`Compatibility flags: ${grant.compatibilityFlags.join(", ")}`);
  }
  if (grant.memoryMib) facts.push(`Memory: ${grant.memoryMib} MiB`);
  if (grant.cpuRatePercent) facts.push(`CPU: ${grant.cpuRatePercent}%`);
  if (grant.cpuMs) facts.push(`CPU time: ${grant.cpuMs} ms per call`);
  if (grant.subrequests) facts.push(`Subrequests: ${grant.subrequests} per call`);
  if (grant.extraProcesses) facts.push(`Extra processes: ${grant.extraProcesses}`);
  if (grant.diskMib) facts.push(`Disk: ${grant.diskMib} MiB`);
  return (
    <div className="space-y-1 text-xs text-ink/70">
      {facts.length > 0 ? (
        <ul className="space-y-0.5">
          {facts.map((fact) => (
            <li key={fact}>{fact}</li>
          ))}
        </ul>
      ) : null}
      {/* Everything Approve grants, so nothing it widens goes unseen. */}
      <details>
        <summary className="cursor-pointer">Full request</summary>
        <pre className="mt-1 max-h-64 overflow-auto whitespace-pre-wrap break-all font-mono text-[11px]">
          {JSON.stringify(grant, null, 2)}
        </pre>
      </details>
    </div>
  );
}

function ConsentRow({
  row,
  onChanged,
  onSessionExpired,
}: {
  row: RemoteConsentView;
  onChanged: () => Promise<void>;
  onSessionExpired: () => void;
}) {
  const requested = row.requested_grant ?? {};
  const domains = requested.domains ?? [];
  const bindings = requested.bindings ?? [];
  const ownAgentHosts = requested.ownUserAgentHosts ?? [];
  const scopeRows = row.requested_scopes ?? [];
  const networked = Boolean(requested.networkMode && requested.networkMode !== "deny");
  const [deniedDomains, setDeniedDomains] = useState<Set<string>>(new Set());
  const [deniedBindings, setDeniedBindings] = useState<Set<string>>(new Set());
  const [deniedOwnAgents, setDeniedOwnAgents] = useState<Set<string>>(new Set());
  const [denyNetwork, setDenyNetwork] = useState(false);
  const [scopes, setScopes] = useState<string[]>(() =>
    seedScopes(scopeRows, row.grant ?? undefined),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // A new request (another version or archive, or more asked for) starts
  // unnarrowed, except for scopes denied before.
  const requestKey = `${row.request_digest}|${JSON.stringify(requested)}`;
  const requestChanged = useKeyChanged(requestKey);
  if (requestChanged) {
    setDeniedDomains(new Set());
    setDeniedBindings(new Set());
    setDeniedOwnAgents(new Set());
    setDenyNetwork(false);
    setScopes(seedScopes(scopeRows, row.grant ?? undefined));
    setError(null);
  }

  function toggle(set: Set<string>, value: string, on: boolean): Set<string> {
    const next = new Set(set);
    if (on) next.add(value);
    else next.delete(value);
    return next;
  }

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await action();
      await onChanged();
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        onSessionExpired();
        return;
      }
      // 409 carries the refusal's reason (the request changed, a domain not asked for).
      setError(err instanceof Error ? err.message : "Request failed");
    } finally {
      setBusy(false);
    }
  }

  const approved = row.grant != null;
  const name = requested.pluginId ?? pluginLabel(row.plugin_key);
  const origin = pluginOrigin(row.plugin_key);
  return (
    <li className="space-y-3 py-4">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-semibold text-ink">{name}</span>
        <span className="font-mono text-[11px] text-ink/70">{row.requested_version}</span>
        <StateBadge state={row.state} />
        {origin ? <span className="break-words text-xs text-ink/70">{origin}</span> : null}
      </div>
      <p className="text-xs text-ink/70">
        From library <span className="font-mono">{row.library_id}</span>
        {approved && row.approved_version
          ? ` · approved ${row.approved_version}${row.approved_by ? ` by ${row.approved_by}` : ""}`
          : ""}
      </p>
      {row.requested_artifact ? (
        <p className="break-all text-xs text-ink/70">
          Archive <span className="font-mono">{row.requested_artifact.url}</span> · sha256{" "}
          <span className="font-mono">{row.requested_artifact.archive_sha256}</span>
        </p>
      ) : null}

      {row.pending && row.pending.length > 1 ? (
        <div
          role="note"
          className="rounded-md border border-brick/30 bg-brick/5 px-3 py-2 text-xs text-ink/75"
        >
          <p className="font-semibold text-ink">Changed since your approval</p>
          <ul className="mt-1 list-disc space-y-0.5 pl-4">
            {row.pending.slice(1).map((line) => (
              <li key={line} className="break-words">
                {line.trim()}
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {row.state !== "consented" ? (
        <div className="grid gap-3 sm:grid-cols-2">
          <fieldset className="space-y-1" disabled={busy}>
            <legend className="text-xs font-medium text-ink/70">
              Network ({requested.networkMode ?? "deny"})
            </legend>
            {networked ? (
              <label className="flex items-center gap-2 text-sm">
                <input
                  type="checkbox"
                  checked={denyNetwork}
                  onChange={(e) => setDenyNetwork(e.target.checked)}
                />
                Deny all network access
              </label>
            ) : null}
            {domains.length === 0 ? (
              <p className="text-xs text-ink/70">No domains requested.</p>
            ) : (
              domains.map((domain) => (
                <label key={domain} className="flex items-center gap-2 text-sm">
                  <input
                    type="checkbox"
                    disabled={denyNetwork}
                    checked={denyNetwork || deniedDomains.has(domain)}
                    onChange={(e) =>
                      setDeniedDomains((set) => toggle(set, domain, e.target.checked))
                    }
                  />
                  <span className="text-ink/70">Deny</span>
                  <span className="font-mono text-[12px]">{domainLabel(domain)}</span>
                </label>
              ))
            )}
          </fieldset>
          <fieldset className="space-y-1" disabled={busy}>
            <legend className="text-xs font-medium text-ink/70">Bindings</legend>
            {bindings.length === 0 ? (
              <p className="text-xs text-ink/70">No bindings requested.</p>
            ) : (
              bindings.map((binding) => {
                const shown = bindingText(binding, requested.pluginId, requested.metricsBlobs);
                return (
                  <label key={binding} className="flex items-center gap-2 text-sm">
                    <input
                      type="checkbox"
                      checked={deniedBindings.has(binding)}
                      onChange={(e) =>
                        setDeniedBindings((set) => toggle(set, binding, e.target.checked))
                      }
                    />
                    <span className="text-ink/70">Deny</span>
                    <span className={shown.mono ? "font-mono text-[12px]" : undefined}>
                      {shown.text}
                    </span>
                  </label>
                );
              })
            )}
            {hostValueReasons(bindings, requested).map((line) => (
              <p key={line} className="text-xs text-ink/70">
                Plugin&apos;s reason. {line}
              </p>
            ))}
          </fieldset>
          {ownAgentHosts.length > 0 ? (
            <fieldset className="space-y-1" disabled={busy}>
              <legend className="text-xs font-medium text-ink/70">
                Own User-Agent instead of Bookclerk&apos;s
              </legend>
              {ownAgentHosts.map((host) => (
                <label key={host} className="flex items-center gap-2 text-sm">
                  <input
                    type="checkbox"
                    disabled={denyNetwork}
                    checked={denyNetwork || deniedOwnAgents.has(host)}
                    onChange={(e) =>
                      setDeniedOwnAgents((set) => toggle(set, host, e.target.checked))
                    }
                  />
                  <span className="text-ink/70">Deny</span>
                  <span className="font-mono text-[12px]">{host}</span>
                </label>
              ))}
            </fieldset>
          ) : null}
          {scopeRows.length > 0 ? (
            <fieldset className="space-y-1 sm:col-span-2" disabled={busy}>
              <legend className="text-xs font-medium text-ink/70">What it learns and sends</legend>
              <ConsentScopes
                pluginName={name}
                scopes={scopeRows}
                selected={scopes}
                disabled={busy}
                onChange={setScopes}
              />
            </fieldset>
          ) : null}
        </div>
      ) : null}
      <GrantFacts grant={requested} />
      {approved && row.grant ? (
        <p className="text-xs text-ink/70">
          Granted now: network {row.grant.networkMode ?? "deny"}
          {row.grant.domains?.length ? ` (${row.grant.domains.map(domainLabel).join(", ")})` : ""};
          bindings {row.grant.bindings?.length ? row.grant.bindings.join(", ") : "none"}
          {row.grant.ownUserAgentHosts?.length
            ? `; own User-Agent on ${row.grant.ownUserAgentHosts.join(", ")}`
            : ""}
          {row.grant.scopes?.length ? `; scopes ${row.grant.scopes.join(", ")}` : ""}
        </p>
      ) : null}

      {error ? (
        <p className="text-sm font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2">
        {row.state !== "consented" ? (
          <Button
            type="button"
            variant="secondary"
            disabled={busy || row.state === "invalid_grant"}
            onClick={() =>
              void run(() =>
                approveLibraryConsent({
                  library_id: row.library_id,
                  plugin_key: row.plugin_key,
                  request_digest: row.request_digest,
                  deny_domains: denyNetwork ? [] : [...deniedDomains],
                  deny_bindings: [...deniedBindings],
                  deny_own_user_agent_hosts: denyNetwork ? [] : [...deniedOwnAgents],
                  deny_network: denyNetwork,
                  deny_scopes: scopeRows
                    .filter((scope) => !scopes.includes(scope.scope))
                    .map((scope) => scope.scope),
                }),
              )
            }
          >
            {row.state === "awaiting_host_reapproval"
              ? `Approve ${row.requested_version}`
              : "Approve"}
          </Button>
        ) : null}
        {approved ? (
          <Button
            type="button"
            variant="danger"
            disabled={busy}
            onClick={() => void run(() => revokeLibraryConsent(row.library_id, row.plugin_key))}
          >
            Revoke
          </Button>
        ) : null}
      </div>
    </li>
  );
}

/** Props for {@link LibraryConsentsPanel}. */
export interface LibraryConsentsPanelProps {
  /** Called on a 401 so the page can sign out. */
  onSessionExpired: () => void;
  /**
   * An Owner (not the operator): only the libraries joined and their two
   * sharing settings; joining, leaving and plugin requests stay the
   * operator's.
   */
  sharingOnly?: boolean;
}

/**
 * Settings → Branches: this install as a branch of libraries (owner
 * libraries). It lists the libraries joined, with Leave library, offers
 * Join a library (the sign-in wizard, or a pasted branch invite), and shows
 * each library plugin's request to run here. The operator approves a
 * request (optionally without some domains, bindings, or the network) or
 * revokes it. An Owner sees only the libraries and their sharing settings.
 *
 * @param props - See {@link LibraryConsentsPanelProps}.
 * @returns The panel.
 */
export function LibraryConsentsPanel({
  onSessionExpired,
  sharingOnly = false,
}: LibraryConsentsPanelProps) {
  const [libraries, setLibraries] = useState<LibraryLinkView[] | null>(null);
  const [consents, setConsents] = useState<RemoteConsentView[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [joining, setJoining] = useState(false);
  const [joinedTo, setJoinedTo] = useState<string | null>(null);
  const [defaultBranchName, setDefaultBranchName] = useState<string | undefined>();

  useEffect(() => {
    if (!joining) return;
    void fetchJoinStatus()
      .then((status) => setDefaultBranchName(status.default_branch_name))
      .catch(() => {
        /* the wizard works without a suggested name */
      });
  }, [joining]);
  // Failed loads in a row; drives the retry below.
  const [failures, setFailures] = useState(0);
  const expired = useRef(onSessionExpired);
  useEffect(() => {
    expired.current = onSessionExpired;
  }, [onSessionExpired]);

  const refresh = useCallback(async () => {
    try {
      if (sharingOnly) {
        const body = await fetchBranchSharing();
        setLibraries(body.libraries);
        setConsents([]);
      } else {
        const body = await listLibraryConsents();
        setLibraries(body.libraries);
        setConsents(body.consents);
      }
      setLoadError(null);
      setFailures(0);
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        expired.current();
        return;
      }
      setLoadError(err instanceof Error ? err.message : "Failed to load libraries");
      setFailures((n) => n + 1);
    }
  }, [sharingOnly]);

  useLoad(refresh);
  // Consents, and the links themselves (a join, leave or revoke).
  // A slow poll while the socket is up too: a change stamped by an owner
  // node whose clock runs behind does not move the revision the socket
  // compares.
  useLiveRefresh(["consents", "libraries"], refresh, {
    pollMs: REFRESH_MS,
    openPollMs: 60_000,
  });
  // With the socket open nothing polls, so a failed load would sit on its
  // error until the next consent or library change: retry it with backoff.
  useEffect(() => {
    if (failures === 0) return;
    const timer = setTimeout(() => void refresh(), backoffDelay(failures - 1, Math.random()));
    return () => clearTimeout(timer);
  }, [failures, refresh]);

  const pending = consents.filter((row) => row.state !== "consented");
  const approved = consents.filter((row) => row.state === "consented");

  /**
   * A card of requests.
   *
   * @param title - The card's name.
   * @param rows - The requests on it.
   */
  function requests(title: string, rows: RemoteConsentView[]) {
    return rows.length === 0 ? null : (
      <Group title={title} sub="What the plugins of the libraries above may do on this computer.">
        <ul className="divide-y divide-ink/10">
          {rows.map((row) => (
            <ConsentRow
              key={`${row.library_id}|${row.plugin_key}`}
              row={row}
              onChanged={refresh}
              onSessionExpired={onSessionExpired}
            />
          ))}
        </ul>
      </Group>
    );
  }

  return (
    <>
      <Group
        title="Libraries this is a branch of"
        sub={
          sharingOnly
            ? "What this server shares with each. The operator joins and leaves libraries and allows their plugins."
            : "A library's plugin runs here only after you allow what it asks for. Taking that back stops its jobs here and hands them back to the library."
        }
      >
        {libraries === null ? (
          loadError ? null : (
            <Row label="Loading…" />
          )
        ) : libraries.length === 0 ? (
          <Row label="None" sub="This server is not a branch of any library." />
        ) : (
          libraries.map((link) => (
            <LibraryRow
              key={link.library_id}
              link={link}
              onLeft={() => void refresh()}
              canLeave={!sharingOnly}
            />
          ))
        )}
        {sharingOnly ? null : joining ? (
          <div className="space-y-3 py-4">
            <h3 className="font-semibold text-ink">Join a library</h3>
            <JoinWizard
              defaultBranchName={defaultBranchName}
              onJoined={(origin) => {
                setJoining(false);
                setJoinedTo(origin);
                void refresh();
              }}
              onCancel={() => setJoining(false)}
            />
          </div>
        ) : (
          <Row
            label="Join a library"
            sub="This server becomes one of its branches"
            action={
              <Button type="button" variant="secondary" onClick={() => setJoining(true)}>
                Join
              </Button>
            }
          />
        )}
      </Group>
      {loadError || joinedTo ? (
        <PageMessages
          error={loadError}
          notice={joinedTo ? `Connected to ${joinedTo}. Its plugin requests appear below.` : null}
        />
      ) : null}
      {requests(`Waiting for you (${pending.length})`, pending)}
      {requests("Allowed plugins of those libraries", approved)}
    </>
  );
}
