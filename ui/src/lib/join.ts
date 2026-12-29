/**
 * Join a library: the SPA side of the branch flow (H-4).
 *
 * The UI calls a host a **branch** and a library a **library**; the
 * API keeps the code names (`libraries`, `nodes`, `host`).
 *
 * - On the joining install, the operator's wizard calls its own daemon
 *   (`/api/config/join/*`), which reads the library, keeps the PKCE
 *   verifier and node keys server-side, and answers an authorize URL. The
 *   SPA only relays the `code` and `state` the library sends back.
 * - On the library, the consent page (`/join/approve`) asks the signed-in
 *   user "Let <branch> join <library> as yours?".
 * - Branch invites are minted in Settings → All patrons (a patron's page) and shown once; they are
 *   never kept in any persisted state.
 * - Branches of branches: a branch shares its books with its library (two
 *   settings per library in Settings → Branches, which the operator or an
 *   Owner of the branch may change); the library shows them
 *   read-only per branch in Settings → Branches, with a bulk remove for
 *   titles from a branch that stopped sharing or left.
 * - An Owner of the library may instead let an **empty** install join as a
 *   **shared branch** (code name: a shared node): it shares the library's database
 *   and keys and replaces whatever the install held. The choice is made on
 *   the consent page, needs a fresh second factor, and is bound to the
 *   code; the keys travel daemon to daemon, sealed to the joining node,
 *   never through this SPA.
 */

import { ApiError, type ConfigNodeView, type WorkSort } from "@/lib/api";
import type { ClerkCardView } from "@/lib/clerk";
import { assertPasskey } from "@/lib/webauthn";

/** What a library says about itself, read by this install's daemon. */
export interface LibraryInfoView {
  /** The library's parent library id: stable, and what a branch link is keyed by. */
  library_id: string;
  /** The library's public host name, from its origin (at most 253 bytes). */
  library_name: string;
  /** The library's canonical origin (`https://library.example`). */
  origin: string;
  /** Node API transport (`loopback`, `proxy`, `acme`, `self_signed`). */
  transport: string;
  /** "Let new branches join" on the library. */
  enrollment: boolean;
  /** SPKI fingerprint to confirm (self-signed libraries only). */
  fingerprint: string | null;
  /** True when the join must confirm `fingerprint` before it can start (self-signed transport). */
  needs_fingerprint: boolean;
  /**
   * The library's own identity key (base64url, 43 characters). This install
   * keeps it and accepts only answers the key signed.
   */
  library_key: string;
}

/** A library this install is a branch of (no key material). */
export interface BranchLinkView {
  /** The library's parent library id. */
  library_id: string;
  /** The library's canonical origin this install dials. */
  owner_origin: string;
  /** The node id the library minted for this install when it joined. */
  node_id: string;
  /** True when this install pins the library's certificate (SPKI) instead of trusting public CAs. */
  pinned: boolean;
  /** `active`, `revoked` (by the library), or `left`. */
  state: string;
  /** When this install joined (RFC 3339, UTC). */
  enrolled_at: string;
  /** Whether this daemon's client for it is running. */
  running?: boolean;
  /** "Share this branch's books with <library>" (on by default). */
  share_books?: boolean;
  /** "Include books from my own branches" (on by default). */
  include_branches?: boolean;
  /** "List my members' books" when the library asks (on by default). */
  list_members_books?: boolean;
  /** "Download for other members of <library>" (off by default): take the library's work for its other members too. */
  work_for_members?: boolean;
  /** "Keep copies of other members' books" (off by default): also write their books to this server's own outputs. */
  keep_member_copies?: boolean;
  /**
   * "Keep copies on this computer" (on by default): take the library's
   * copies of this server's person's books into its own storage. The
   * branch takes the library's work and shows its books either way.
   */
  keep_copies?: boolean;
  /** The most jobs this server runs for the library at once; `null` is an equal share of the machine. */
  max_jobs?: number | null;
  /** Jobs the library may have running here now (its share of the machine); absent while its link is not running. */
  job_share?: number;
}

/** `GET /api/config/join`. */
export interface JoinStatus {
  /** No Owner, no Administrator, and no library joined yet. */
  fresh: boolean;
  /** True when this install has an Owner or an Administrator. */
  has_owner: boolean;
  /** The branch name the join form suggests (this machine's name). */
  default_branch_name: string;
  /** Every library this install has joined, current or past. */
  links: BranchLinkView[];
  /** This install is empty, so it may offer to join as a shared branch. */
  shared_branch_eligible?: boolean;
  /** Why it is not (what it already holds), when it is not. */
  shared_branch_problem?: string | null;
}

/** How a server joins: a branch keeps its own database; a shared branch shares the library's. */
export type ConnectionType = "branch" | "shared_branch";

/** `POST /api/config/join/start`. */
export interface JoinStart {
  /** The library's sign-in URL to send the browser to (state and S256 challenge included). */
  authorize_url: string;
  /** The library as this daemon read it when the join started. */
  library: LibraryInfoView;
  /** The branch name the library's users will see (trimmed; this machine's name by default). */
  branch_name: string;
  /** Seconds until the pending sign-in (its verifier and node keys) expires. */
  expires_in_secs: number;
  /** Whether the sign-in offered to join as a shared branch. */
  shared_branch_offered?: boolean;
}

/** What the consent page may offer: only an Owner gets a choice. */
export type ConnectionChoiceView =
  | { choice: false; default: "branch" }
  | {
      choice: true;
      default: "branch";
      /** Shared branch may be chosen (shared database, empty joiner, second factor). */
      shared_branch_available: boolean;
      /** Why not, when it may not. */
      shared_branch_reason: string | null;
      /** Second factors the user can confirm with (`totp`, `passkey`). */
      step_up: StepUpMethod[];
    };

/** A second factor an approval is confirmed with. */
export type StepUpMethod = "totp" | "passkey";

/** `GET /api/auth/branch-consent`: what the consent page shows. */
export interface BranchConsentView {
  /** This library's name, as the consent question shows it. */
  library_name: string;
  /** The name the joining install asked to appear as. */
  branch_name: string;
  /** Where the browser goes back to (the joining install). */
  redirect_origin: string;
  /** False when that address is another computer (absent from an older library). */
  redirect_loopback?: boolean;
  /**
   * How an Owner or Administrator can confirm approving a branch: empty when they must set up
   * a second factor first, `null` (or absent, from an older library) when nothing is asked.
   */
  branch_step_up?: StepUpMethod[] | null;
  /** False when this library has "Let new branches join" off; consent then refuses. */
  enrollment: boolean;
  /** The signed-in user the branch would belong to. */
  user: { id: number; display_name: string | null };
  /** Branch or shared branch (absent from an older library: branch only). */
  connection?: ConnectionChoiceView;
  /** The user's store connections here (absent from an older library). */
  connections?: ConsentConnectionView[];
}

