/**
 * Linked libraries: the SPA side of a patron linking their own account on
 * a library this server is a branch of, so their state (listening
 * positions, ratings, reviews, taste and follows) follows them between the two.
 *
 * - Settings → Other libraries lists the libraries this branch
 *   joined and links or unlinks one (`/api/me/linked-libraries`). Linking
 *   sends the browser to the library's sign-in page, which asks for the
 *   `person:sync` scope only; the daemon keeps the PKCE verifier.
 * - The library sends the browser back to `/linked-libraries/callback`,
 *   which relays the `code` and `state` to
 *   `/api/me/linked-libraries/callback`. The daemon redeems them and seals
 *   the token; it never reaches the browser.
 */

import { ApiError } from "@/lib/api";
import { clerkCallbackRetryable } from "@/lib/clerk";
import { request } from "@/lib/join";

/** Whether a patron's state follows them to one library. */
export type LinkedLibraryState = "linked" | "signed_out" | "not_linked" | "this_branch";

/** One library this branch joined, as the patron's list shows it. */
export interface LinkedLibraryView {
  /** The library id. */
  library_id: string;
  /** What this branch calls the library (the host of its address). */
  name: string;
  /** Whether the patron's state follows them there. */
  state: LinkedLibraryState;
  /** The patron's display name on the library, once linked. */
  display_name: string | null;
  /** When the patron linked it (RFC 3339, UTC), once linked. */
  linked_at: string | null;
}

/** `GET /api/me/linked-libraries`. */
export interface LinkedLibraries {
  /** The libraries this branch joined. */
  libraries: LinkedLibraryView[];
}

/** `POST /api/me/linked-libraries/start`. */
export interface LinkStarted {
  /** The library's sign-in page to send the browser to. */
  authorize_url: string;
  /** Seconds the pending link stays valid. */
  expires_in_secs: number;
}

/** `POST /api/me/linked-libraries/unlink`. */
export interface Unlinked {
  /** The library id. */
  library_id: string;
  /**
   * True when the library confirmed the link's session is gone there.
   * False when it gave no such confirmation (unreachable, or the link had
   * already ended): a session it still holds stays in the patron's session
   * list there until it idles out or they end it.
   */
  library_signed_out: boolean;
}

/** What the library sent back to `/linked-libraries/callback`. */
export interface LinkCallback {
  /** The one-use authorization code; empty when the link was refused. */
  code: string;
  /** The opaque link id this daemon issued, echoed back by the library. */
  state: string;
  /** The library's OAuth error (`access_denied` when its user said no), if any. */
  error: string | null;
}

/**
 * The libraries this branch joined, and whether the signed-in patron's
 * state follows them to each.
 *
 * @returns The libraries.
 */
export function fetchLinkedLibraries(): Promise<LinkedLibraries> {
  return request("/api/me/linked-libraries");
}

/**
 * Starts linking the patron's account on a library; the caller sends the
 * browser to `authorize_url`.
 *
 * @param libraryId - The library id, from {@link fetchLinkedLibraries}.
 * @returns The library's sign-in page and how long the link stays valid.
 */
export function startLibraryLink(libraryId: string): Promise<LinkStarted> {
  return request("/api/me/linked-libraries/start", {
    method: "POST",
    body: { library_id: libraryId },
  });
}

/**
 * Finishes a link: the daemon redeems the code with the verifier only it
 * holds and seals the token.
 *
 * @param callback - The `code`, `state` and `error` from the callback page.
 * @returns The library, now linked.
 */
export function finishLibraryLink(callback: LinkCallback): Promise<LinkedLibraryView> {
  return request("/api/me/linked-libraries/callback", {
    method: "POST",
    body: {
      code: callback.code,
      state: callback.state,
      error: callback.error ?? undefined,
    },
  });
}

/**
 * Unlinks the patron's account on a library: ends the link's session
 * there when it can be reached, and deletes here what crossed from it.
 *
 * @param libraryId - The library id.
 * @returns Whether the library ended the session too.
 */
export function unlinkLibrary(libraryId: string): Promise<Unlinked> {
  return request("/api/me/linked-libraries/unlink", {
    method: "POST",
    body: { library_id: libraryId },
  });
}

/**
 * Reads the `/linked-libraries/callback` query.
 *
 * @param search - `window.location.search` on the callback page.
 * @returns The answer, or `null` when it has no `state`.
 */
export function parseLinkCallback(search: string): LinkCallback | null {
  const params = new URLSearchParams(search);
  const state = params.get("state")?.trim() ?? "";
  if (!state) return null;
  return {
    code: params.get("code")?.trim() ?? "",
    state,
    error: params.get("error")?.trim() || null,
  };
}

/**
 * The words for a refused link request.
 *
 * @param error - What the request threw.
 * @param fallback - Copy when nothing more specific applies.
 * @returns Copy for an inline error.
 */
export function linkErrorMessage(error: unknown, fallback: string): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case "not_linkable":
        return error.message || "That library can't be linked from here now.";
      case "origin_mismatch":
      case "fingerprint_unconfirmed":
      case "library_key_changed":
        return "The library's address now answers as another server. Ask whoever runs this branch to check it.";
      case "already_linked":
        return "Your account is already linked to that library. Unlink it first.";
      case "join_expired":
        return "This link took too long or was already used. Start again.";
      case "denied":
        return "You did not approve the link on the library.";
      case "refused":
        return "The library refused the link: it was already used or took too long. Start again.";
      case "unreachable":
        return "The library couldn't be reached. Try again later.";
      case "user_required":
        return "Sign in as a patron to link your account.";
      case "not_found":
        return "Your account isn't linked to that library.";
      default:
        return error.message || fallback;
    }
  }
  return error instanceof Error && error.message ? error.message : fallback;
}

/** How a failed link redeem ended, for the callback page. */
export interface LinkRedeemOutcome {
  /** No answer came (a network failure, or the daemon's 504 deadline). */
  lost: boolean;
  /** The same code may be sent again. */
  retry: boolean;
  /**
   * This try or an earlier one got no answer, so the library may already
   * be linked.
   */
  unknown: boolean;
}

/**
 * Classifies a failed link redeem.
 *
 * A request with no answer, or one the daemon's own deadline cut off
 * (504), may have linked the library and used the code: the outcome is
 * unknown at once, it can be tried again, and no later answer short of
 * success settles it: neither a refusal nor a check the library could
 * not make yet.
 *
 * @param error - What the redeem threw.
 * @param earlierLost - Whether an earlier try on this page got no answer.
 * @returns The outcome.
 */
export function linkRedeemOutcome(error: unknown, earlierLost: boolean): LinkRedeemOutcome {
  const lost = !(error instanceof ApiError) || error.status === 504;
  const retry = lost || clerkCallbackRetryable(error);
  return { lost, retry, unknown: lost || earlierLost };
}
