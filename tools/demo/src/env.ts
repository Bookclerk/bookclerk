// The demo Worker's bindings, as wrangler.toml and the deploy workflow
// declare them.

import type { LiveStatus } from "./live.ts";
import type { UsageService } from "./usage.ts";

/** What the Worker asks of a visitor's `VisitorSession` object over RPC. */
/** The visitor's portal session as the Worker hands it to the browser. */
export type PortalHandoff = {
  /** bookclerkd's `bookclerk_portal_session` cookie value. */
  value: string;
  /** The demo session's hard stop, Unix seconds: the cookie lasts until then. */
  endsAt: number;
};

export interface SessionApi {
  /**
   * Records a new session and boots its container.
   *
   * @param params - Session id, hard stop (Unix seconds), image version
   *   and the demo's origin.
   */
  open(params: { id: string; endsAt: number; version: string; origin: string }): Promise<void>;
  /**
   * Where the session is.
   *
   * @returns State, hard stop (Unix seconds), seconds left and image version.
   */
  status(): Promise<LiveStatus>;
  /**
   * The visitor's bookclerkd portal session, once signed in, with the
   * session's hard stop so the browser keeps the cookie exactly as long.
   *
   * @returns The session cookie value and hard stop, or null.
   */
  portalSession(): Promise<PortalHandoff | null>;
  /**
   * Ends the session: signs the visitor out of the stores and stops the VM.
   *
   * @param reason - Why (`visitor`, `restart`, `sweep`, ...).
   * @returns How many store accounts were revoked and how many failed.
   */
  end(reason: string): Promise<{ revoked: number; failed: number }>;
  /**
   * Forwards one request to the visitor's container, or, for
   * `/_demo/live` (live.ts), opens the live status WebSocket.
   *
   * @param request - Request to forward.
   * @returns bookclerkd's answer, or the WebSocket upgrade.
   */
  fetch(request: Request): Promise<Response>;
}

/**
 * The `SESSIONS` Durable Object namespace, as far as the Worker uses it.
 * Cloudflare's `DurableObjectNamespace<VisitorSession>` satisfies it.
 */
export interface SessionNamespace {
  /**
   * The id of the object with a given name.
   *
   * @param name - Session id.
   * @returns Object id.
   */
  idFromName(name: string): DurableObjectId;
  /**
   * The stub for an object.
   *
   * @param id - Object id from `idFromName`.
   * @returns RPC stub.
   */
  get(id: DurableObjectId): SessionApi;
}

/**
 * The Worker's bindings. Secrets and vars are optional: the Worker checks
 * them (`configured`, `limitsFrom`) and refuses or falls back without them.
 */
export interface Env {
  /** Sessions, the daily budget and rate counters. */
  DB: D1Database;
  /** One `VisitorSession` object (and container) per visitor. */
  SESSIONS: SessionNamespace;
  /** Sessions already open when the scheduling policy changed. */
  LEGACY_SESSIONS?: SessionNamespace;
  /** HMAC key naming sessions and hashing addresses (secret). */
  SESSION_KEY?: string;
  /** Turnstile widget site key (secret). */
  TURNSTILE_SITE_KEY?: string;
  /** Turnstile widget secret (secret). */
  TURNSTILE_SECRET?: string;
  /** Image version shown in the banner. */
  DEMO_VERSION?: string;
  /** `https://` URL of the project website, linked from the demo's pages. */
  SITE_URL?: string;
  /**
   * `https://` origin of the diagnostics collector. When set, each
   * visitor's copy sends problem reports there (`diagnostics.share_reports`);
   * without it, the copies send none.
   */
  DIAGNOSTICS_URL?: string;
  /**
   * The diagnostics Worker's `DemoRuns` entrypoint (a service binding).
   * When bound, each run's start, ready and stop are reported there for
   * the dashboard's live use and trends (src/usage.ts); without it nothing
   * is sent.
   */
  USAGE?: UsageService;
  /**
   * Discord webhook URL (secret). When set, each new session posts one
   * alert there with the visitor's country and languages (src/alerts.ts);
   * without it nothing is sent.
   */
  DISCORD_WEBHOOK_URL?: string;
  /** Most Discord alerts per UTC hour, as decimal text; 0 turns them off. */
  DISCORD_ALERTS_PER_HOUR?: string;
  /** Sessions that may run at once, as decimal text. */
  MAX_LIVE_SESSIONS?: string;
  /** Visitor-hours per UTC day, as decimal text. */
  DAILY_BUDGET_HOURS?: string;
  /** Hard length of one session in minutes, as decimal text. */
  SESSION_MINUTES?: string;
  /** New sessions per address per UTC hour, as decimal text. */
  SESSIONS_PER_HOUR?: string;
  /** Store sign-in attempts per session, as decimal text. */
  SIGNINS_PER_SESSION?: string;
  /** Store sign-in attempts per address per UTC day, as decimal text. */
  SIGNINS_PER_DAY?: string;
}