/** One of the consenting user's store connections. */
export interface ConsentConnectionView {
  /** Display alias of the storefront (`libro`, `audible`, …). */
  source: string;
  /** Store account id. */
  account_id: string;
  /** Display label, when the account has one. */
  label: string | null;
  /** True when the store lets its login be used in more than one place, so it can travel. */
  travels: boolean;
}

/** The store connections that came with a branch join, as the branch kept them. */
export interface BroughtConnectionsView {
  /** How many came with the join. */
  offered: number;
  /** How many are now connected on this install. */
  added: number;
  /** How many the person had already connected here. */
  already_here: number;
  /** How many are connected to someone else here (left as they are). */
  taken: number;
  /** How many could not be kept (no sign-in came with them, or writing them failed). */
  failed?: number;
  /** Why none were kept: `not_allowed`, `no_owner` or `failed`. */
  not_kept: "not_allowed" | "no_owner" | "failed" | null;
}

/** The fresh second factor that confirms a branch or shared branch approval. */
export type BranchStepUp =
  | { method: "totp"; code: string }
  | { method: "passkey"; challenge_id: string; credential: Record<string, unknown> };

/** `POST /api/config/join/callback` for a shared branch: this server restarts. */
export interface SharedBranchJoined {
  connection: "shared_branch";
  library_id: string;
  node_id: string;
  library_name: string;
  /** The library database plugin: `postgres`. */
  database: string;
  /** master.key was wrapped with this server's own password. */
  master_key_wrapped: boolean;
  restarting: boolean;
}

/** `POST /api/config/join/callback` for a branch. */
export interface BranchJoined {
  connection?: "branch";
  library: BranchLinkView;
  library_name: string;
  running: boolean;
  /** The store connections that came with the join, when the person brought them. */
  connections?: BroughtConnectionsView | null;
  /**
   * Set when this server held a library card for the library: the branch
   * replaced it.
   */
  replaced_card?: {
    /** Whether the card was dropped here; false leaves it under Library cards. */
    card_removed: boolean;
    /** Whether the library ended the card's session too. */
    library_signed_out: boolean;
  } | null;
}

/** Counts of the titles one branch shared with this library. */
export interface BranchTitleCounts {
  /** Titles it shares now. */
  shared: number;
  /** Of those, titles whose files arrived. */
  delivered: number;
  /** Titles from it that it stopped sharing, withdrew, or left behind. */
  detached: number;
}

/** One branch of this library, as Settings → Branches lists it. */
export interface BranchRowView {
  /** The node id this library gave the branch when it joined. */
  node_id: string;
  /** When the branch joined (RFC 3339, UTC). */
  created_at: string;
  /** The user of this library who owns the branch; `null` when none is recorded. */
  owner_user_id: number | null;
  /** That owner's display name; `null` when the owner is unknown. */
  owner_name: string | null;
  /** False once it left or was removed. */
  joined: boolean;
  /** Whether it is online; absent from a server that does not say. */
  live?: boolean;
  /** When it was last heard from (RFC 3339, UTC); `null` when it never was. */
  last_heard_at?: string | null;
  /** As the branch last reported it; `null` before its first sync. */
  share_books: boolean | null;
  /** As the branch last reported it; `null` before its first sync. */
  include_branches: boolean | null;
  /** This library's "Acquire all of this branch's members' books". */
  acquire_members_books?: boolean;
  titles: BranchTitleCounts;
}

/** `GET /api/config/branches`: Settings → Branches on the library. */
export interface BranchSettingsView {
  /** This library's name, as joining installs see it. */
  library_name: string;
  /** This library's canonical origin, which branches dial. */
  origin: string;
  /** Node API transport (`loopback`, `proxy`, `acme`, `self_signed`). */
  transport: string;
  /** "Let new branches join": whether sign-ins and invites may enroll new branches. */
  enrollment: boolean;
  /** The certificate fingerprint a joining install confirms (self-signed transport only). */
  spki_fingerprint: string | null;
  /** The library's own identity key, which every branch keeps when it joins. */
  library_key: string;
  /** Each branch of this library, with its reported sharing settings and title counts. */
  branches?: BranchRowView[];
}

/** A branch invite as listed (never its secret). */
export interface BranchInviteView {
  /** The invite's id (not its secret). */
  link_id: string;
  /** The user whose branch the invite enrolls. */
  for_user_id: number;
  /** A note the minting user gave the invite. */
  label: string;
  /** Audit id of the user who minted the invite. */
  created_by: string;
  /** When it was minted (RFC 3339, UTC). */
  created_at: string;
  /** When it stops working if not redeemed (RFC 3339, UTC). */
  expires_at: string;
  /** When a branch used it (RFC 3339, UTC); an invite is single-use. */
  redeemed_at: string | null;
  /** The node id minted for the branch that used it. */
  redeemed_node_id: string | null;
  /** When it was revoked (RFC 3339, UTC), if it was. */
  revoked_at: string | null;
  /** `pending`, `redeemed`, `revoked`, or `expired`. */
  state: string;
}

/** A freshly minted branch invite: `url` is shown once and dropped. */
export interface MintedBranchInvite {
  /** The invite as it is listed from now on. */
  link: BranchInviteView;
  /** The whole invite, secret included: shown once, never stored. */
  url: string;
}

/**
 * Parses an error body (`{error, detail}`) into an {@link ApiError}.
 *
 * @param res - A failed response.
 * @returns The error, with `detail` (or `message`) as its message.
 */
async function joinError(res: Response): Promise<JoinApiError> {
  const text = await res.text().catch(() => "");
  let message = text || `${res.status} ${res.statusText}`;
  let code: string | undefined;
  let origin: string | undefined;
  try {
    const body = JSON.parse(text) as {
      error?: string;
      detail?: string;
      message?: string;
      origin?: string;
    };
    code = typeof body.error === "string" ? body.error : undefined;
    origin = typeof body.origin === "string" ? body.origin : undefined;
    message = body.detail?.trim() || body.message?.trim() || body.error?.trim() || message;
  } catch {
    // keep raw text
  }
  return new JoinApiError(res.status, message, code, origin);
}

/** A join API refusal; `origin` is the library's own address on a mismatch. */
export class JoinApiError extends ApiError {
  /** The library's own canonical origin, when the refusal was an address mismatch. */
  origin?: string;

  /**
   * @param status - HTTP status of the refusal.
   * @param message - The server's detail, for display.
   * @param code - The server's machine-readable `error` code, when it sent one.
   * @param origin - The library's own origin, on an address mismatch.
   */
  constructor(status: number, message: string, code?: string, origin?: string) {
    super(status, message, { code });
    this.name = "JoinApiError";
    this.origin = origin;
  }
}

/**
 * Sends a JSON request and parses the answer.
 *
 * @param path - API path.
 * @param init - Method and optional JSON body.
 * @returns The parsed body; `undefined` for an answer without one (204).
 */
export async function request<T>(
  path: string,
  init: { method?: string; body?: unknown } = {},
): Promise<T> {
  const res = await fetch(path, {
    method: init.method ?? "GET",
    credentials: "include",
    // Nothing on these routes may be cached (invites, authorize URLs).
    cache: "no-store",
    headers: init.body !== undefined ? { "Content-Type": "application/json" } : undefined,
    body: init.body !== undefined ? JSON.stringify(init.body) : undefined,
  });
  if (!res.ok) throw await joinError(res);
  return (res.status === 204 ? undefined : await res.json()) as T;
}

/**
 * Whether this is a fresh install, and the libraries it joined. Operator only.
 *
 * @returns The install's join status.
 */
export function fetchJoinStatus(): Promise<JoinStatus> {
  return request("/api/config/join");
}

/**
 * Has this install's daemon read a library's `info`.
 *
 * @param address - What the operator typed (`https://…` or `host:port`).
 * @returns What the library says about itself.
 */
export function inspectLibrary(address: string): Promise<{ library: LibraryInfoView }> {
  return request("/api/config/join/inspect", { method: "POST", body: { address } });
}

/**
 * Starts the sign-in: answers the authorize URL to send the browser to.
 *
 * @param body - Address, the confirmed fingerprint, and the branch name.
 * @returns The authorize URL and what it is for.
 */
export function startJoin(body: {
  /** The library's address; left out with `from_card`. */
  address?: string;
  fingerprint?: string | null;
  branch_name?: string;
  /** Offer to join as a shared branch (this install must be empty). */
  shared_branch?: boolean;
  /**
   * The library id of a library this install holds a card for: the branch
   * replaces the card, and the address and pinned certificate come from it.
   */
  from_card?: string;
}): Promise<JoinStart> {
  return request("/api/config/join/start", {
    method: "POST",
    body: {
      address: body.address,
      from_card: body.from_card,
      fingerprint: body.fingerprint ?? undefined,
      branch_name: body.branch_name?.trim() || undefined,
      shared_branch: body.shared_branch ? true : undefined,
    },
  });
}

/**
 * Relays the library's answer to this install's daemon, which redeems it.
 *
 * @param callback - `code`, `state`, `error`, and `connection` from the callback URL.
 * @returns The recorded link (branch), or what was applied (shared branch).
 */
export function finishJoin(callback: JoinCallback): Promise<BranchJoined | SharedBranchJoined> {
  return request("/api/config/join/callback", {
    method: "POST",
    body: {
      code: callback.code,
      state: callback.state,
      error: callback.error ?? undefined,
      connection: callback.connection === "shared_branch" ? "shared_branch" : undefined,
    },
  });
}

/**
 * True when the callback answer is a shared branch join.
 *
 * @param joined - What `finishJoin` answered.
 * @returns Whether this server now shares the library's database.
 */
export function isSharedBranchJoined(
  joined: BranchJoined | SharedBranchJoined,
): joined is SharedBranchJoined {
  return joined.connection === "shared_branch";
}

/**
 * Joins with a pasted branch invite; the SPA keeps nothing of it.
 *
 * @param link - The whole invite (`https://<library>/enroll#bcn1...`).
 * @returns The recorded link and whether its client runs.
 */
export function joinWithInvite(
  link: string,
): Promise<{ library: BranchLinkView; running: boolean }> {
  return request("/api/config/join/invite", { method: "POST", body: { link: link.trim() } });
}

/**
 * Leave library: tells the library, deletes the node keys, stops the client.
 *
 * @param libraryId - The library to leave.
 * @returns The link as left, and whether the library heard.
 */
export function leaveLibrary(
  libraryId: string,
): Promise<{ library: BranchLinkView; owner_notified: boolean }> {
  return request("/api/config/join/leave", { method: "POST", body: { library_id: libraryId } });
}

/**
 * True when `role` may change Settings → Branches' two sharing settings:
 * the operator (not while impersonating) or an Owner. The daemon checks the
 * stored role again; anyone else is refused.
 *
 * @param role - The session's role (`operator`, `owner`, ...), if known.
 * @param impersonating - True while the operator acts as another user.
 * @returns Whether to show the sharing settings.
 */
export function canChangeBranchSharing(role: string | undefined, impersonating = false): boolean {
  return (role === "operator" && !impersonating) || role === "owner";
}

/**
 * Settings → Branches for the operator or an Owner: the libraries this
 * server is a branch of, with their sharing and work settings.
 *
 * @returns The libraries.
 */
export function fetchBranchSharing(): Promise<{ libraries: BranchLinkView[] }> {
  return request("/api/config/join/sharing");
}

/**
 * Settings → Branches' work settings for one library this server is a
 * branch of; a setting left out keeps its stored value.
 */
export interface BranchWorkSettings {
  /** "Download for other members of <library>". */
  workForMembers?: boolean;
  /** "Keep copies of other members' books". */
  keepMemberCopies?: boolean;
}

/**
 * Settings → Branches: the sharing settings for one library this server is
 * a branch of (the operator or an Owner), and optionally its work
 * settings. The library hears the sharing settings at once; the work
 * settings apply to the next job this server asks for.
 *
 * @param libraryId - The library.
 * @param shareBooks - "Share this branch's books with <library>".
 * @param includeBranches - "Include books from my own branches".
 * @param work - The work settings to change; each one left out keeps its stored value.
 * @returns The link with the stored settings.
 */
export function setBranchSharing(
  libraryId: string,
  shareBooks: boolean,
  includeBranches: boolean,
  work?: BranchWorkSettings,
): Promise<{ library: BranchLinkView }> {
  return request("/api/config/join/sharing", {
    method: "POST",
    body: {
      library_id: libraryId,
      share_books: shareBooks,
      include_branches: includeBranches,
      ...(work?.workForMembers === undefined ? {} : { work_for_members: work.workForMembers }),
      ...(work?.keepMemberCopies === undefined
        ? {}
        : { keep_member_copies: work.keepMemberCopies }),
    },
  });
}

/** Highest job cap Settings → Branches offers (the daemon accepts up to 16). */
export const MAX_OFFERED_JOB_CAP = 8;

/**
 * Settings → Branches: the most jobs this server runs for one library at
 * once (the operator or an Owner). `null` gives the library an equal share
 * of the machine after this server's own work; 0 runs nothing for it.
 * Jobs already running finish.
 *
 * @param libraryId - The library.
 * @param maxJobs - The cap in jobs, or `null` for an equal share.
 * @returns The link with the stored cap and its share now.
 */
export function setBranchJobCap(
  libraryId: string,
  maxJobs: number | null,
): Promise<{ library: BranchLinkView }> {
  return request("/api/config/join/capacity", {
    method: "POST",
    body: { library_id: libraryId, max_jobs: maxJobs },
  });
}

/**
 * One line on how much of this machine a library may use.
 *
 * @param maxJobs - The operator's cap, or `null`/absent for an equal share.
 * @param jobShare - Jobs the library may run here now, when its link runs.
 * @returns For example "Equal share of this computer: 2 jobs at once now".
 */
export function jobShareSummary(maxJobs: number | null | undefined, jobShare?: number): string {
  const jobs = (n: number) => (n === 1 ? "1 job" : `${n} jobs`);
  const now = jobShare === undefined ? "" : `: ${jobs(jobShare)} at once now`;
  if (maxJobs === 0) return "Runs no work for this library";
  if (maxJobs === null || maxJobs === undefined) return `Equal share of this computer${now}`;
  return `Up to ${jobs(maxJobs)} at once${now}`;
}

/**
 * Settings → Branches: "List my members' books" for one library this server
 * is a branch of (the operator or an Owner). The two book-sharing settings
 * are sent as they are, since the route takes them on every change.
 *
 * @param link - The library, with its current sharing settings.
 * @param listMembersBooks - Whether members' books are listed when the
 *   library asks (the owner's books always are).
 * @returns The link with the stored settings.
 */
export function setMembersListing(
  link: Pick<BranchLinkView, "library_id" | "share_books" | "include_branches">,
  listMembersBooks: boolean,
): Promise<{ library: BranchLinkView }> {
  return request("/api/config/join/sharing", {
    method: "POST",
    body: {
      library_id: link.library_id,
      share_books: link.share_books ?? true,
      include_branches: link.include_branches ?? true,
      list_members_books: listMembersBooks,
    },
  });
}

/** What a library kept of the store connections a branch's person added. */
export interface ConnectionsAdded {
  /** Accounts now connected in the library for the person. */
  added: number;
  /** Accounts the person had already connected there. */
  already_here: number;
  /** Accounts connected to someone else there; left as they are. */
  taken: number;
  /** Accounts that could not be kept there. */
  failed: number;
  /** Accounts not sent: not the person's, not connected, or not shareable. */
  not_sent: number;
  /** The library's operator does not let the person connect accounts there. */
  not_allowed: boolean;
}

/**
 * "Add my connections to <library>": sends some of the branch person's
 * store connections up the link. Only the person this branch belongs to may.
 *
 * @param libraryId - The library to add them to.
 * @param accounts - The connections, by plugin key and store account id.
 * @returns What the library kept.
 */
export function addConnectionsToLibrary(
  libraryId: string,
  accounts: { plugin_key: string; account_id: string }[],
): Promise<ConnectionsAdded> {
  return request("/api/config/join/connections", {
    method: "POST",
    body: { library_id: libraryId, accounts },
  });
}

/** Where a store connection is disconnected after a disconnect. */
export interface ConnectionDisconnected {
  /** It was the person's here and is disconnected here now. */
  here: boolean;
  /** Linked libraries (library ids) that confirmed the disconnect. */
  libraries: string[];
  /** Linked libraries that could not be reached or refused. */
  unreached: string[];
}

/**
 * Disconnects one of the branch person's store connections here and, with
 * `everywhere`, in every linked library it was shared with.
 *
 * @param pluginKey - The storefront's plugin key.
 * @param accountId - The store account id.
 * @param everywhere - Also disconnect it in the linked libraries.
 * @returns Where it is disconnected now.
 */
export function disconnectConnection(
  pluginKey: string,
  accountId: string,
  everywhere: boolean,
): Promise<ConnectionDisconnected> {
  return request("/api/config/join/connections/disconnect", {
    method: "POST",
    body: { plugin_key: pluginKey, account_id: accountId, everywhere },
  });
}

/**
 * One line on what a library kept of added connections.
 *
 * @param library - The library's display name.
 * @param report - The library's answer.
 * @returns The line to show.
 */
export function connectionsAddedLine(library: string, report: ConnectionsAdded): string {
  if (report.not_allowed) {
    return `${library} doesn't let you connect store accounts there; nothing was added.`;
  }
  const parts = [`${report.added} added to ${library}`];
  if (report.already_here > 0) parts.push(`${report.already_here} already there`);
  if (report.taken > 0) parts.push(`${report.taken} connected to someone else there`);
  if (report.failed + report.not_sent > 0) {
    parts.push(`${report.failed + report.not_sent} not added`);
  }
  return `${parts.join(", ")}.`;
}

/**
 * Settings → Branches: "Keep copies on this computer" for one library this
 * server is a branch of (the operator or an Owner). The two book-sharing
 * settings are sent as they are, since the route takes them on every
 * change; the others are left as they are.
 *
 * @param link - The library's link as last read.
 * @param keepCopies - The new setting.
 * @returns The link with the stored settings.
 */
export function setLinkKeepCopies(
  link: Pick<BranchLinkView, "library_id" | "share_books" | "include_branches">,
  keepCopies: boolean,
): Promise<{ library: BranchLinkView }> {
  return request("/api/config/join/sharing", {
    method: "POST",
    body: {
      library_id: link.library_id,
      share_books: link.share_books ?? true,
      include_branches: link.include_branches ?? true,
      keep_copies: keepCopies,
    },
  });
}

/** One edition in the window view, and the library that holds it. */
export interface WindowEditionView {
  /** The library (library id) that holds it. */
  library_id: string;
  /** The library's origin. */
  owner_origin: string;
  /** The store's plain id (`audible`, `libro`, ...). */
  store: string;
  /** Lower-cased store marketplace; empty when the store has none. */
  marketplace: string;
  /** The store's product id. */
  product_id: string;
  /** Formats that library has (`audio`, `pdf`). */
  formats: string[];
  /** The edition's title. */
  title: string;
  /** Subtitle, when known. */
  subtitle?: string | null;
  /** Authors, when known. */
  authors?: string | null;
  /** Narrators, when known. */
  narrators?: string | null;
  /** Series name, when known. */
  series?: string | null;
  /** Position in the series, when known. */
  series_index?: string | null;
  /** Length in minutes, when known. */
  length_minutes?: number | null;
  /**
   * True when this server's person holds it there through a store account
   * of their own; false for a book only other people there hold.
   */
  yours: boolean;
  /**
   * How to ask the library for a copy (`requestFromLibrary`): set when this
   * server holds a card for the library and the library holds no copy,
   * while one of its branches lists it (`from` is `branch`) or one of its
   * own store accounts holds it (`from` is `library`).
   */
  request?: WindowRequestView | null;
}

/** Where a request asks a library to get a copy from. */
export type ClerkRequestFrom = "branch" | "library";

/** How to ask a library for a copy of one edition. */
export interface WindowRequestView {
  /** The library's own work id to ask for. */
  work_id: string;
  /** Where the copy would come from. */
  from: ClerkRequestFrom;
}

/** One work in the window view: every edition its libraries hold. */
export interface WindowEntryView {
  /** Stable key for the entry. */
  key: string;
  /** The work of this server's own library it was placed on, if any. */
  work_id?: string | null;
  /** The editions, the first naming the entry. */
  editions: WindowEditionView[];
}

/** `GET /api/config/join/window`. */
export interface WindowBooks {
  /** Opaque revision shared by selections from the same authorized linked inventory. */
  revision?: string;
  /** Exclusive key supplied to read the next group of linked works. */
  next_cursor?: string;
  /** The libraries this server is an active branch of. */
  libraries: BranchLinkView[];
  /** The libraries this server holds an active library card for. */
  cards: ClerkCardView[];
  /** The requested page or attachments. An unpaged legacy response lists every linked work by title. */
  books: WindowEntryView[];
}

/**
 * Books in other libraries (the operator or an Owner): the books of every
 * library this server is a branch of or holds a library card for, merged
 * by work, each edition marked where it is this server's person's.
 *
 * @param query - A bounded page or the ids of visible local work rows.
 * @returns The libraries and their books.
 */
export function fetchWindowBooks(query?: {
  sort?: WorkSort;
  q?: string;
  after?: string;
  limit?: number;
  workIds?: string;
  yours?: boolean;
  host?: string;
}): Promise<WindowBooks> {
  const params = new URLSearchParams();
  if (query?.after !== undefined) params.set("after", query.after);
  if (query?.limit !== undefined) params.set("limit", String(query.limit));
  if (query?.workIds !== undefined) params.set("work_ids", query.workIds);
  if (query?.sort) params.set("sort", query.sort);
  if (query?.q !== undefined) params.set("q", query.q);
  if (query?.host !== undefined) params.set("host", query.host);
  if (query?.yours !== undefined) params.set("yours", String(query.yours));
  return request(`/api/config/join/window${params.size ? `?${params}` : ""}`);
}

/**
 * The hosts of the libraries a window view reads, each once: the libraries
 * this server is a branch of, then those it holds a card for.
 *
 * @param view - The window view.
 * @returns For example `["books.example.com", "other.example"]`.
 */
export function windowLibraries(view: Pick<WindowBooks, "libraries" | "cards">): string[] {
  const hosts: string[] = [];
  for (const origin of [
    ...view.libraries.map((link) => link.owner_origin),
    ...(view.cards ?? []).map((card) => card.origin),
  ]) {
    let host = origin;
    try {
      host = new URL(origin).host || origin;
    } catch {
      // keep the origin as given
    }
    if (!hosts.includes(host)) hosts.push(host);
  }
  return hosts;
}

/**
 * True when any edition of the entry is this server's person's own.
 *
 * @param entry - A window entry.
 * @returns Whether to mark it Yours.
 */
export function windowEntryIsYours(entry: WindowEntryView): boolean {
  return entry.editions.some((edition) => edition.yours);
}

/**
 * The libraries an entry is held in, by host, each once, in order.
 *
 * @param entry - A window entry.
 * @returns For example `["books.example.com", "other.example"]`.
 */
export function windowEntryLibraries(entry: WindowEntryView): string[] {
  const hosts: string[] = [];
  for (const edition of entry.editions) {
    let host = edition.owner_origin;
    try {
      host = new URL(edition.owner_origin).host || edition.owner_origin;
    } catch {
      // Not a URL: show it as it is.
    }
    if (!hosts.includes(host)) hosts.push(host);
  }
  return hosts;
}

/** What a Request button on a window entry asks for. */
export interface WindowRequest {
  /** The library (library id) to ask. */
  libraryId: string;
  /** The library's own work id. */
  workId: string;
  /** Where the library gets the copy from. */
  from: ClerkRequestFrom;
  /** The library's host, for display. */
  host: string;
}

/**
 * What a window entry may be requested as, when no library holds a copy
 * of it: the first edition a library's own store accounts hold (the
 * library downloads it), else the first one of its branches lists.
 *
 * @param entry - A window entry.
 * @returns The library, work and source to ask for, or `null` when a
 *   library already holds a copy or none can get one.
 */
export function windowEntryRequest(entry: WindowEntryView): WindowRequest | null {
  if (entry.editions.some((edition) => !edition.request)) return null;
  const chosen =
    entry.editions.find((edition) => edition.request?.from === "library") ?? entry.editions[0];
  const request = chosen?.request;
  if (!chosen || !request) return null;
  let host = chosen.owner_origin;
  try {
    host = new URL(chosen.owner_origin).host || chosen.owner_origin;
  } catch {
    // Not a URL: show it as it is.
  }
  return { libraryId: chosen.library_id, workId: request.work_id, from: request.from, host };
}

/**
 * The formats any library has for an entry, each once.
 *
 * @param entry - A window entry.
 * @returns For example `["audio", "pdf"]`.
 */
export function windowEntryFormats(entry: WindowEntryView): string[] {
  const formats = new Set<string>();
  for (const edition of entry.editions) {
    for (const format of edition.formats) formats.add(format);
  }
  return [...formats].sort();
}

/**
 * Lets a branch that joined before its owner became an Owner or
 * Administrator run every patron's work.
 *
 * @param nodeId - The branch.
 * @param stepUp - Its owner's fresh proof; the operator needs none.
 * @returns The confirmed branch's id.
 */
export function confirmBranch(nodeId: string, stepUp?: BranchStepUp): Promise<{ node_id: string }> {
  return request("/api/config/branches/confirm", {
    method: "POST",
    body: { node_id: nodeId, step_up: stepUp },
  });
}

/**
 * Removes the entries of titles from branches that stopped sharing or left
 * (one branch, or all). Files already delivered stay in the outputs.
 *
 * @param nodeId - Only this branch; every branch when omitted.
 * @returns How many entries were removed.
 */
export function removeBranchTitles(nodeId?: string): Promise<{ removed: number }> {
  return request("/api/config/branches/titles/remove", {
    method: "POST",
    body: nodeId ? { node_id: nodeId } : {},
  });
}

/**
 * Turns this library's "Acquire all of this branch's members' books" on or
 * off for one branch. While on, the branch also sends the books its members
 * acquired that it lists here, not only its owner's.
 *
 * @param nodeId - The branch.
 * @param acquire - The new value.
 * @returns The stored value.
 */
export function putBranchMembersBooks(
  nodeId: string,
  acquire: boolean,
): Promise<{ node_id: string; acquire_members_books: boolean }> {
  return request("/api/config/branches/members-books", {
    method: "PUT",
    body: { node_id: nodeId, acquire },
  });
}

/**
 * One line on what a branch shares with this library (read-only).
 *
 * @param row - The branch.
 * @returns For example "Shares its books and its own branches' books".
 */
export function branchSharingSummary(row: BranchRowView): string {
  if (!row.joined) return "Left this library";
  if (row.share_books === null) return "Has not shared books yet";
  if (!row.share_books) return "Does not share its books";
  return row.include_branches
    ? "Shares its books and its own branches' books"
    : "Shares its own books only";
}

/**
 * A short note on a branch's titles, or `null` when it shared none.
 *
 * @param counts - The branch's title counts.
 * @param joined - Whether the branch is still joined.
 * @returns For example "3 books shared, 2 arrived · 1 book from a branch that left".
 */
export function branchTitlesNote(counts: BranchTitleCounts, joined: boolean): string | null {
  const parts: string[] = [];
  const books = (n: number) => `${n} ${n === 1 ? "book" : "books"}`;
  if (counts.shared > 0) parts.push(`${books(counts.shared)} shared, ${counts.delivered} arrived`);
  if (counts.detached > 0) {
    parts.push(
      `${books(counts.detached)} ${joined ? "no longer shared" : "from a branch that left"}`,
    );
  }
  return parts.length ? parts.join(" · ") : null;
}

/**
 * The consent page's view of a branch's request.
 *
 * @param search - The page's query string (the authorize request).
 * @returns What the consent page shows.
 */
export function fetchBranchConsent(search: string): Promise<BranchConsentView> {
  const query = search.startsWith("?") ? search.slice(1) : search;
  return request(`/api/auth/branch-consent?${query}`);
}

/** `GET /api/auth/clerk-consent`: what a clerk's consent page shows. */
export interface ClerkConsentView {
  /** This library's name, as the consent question shows it. */
  library_name: string;
  /** The name the clerk gave itself. */
  clerk_name: string;
  /** Where the browser goes back to (the clerk). */
  redirect_origin: string;
  /** The signed-in user the clerk would sign in as. */
  user: { id: number; display_name?: string | null };
  /**
   * What is asked for: `member` for a library card, `person_sync` for a
   * branch linking the user's account (their own state only).
   */
  scope: "member" | "person_sync";
}

/**
 * Reads what a clerk's consent page shows.
 *
 * @param search - The authorize request (query string).
 * @returns The consent view.
 */
export function fetchClerkConsent(search: string): Promise<ClerkConsentView> {
  const query = search.startsWith("?") ? search.slice(1) : search;
  return request(`/api/auth/clerk-consent?${query}`);
}

/**
 * Approves or denies a clerk's sign-in; answers where to send the browser.
 *
 * @param search - The authorize request (query string).
 * @param approve - True to give the clerk a library card.
 * @returns Where to send the browser.
 */
export function answerClerkConsent(
  search: string,
  approve: boolean,
): Promise<{ redirect: string }> {
  return request("/api/auth/clerk-consent", {
    method: "POST",
    body: { ...authorizeParams(search), approve },
  });
}

/**
 * Approves or denies a branch; answers where to send the browser.
 *
 * @param search - The authorize request (query string).
 * @param approve - True to let the branch join.
 * @param options - How it joins; each is left out of a denial.
 * @param options.connection - `shared_branch` to join on this library's database instead.
 * @param options.stepUp - The fresh proof the approval is confirmed with.
 * @param options.bringConnections - Send the user's store connections that can travel to the
 *   branch (never with a shared branch).
 * @returns Where to send the browser.
 */
export function answerBranchConsent(
  search: string,
  approve: boolean,
  options: {
    connection?: ConnectionType;
    stepUp?: BranchStepUp | undefined;
    bringConnections?: boolean;
  } = {},
): Promise<{ redirect: string }> {
  const sharedBranch = options.connection === "shared_branch";
  return request("/api/auth/branch-consent", {
    method: "POST",
    body: {
      ...authorizeParams(search),
      approve,
      ...(approve && sharedBranch ? { connection: "shared_branch" } : {}),
      ...(approve && options.stepUp ? { step_up: options.stepUp } : {}),
      ...(approve && !sharedBranch && options.bringConnections ? { bring_connections: true } : {}),
    },
  });
}

/**
 * One line saying what happened to the store connections a join brought.
 *
 * @param brought - What the branch kept, from {@link BranchJoined.connections}.
 * @returns The sentence to show, or null when there is nothing to say.
 */
export function broughtConnectionsSummary(
  brought: BroughtConnectionsView | null | undefined,
): string | null {
  if (!brought || brought.offered === 0) return null;
  switch (brought.not_kept) {
    case "not_allowed":
      return "Your store connections weren't added: this install's administrator doesn't let you connect store accounts here.";
    case "no_owner":
      return "Your store connections weren't added: this install has no single owner to add them for. Connect them in Accounts.";
    case "failed":
      return "Your store connections couldn't be added. Connect them in Accounts.";
    case null:
      break;
  }
  const parts: string[] = [];
  if (brought.added > 0) {
    parts.push(`${brought.added} store connection${brought.added === 1 ? "" : "s"} added`);
  }
  if (brought.already_here > 0) parts.push(`${brought.already_here} already here`);
  if (brought.taken > 0) {
    parts.push(`${brought.taken} already connected by someone else here, left as they are`);
  }
  const failed = brought.failed ?? 0;
  if (failed > 0) parts.push(`${failed} couldn't be added; connect them in Accounts`);
  return parts.length > 0 ? `${parts.join(", ")}.` : null;
}

/**
 * Begins a passkey step-up for a branch approval (Owners and Administrators only).
 *
 * @returns The WebAuthn request options and their `challenge_id`.
 */
export function beginBranchStepUp(): Promise<{
  challenge_id: string;
  publicKey: Record<string, unknown>;
}> {
  return request("/api/auth/branch-consent/step-up", { method: "POST", body: {} });
}

/**
 * Proves the signed-in user is really here, to let a branch in.
 *
 * @param method - How they chose to confirm.
 * @param totpCode - The authenticator code they typed, used for `totp`.
 * @returns The fresh proof to send with the approval or the invite.
 * @throws {ApiError} `step_up_code` when the code is not six digits.
 */
export async function proveBranchStepUp(
  method: StepUpMethod,
  totpCode: string,
): Promise<BranchStepUp> {
  switch (method) {
    case "totp": {
      const code = totpCode.replace(/\s+/g, "");
      if (!/^\d{6}$/.test(code)) throw new ApiError(0, "not six digits", { code: "step_up_code" });
      return { method, code };
    }
    case "passkey":
      return { method, ...(await assertPasskey(await beginBranchStepUp())) };
  }
}

/** `GET /api/config/shared-branches`: the shared nodes for Settings → Branches. */
export interface SharedBranchesResponse {
  /** This server's node id. */
  node_id: string;
  /** The shared nodes the caller may see, shaped like `listConfigNodes`'s. */
  nodes: ConfigNodeView[];
}

/**
 * Lists the shared nodes (this server and its shared branches) for Settings → Branches:
 * every one for the operator or an Owner, who may remove any of them;
 * another user only the ones they own. Unlike `listConfigNodes`, an Owner
 * sees shared branches owned by nobody or by other Owners.
 *
 * @returns This server's node id and the shared nodes.
 */
export function listSharedBranches(): Promise<SharedBranchesResponse> {
  return request("/api/config/shared-branches");
}

/**
 * Removes a shared node (a shared branch) that no longer runs; Settings → Branches
 * lists them from `listSharedBranches`.
 *
 * @param nodeId - The node to remove.
 * @returns The removed id.
 */
export function removeSharedBranch(nodeId: string): Promise<{ node_id: string; removed: boolean }> {
  return request(`/api/config/nodes/${encodeURIComponent(nodeId)}`, { method: "DELETE" });
}

/**
 * Settings → Branches on the library.
 *
 * @returns The join settings.
 */
export function fetchBranchSettings(): Promise<BranchSettingsView> {
  return request("/api/config/branches");
}

/**
 * Turns "Let new branches join" on or off.
 *
 * @param enrollment - The new value.
 * @returns The stored value.
 */
export function putBranchSettings(enrollment: boolean): Promise<{ enrollment: boolean }> {
  return request("/api/config/branches", { method: "PUT", body: { enrollment } });
}

/**
 * Mints a branch invite (shown once).
 *
 * @param body - Who will own the branch (default: the caller), a label, and the fresh second
 *   factor an Owner or Administrator confirms with.
 * @returns The invite record and its URL (show once).
 */
export function mintBranchInvite(body: {
  user_id?: number;
  label?: string;
  step_up?: BranchStepUp | undefined;
}): Promise<MintedBranchInvite> {
  return request("/api/config/node-invites", { method: "POST", body });
}

/**
 * Outstanding and past branch invites the caller may see (no secrets).
 *
 * @param mine - Only the caller's own, even for an Owner who may see all.
 * @returns The invites, and how the caller can confirm making one (`null` when nothing is asked).
 */
export function listBranchInvites(
  mine = false,
): Promise<{ links: BranchInviteView[]; step_up: StepUpMethod[] | null }> {
  return request(mine ? "/api/config/node-invites?mine=true" : "/api/config/node-invites");
}

/**
 * Revokes an unredeemed branch invite.
 *
 * @param linkId - The invite's id.
 * @returns The revoked invite.
 */
export function revokeBranchInvite(linkId: string): Promise<{ link: BranchInviteView }> {
  return request(`/api/config/node-invites/${encodeURIComponent(linkId)}`, {
    method: "DELETE",
  });
}

/** What the library sent back to `/join/callback`. */
export interface JoinCallback {
  /** The one-use authorization code; empty when the sign-in was refused. */
  code: string;
  /** The opaque sign-in id this daemon issued, echoed back by the library. */
  state: string;
  /** The library's OAuth error (`access_denied` when its user said no), if any. */
  error: string | null;
  /** `shared_branch` when the library approved a shared branch join. */
  connection?: ConnectionType;
}

/**
 * Reads the callback query.
 *
 * @param search - `window.location.search` on `/join/callback`.
 * @returns The answer, or `null` when it has no `state`.
 */
export function parseJoinCallback(search: string): JoinCallback | null {
  const params = new URLSearchParams(search);
  const state = params.get("state")?.trim() ?? "";
  if (!state) return null;
  return {
    code: params.get("code")?.trim() ?? "",
    state,
    error: params.get("error")?.trim() || null,
    connection: params.get("connection")?.trim() === "shared_branch" ? "shared_branch" : "branch",
  };
}

/**
 * The authorize request's parameters as one object (a repeated name keeps
 * the first value; the daemon refuses a malformed request anyway).
 *
 * @param search - Query string.
 * @returns Name to value.
 */
export function authorizeParams(search: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [name, value] of new URLSearchParams(search)) {
    if (!(name in out)) out[name] = value;
  }
  return out;
}

/**
 * True when `redirect` goes back to the authorize request's own
 * `redirect_uri` (same origin and path), so the consent page never sends
 * the browser anywhere else.
 *
 * @param redirect - Where the daemon said to go.
 * @param search - The authorize request.
 * @returns Whether the consent page may go there.
 */
export function isConsentRedirect(redirect: string, search: string): boolean {
  const expected = authorizeParams(search).redirect_uri;
  if (!expected) return false;
  try {
    const to = new URL(redirect);
    const want = new URL(expected);
    return to.origin === want.origin && to.pathname === want.pathname;
  } catch {
    return false;
  }
}

/**
 * True for a branch invite (`https://<library>/enroll#bcn1.…`).
 *
 * @param text - Pasted text.
 * @returns Whether it has the invite's shape.
 */
export function looksLikeBranchInvite(text: string): boolean {
  const trimmed = text.trim();
  try {
    const url = new URL(trimmed);
    return (
      (url.protocol === "https:" || url.protocol === "http:") &&
      url.pathname.replace(/\/$/, "") === "/enroll" &&
      url.hash.startsWith("#bcn1.")
    );
  } catch {
    return false;
  }
}

/**
 * `mm:ss` (or `h:mm:ss`) until `expiresAt`, `0:00` once past.
 *
 * @param expiresAt - Expiry (RFC 3339 or epoch ms).
 * @param now - Current time in epoch ms.
 * @returns The countdown text, or `""` for a bad date.
 */
export function formatCountdown(expiresAt: string | number, now: number): string {
  const end = typeof expiresAt === "number" ? expiresAt : Date.parse(expiresAt);
  if (!Number.isFinite(end)) return "";
  const total = Math.max(0, Math.floor((end - now) / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const ss = String(seconds).padStart(2, "0");
  if (hours > 0) return `${hours}:${String(minutes).padStart(2, "0")}:${ss}`;
  return `${minutes}:${ss}`;
}

/** Copy when a library answers with another identity key than the one this install knows. */
export const LIBRARY_KEY_CHANGED =
  "That library answers with another key than the one this server knows it by, so something in between may be answering in its place. Ask the library for a branch invite: it carries the right key.";

/**
 * Splits a `sha256:…` fingerprint or a library key into short groups for reading aloud.
 *
 * @param fingerprint - The fingerprint or key.
 * @param size - Characters per group.
 * @returns The groups.
 */
export function fingerprintGroups(fingerprint: string, size = 4): string[] {
  const body = fingerprint.replace(/^sha256:/i, "");
  const groups: string[] = [];
  for (let i = 0; i < body.length; i += size) groups.push(body.slice(i, i + size));
  return groups;
}

/**
 * Friendlier copy for the join API's refusals.
 *
 * @param error - The caught failure.
 * @param fallback - Copy when it has none.
 *
 * @returns Copy for an inline error.
 */
export function joinErrorMessage(error: unknown, fallback: string): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case "enrollment_disabled":
        return "This library isn't accepting new branches.";
      case "join_expired":
        return "This sign-in took too long or was already used. Start again.";
      case "denied":
        return "The library's user did not let this branch join.";
      case "library_key_changed":
        return LIBRARY_KEY_CHANGED;
      case "transport_insecure":
        return "That library can only be joined over HTTPS (plain HTTP works only on this machine).";
      case "not_empty":
        return "This server already holds library data, so it can only join as a branch with its own database.";
      case "owner_required":
        return "Only an Owner of the library can let a shared branch join.";
      case "database_not_shareable":
        return "This library's database can't be shared (SQLite), so servers can only join with their own database.";
      case "step_up_required":
        return "Confirm it's you to let this branch join.";
      case "step_up_code":
        return "Enter the 6-digit code from your authenticator app.";
      case "step_up_failed":
        return "That didn't match. Try again.";
      case "step_up_unavailable":
        return "Set up an authenticator app or a passkey on your account first, then start again.";
      case "step_up_locked":
        return "Too many tries. Wait a few minutes, then try again.";
      case "shared_branch_not_offered":
        return "The joining server did not offer to join as a shared branch.";
      case "database_guest_missing":
        return "This server doesn't have the library's database plugin installed. Install it, then try again within 10 minutes.";
      default:
        return error.message || fallback;
    }
  }
  return error instanceof Error && error.message ? error.message : fallback;
}

/** The consent page to come back to after a sign-in that leaves the SPA (SSO). */
const APPROVE_RETURN = "bookclerk.joinApproveReturn";

/**
 * Keeps the consent page's address (path and authorize query: no secret),
 * or a patron link callback's (its code is useless without the verifier
 * only the daemon holds), or a plugin's link address (its one-time token
 * after `#` does nothing until a signed-in patron confirms it), for the
 * length of this tab, so an SSO sign-in that comes back to `/` can return
 * to it.
 *
 * @param location - `pathname + search + hash` of the page.
 */
export function rememberApproveReturn(location: string): void {
  try {
    sessionStorage.setItem(APPROVE_RETURN, location);
  } catch {
    // private mode: the user starts the join again
  }
}

/**
 * Takes the remembered page address once, if it is one.
 *
 * @returns `/join/approve?…`, `/clerk/approve?…`, `/apps/approve?…`,
 *   `/linked-libraries/callback?…` or `/connected-services/approve#…`
 *   (with or without a slash before the query or hash, as
 *   {@link joinPage} accepts both), or `null`.
 */
export function takeApproveReturn(): string | null {
  try {
    const value = sessionStorage.getItem(APPROVE_RETURN);
    sessionStorage.removeItem(APPROVE_RETURN);
    return value &&
      /^\/(?:(?:(?:join|clerk|apps)\/approve|linked-libraries\/callback)\/?\?|connected-services\/approve\/?#)/.test(
        value,
      )
      ? value
      : null;
  } catch {
    return null;
  }
}

/** Remembers "Start a new library" so the welcome screen stays closed. */
const WELCOME_DISMISSED = "bookclerk.welcomeDismissed";

/**
 * Whether the operator already chose "Start a new library" here.
 *
 * @returns True once dismissed.
 */
export function welcomeDismissed(): boolean {
  try {
    return localStorage.getItem(WELCOME_DISMISSED) === "1";
  } catch {
    return false;
  }
}

/** Keeps the welcome screen closed in this browser. */
export function dismissWelcome(): void {
  try {
    localStorage.setItem(WELCOME_DISMISSED, "1");
  } catch {
    // private mode: the screen shows again next time
  }
}

/**
 * Only the shared nodes (`kind = shared`): the shared branches of this library.
 *
 * @param nodes - Every node the caller sees.
 * @returns The ones that share this library's database, this server first.
 */
export function sharedBranchNodes(nodes: ConfigNodeView[]): ConfigNodeView[] {
  return nodes
    .filter((node) => node.kind === "shared")
    .sort(
      (a, b) => Number(b.this_node) - Number(a.this_node) || a.node_id.localeCompare(b.node_id),
    );
}

/**
 * What to tell the person about the library card a branch join replaced.
 *
 * @param replaced - The join answer's `replaced_card`, if any.
 * @returns A sentence, or `null` when no card was replaced.
 */
export function replacedCardSummary(replaced: BranchJoined["replaced_card"]): string | null {
  if (!replaced) {
    return null;
  }
  if (!replaced.card_removed) {
    return "Your library card for this library could not be removed here; sign it out under Library cards.";
  }
  return replaced.library_signed_out
    ? "Your library card for this library was signed out: its books now come through the branch."
    : "Your library card for this library was dropped here, but the library could not be told; end its session from your session list there.";
}
