// One demo session: a Cloudflare Container running the demo image, owned by
// the Durable Object Cloudflare pairs with it. The object starts bookclerkd
// with a fresh operator token, which it uses only to set the host up and
// sign the visitor in, forwards the visitor's requests as the visitor,
// and on every way a session ends (Start over, 10 minutes idle, the hard
// stop, the sweep) signs their store accounts out before destroying the VM.
// The VM's disk is ephemeral, so destroying it deletes the library,
// master.key and every token with it. A VM that stops on its own (a crash,
// or the platform stopping it) ends the session too: the object never lets
// a request start a new VM in its place, because a new VM would hold an
// empty library that knows nothing of the visitor. The object also pushes the session's
// status to the visitor's open pages over WebSockets (live.ts).

import { Container } from "@cloudflare/containers";
import type { Env, PortalHandoff, SessionApi } from "./env.ts";
import { finish, recordStartup } from "./limits.ts";
import { timed } from "./timing.ts";
import { readyEvent, reportRun, stopEvent } from "./usage.ts";
import {
  type ContainerCall,
  enableDemoPlugins,
  followPortalSession,
  liveVisitorSession,
  randomHex,
  signInVisitor,
  signOutStores,
  type VisitorSessions,
  waitForHealth,
  prepareShelves,
} from "./lifecycle.ts";
import {
  CLOSE_TOO_MANY,
  diagnosticsEnv,
  forwarding,
  isOver,
  LIVE_PATH,
  liveCommand,
  liveStatus,
  type LiveStatus,
  NO_SESSION,
  replyCloseCode,
  type SessionState,
  siteUrl,
  socketsToEvict,
} from "./live.ts";

export type { SessionState } from "./live.ts";

/** bookclerkd's port inside the container (BOOKCLERK_DAEMON_LISTEN in the image). */
const PORT = 8787;

/** Longest wait for bookclerkd to answer /health after the VM starts. */
const BOOT_TIMEOUT_MS = 120_000;

/** Longest wait for each store sign-out request at teardown. */
const SIGN_OUT_TIMEOUT_MS = 10_000;

/** Seconds between attempts to destroy a VM whose destroy failed. */
const DESTROY_RETRY_SECONDS = 60;

/** Attempts to destroy a VM before giving up (about an hour). */
const DESTROY_ATTEMPTS = 60;

/** `WebSocket.readyState` of an open socket. */
const WS_OPEN = 1;

/**
 * What the object keeps in its storage. `secrets` is deleted when the
 * session ends.
 */
export type SessionMeta = {
  /** Session id (the D1 row and this object's name). */
  id: string;
  /** Hard stop, Unix seconds. */
  endsAt: number;
  /** Where the session is. */
  state: SessionState;
  /** Image version shown in the banner. */
  version: string;
  /** The demo's origin (`https://host`), which bookclerkd serves as its `public_origin`. */
  origin: string;
  /**
   * When the visitor pressed Start, in milliseconds. Absent on sessions
   * opened before startup times were recorded.
   */
  openedAt?: number;
};

/** What the object keeps in storage while the session runs. */
type SessionSecrets = Pick<VisitorSessions, "portalSession"> &
  // Absent on sessions opened before the Worker kept one of its own.
  Partial<Pick<VisitorSessions, "storeSession">>;

/** A visitor's container and the object that owns it. */
export class DemoSession extends Container<Env> implements SessionApi {
  /** bookclerkd's port. */
  override defaultPort = PORT;
  /** Idle time before onActivityExpired ends the session. */
  override sleepAfter = "10m";
  /** Store traffic leaves the VM directly; the jail applies each plugin's grants. */
  override enableInternet = true;

  /**
   * Reads the session's metadata.
   *
   * @returns The metadata, if opened.
   */
  async meta(): Promise<SessionMeta | undefined> {
    return this.ctx.storage.get<SessionMeta>("meta");
  }

  /**
   * Updates the session's state.
   *
   * @param state - New state.
   */
  async setState(state: SessionState): Promise<void> {
    const meta = await this.meta();
    if (!meta) return;
    const next = { ...meta, state };
    await this.ctx.storage.put("meta", next);
    this.broadcast(liveStatus(next, Date.now()));
  }

  /**
   * Sends the status to every open page; once the session is over, also
   * closes their sockets.
   *
   * @param status - The status to send.
   */
  broadcast(status: LiveStatus): void {
    const message = this.liveMessage(status);
    for (const ws of this.ctx.getWebSockets()) {
      try {
        ws.send(message);
        if (isOver(status.state)) ws.close(1000, "Session over");
      } catch {
        // A socket that is already closing needs nothing more.
      }
    }
  }

  /**
   * The JSON message a page receives.
   *
   * @param status - The session's status.
   * @returns The status plus the website to link back to.
   */
  liveMessage(status: LiveStatus): string {
    return JSON.stringify({ ...status, siteUrl: siteUrl(this.env) });
  }

  /**
   * Opens a page's live status socket and sends it the status at once.
   * Accepted through the hibernation API, so its messages do not renew
   * the container's idle timer: an open tab does not stop the 10-minute
   * idle end. (The object stays awake anyway while the container runs.)
   *
   * @returns The WebSocket upgrade.
   */
  async openLive(): Promise<Response> {
    const open = this.ctx.getWebSockets().filter((ws) => ws.readyState === WS_OPEN);
    // A visitor with many tabs open gives up the oldest sockets; those tabs
    // fall back to polling rather than reconnecting.
    for (const ws of open.slice(0, socketsToEvict(open.length))) {
      try {
        ws.close(CLOSE_TOO_MANY, "Too many open pages");
      } catch {
        // Already closing.
      }
    }
    const pair = new WebSocketPair();
    const [client, server] = [pair[0], pair[1]];
    this.ctx.acceptWebSocket(server);
    const status = await this.status();
    server.send(this.liveMessage(status));
    if (isOver(status.state)) server.close(1000, "Session over");
    return new Response(null, { status: 101, webSocket: client });
  }

  /**
   * A page's message: "sync" gets the status again; anything else is ignored.
   *
   * @param ws - The page's socket.
   * @param message - What it sent.
   */
  override async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    if (liveCommand(message) === null) return;
    const status = await this.status();
    ws.send(this.liveMessage(status));
    if (isOver(status.state)) ws.close(1000, "Session over");
  }

  /**
   * A page closed its socket: close our end too.
   *
   * @param ws - The page's socket.
   * @param code - Close code the page sent.
   */
  override async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    try {
      ws.close(replyCloseCode(code), "Closed");
    } catch {
      // Already closed.
    }
  }

  /**
   * Opens the session: records it and schedules the boot and the hard stop.
   * Calling it again for an open session does nothing.
   *
   * @param params - Session id, hard stop (Unix seconds), image version and the demo's origin.
   */
  async open(params: {
    id: string;
    endsAt: number;
    version: string;
    origin: string;
  }): Promise<void> {
    if (await this.meta()) return;
    await this.ctx.storage.put("meta", { ...params, state: "starting", openedAt: Date.now() });
    await this.schedule(1, "boot");
    await this.schedule(new Date(params.endsAt * 1000), "expire");
  }

  /**
   * Whether the session is still starting. The session can end while boot
   * waits on the VM (Start over, the hard stop, the sweep); boot then must
   * not bring it back.
   *
   * @returns True while the state is still "starting".
   */
  async stillStarting(): Promise<boolean> {
    return (await this.meta())?.state === "starting";
  }

  /**
   * Starts the VM and signs the visitor in. Scheduled by {@link open}.
   *
   */
  async boot(): Promise<void> {
    const meta = await this.meta();
    if (!meta || meta.state !== "starting") return;
    const operatorToken = randomHex(32);
    try {
      // Host env only: never argv, never forwarded to a plugin guest. The
      // public origin is the demo's own: bookclerkd checks browsers' Origin
      // against it and builds sign-in callbacks from it.
      await this.startAndWaitForPorts({
        ports: PORT,
        startOptions: {
          envVars: {
            BOOKCLERK_OPERATOR_TOKEN: operatorToken,
            BOOKCLERK_AUTH_PASSWORD: randomHex(32),
            BOOKCLERK_INTEGRATIONS_PUBLIC_ORIGIN: meta.origin,
            // Problem reports, so the project hears about the demo's bugs.
            ...diagnosticsEnv(this.env),
          },
        },
        cancellationOptions: { portReadyTimeoutMS: BOOT_TIMEOUT_MS },
      });
      const call: ContainerCall = (path, init) =>
        this.containerFetch(`http://container${path}`, init, PORT);
      if (await this.stillStarting()) {
        await waitForHealth(call, { timeoutMs: BOOT_TIMEOUT_MS, intervalMs: 1000 });
      }
      if (await this.stillStarting()) await enableDemoPlugins(call, operatorToken);
      const sessions = (await this.stillStarting())
        ? await signInVisitor(call, operatorToken)
        : null;
      if (sessions !== null && (await this.stillStarting())) {
        // Discover is where a signed-in visitor lands: build their shelves
        // now so the page opens full. Never fails the start.
        await prepareShelves(call, sessions.portalSession, meta.id);
      }
      if (sessions === null || !(await this.stillStarting())) {
        // Ended meanwhile: close() may have run before the VM was up, so
        // make sure it is gone. The end is already recorded.
        await this.retryDestroy(0);
        return;
      }
      // The operator token is not kept: from here on bookclerkd sees only
      // the visitor's own sessions.
      await this.ctx.storage.put<SessionSecrets>("secrets", sessions);
      await this.setState("ready");
      if (meta.openedAt !== undefined) {
        // Only feeds the pages' estimate: a failure here must not reach the
        // catch below, which tears a session down.
        const recorded = await recordStartup(this.env.DB, {
          id: meta.id,
          seconds: (Date.now() - meta.openedAt) / 1000,
        }).catch((err: unknown) => {
          console.error(
            `demo session ${meta.id} could not record its startup time: ${String(err)}`,
          );
          return null;
        });
        await reportRun(this.env, readyEvent(recorded));
      }
    } catch (err) {
      if (!(await this.stillStarting())) {
        await this.retryDestroy(0);
        return;
      }
      console.error(`demo session ${meta.id} failed to start: ${String(err)}`);
      await this.setState("failed");
      await this.close("failed", { revoked: 0, failed: 0 });
    }
  }

  /**
   * Where the session is, for the waiting page and the banner.
   *
   */
  async status(): Promise<LiveStatus> {
    const meta = await this.meta();
    return meta ? liveStatus(meta, Date.now()) : NO_SESSION;
  }

  /**
   * The check {@link portalSession} has running, shared by the requests a
   * page sends at once, so they sign the visitor in again only once.
   */
  private handoff: Promise<PortalHandoff | null> | null = null;

  /**
   * The visitor's portal session, handed to their browser on entry and
   * again whenever the browser has lost it. One that has ended is replaced
   * first.
   *
   * @returns The session and the hard stop when ready; otherwise null.
   */
  async portalSession(): Promise<PortalHandoff | null> {
    this.handoff ??= this.checkedPortalSession().finally(() => {
      this.handoff = null;
    });
    return this.handoff;
  }

  /**
   * Reads the kept portal session and replaces it when it has ended.
   *
   * @returns The session and the hard stop when ready; otherwise null.
   */
  private async checkedPortalSession(): Promise<PortalHandoff | null> {
    const meta = await this.meta();
    if (meta?.state !== "ready") return null;
    const secrets = await this.ctx.storage.get<SessionSecrets>("secrets");
    if (!secrets) return null;
    let value = secrets.portalSession;
    // Asking a stopped VM would start a new, empty one.
    if (this.vmRunning()) {
      try {
        value = await liveVisitorSession(
          (path, init) => this.containerFetch(`http://container${path}`, init, PORT),
          value,
        );
      } catch (err) {
        console.error(`demo session ${meta.id} could not check its sign-in: ${String(err)}`);
      }
      // Read again: the session may have ended meanwhile, or the browser got
      // another one, which counts for more than the one checked here.
      const kept = await this.ctx.storage.get<SessionSecrets>("secrets");
      if (!kept) return null;
      if (kept.portalSession !== secrets.portalSession) {
        value = kept.portalSession;
      } else if (value !== kept.portalSession) {
        await this.ctx.storage.put<SessionSecrets>("secrets", { ...kept, portalSession: value });
      }
    }
    return { value, endsAt: meta.endsAt };
  }

  /**
   * Forwards a visitor's request to bookclerkd as is.
   *
   * The Worker has already checked the route and stripped every credential
   * but the visitor's portal session, so bookclerkd authorizes the request
   * as the visitor's Owner account, never as the operator.
   *
   * @param request - Request from the Worker.
   * @returns bookclerkd's answer, or 503 when the session
   *   is not running.
   */
  override async fetch(request: Request): Promise<Response> {
    // The Worker answers every /_demo/ path itself and forwards none, so
    // this path only ever comes from its own live status route.
    if (
      new URL(request.url).pathname === LIVE_PATH &&
      request.headers.get("Upgrade")?.toLowerCase() === "websocket"
    ) {
      return this.openLive();
    }
    const meta = await this.meta();
    const secrets =
      meta?.state === "ready" ? await this.ctx.storage.get<SessionSecrets>("secrets") : undefined;
    let state = meta?.state;
    switch (forwarding(state, secrets !== undefined, this.vmRunning())) {
      case "forward":
        // containerFetch would start a new VM if this one stopped meanwhile;
        // that race is as short as the check above.
        return timed("container", async () => {
          const answer = await this.containerFetch(request, PORT);
          await this.followSession(answer.headers.getSetCookie());
          return answer;
        });
      case "lost":
        await this.lost();
        state = (await this.meta())?.state;
        break;
      case "not-running":
        break;
    }
    // The Worker turns this into the waiting page or the ended page.
    return Response.json(
      { error: "This demo session is not running." },
      { status: 503, headers: { "X-Demo-State": state ?? "none" } },
    );
  }

  /**
   * Keeps the portal session a forwarded answer gave the visitor's browser,
   * so {@link portalSession} never hands back one that has ended.
   *
   * @param setCookies - The answer's `Set-Cookie` values.
   */
  private async followSession(setCookies: string[]): Promise<void> {
    if (setCookies.length === 0) return;
    // Read again: the session may have ended while the container answered,
    // and its forgotten secrets must stay forgotten.
    const kept = await this.ctx.storage.get<SessionSecrets>("secrets");
    const next = kept && followPortalSession(kept, setCookies);
    if (next) await this.ctx.storage.put<SessionSecrets>("secrets", next);
  }

  /**
   * Whether the session's VM is running, as the runtime sees it.
   *
   * @returns True while the VM runs.
   */
  vmRunning(): boolean {
    return this.ctx.container?.running ?? false;
  }

  /**
   * Ends the session: signs store accounts out, destroys the VM, records it.
   *
   * @param reason - Why: visitor, idle, time or sweep.
   * @returns Accounts signed out
   *   and failed sign-outs (zeros when it had already ended).
   */
  async end(reason: string): Promise<{ revoked: number; failed: number }> {
    const meta = await this.meta();
    if (!meta || meta.state === "ending" || meta.state === "ended" || meta.state === "failed") {
      return { revoked: 0, failed: 0 };
    }
    const wasReady = meta.state === "ready";
    await this.setState("ending");
    let result = { revoked: 0, failed: 0 };
    const secrets = await this.ctx.storage.get<SessionSecrets>("secrets");
    // Only a running VM can sign the stores out: asking a stopped one
    // would start a new, empty VM just to be refused.
    if (wasReady && secrets && this.vmRunning()) {
      const call: ContainerCall = (path, init) =>
        this.containerFetch(`http://container${path}`, init, PORT);
      result = await signOutStores(
        call,
        secrets.storeSession ?? secrets.portalSession,
        SIGN_OUT_TIMEOUT_MS,
        meta.origin,
      );
    }
    await this.close(reason, result);
    return result;
  }

  /**
   * Destroys the VM, forgets the secrets and writes the session's end to D1.
   *
   * @param reason - Why the session ended.
   * @param result - Sign-out counts.
   */
  async close(reason: string, result: { revoked: number; failed: number }): Promise<void> {
    const meta = await this.meta();
    await this.ctx.storage.delete("secrets");
    if (meta && meta.state !== "failed") await this.setState("ended");
    await this.retryDestroy(0);
    if (meta) {
      const now = Math.floor(Date.now() / 1000);
      const ended = await finish(this.env.DB, {
        id: meta.id,
        now,
        reason,
        revoked: result.revoked,
        failed: result.failed,
      });
      await reportRun(this.env, stopEvent(ended, now, reason));
    }
  }

  /**
   * Destroys the VM; when that fails, tries again every minute for about an
   * hour, so a platform hiccup cannot leave a visitor's VM (and the tokens
   * on its disk) running after the session ended.
   *
   * @param attempt - Attempts made before this one.
   */
  async retryDestroy(attempt: number): Promise<void> {
    try {
      await this.destroy();
    } catch (err) {
      const id = (await this.meta())?.id;
      console.error(`demo session ${id} destroy attempt ${attempt + 1} failed: ${String(err)}`);
      if (attempt + 1 < DESTROY_ATTEMPTS)
        await this.schedule(DESTROY_RETRY_SECONDS, "retryDestroy", attempt + 1);
    }
  }

  /** The hard stop, scheduled by {@link open}. */
  async expire(): Promise<void> {
    await this.end("time");
  }

  /** Ten minutes without a request: end the session rather than just sleep. */
  override async onActivityExpired(): Promise<void> {
    await this.end("idle");
  }

  /**
   * The VM stopped. When that was not teardown (a crash, or the platform
   * stopping it), the stores cannot be signed out any more; record it.
   *
   */
  override async onStop(): Promise<void> {
    await this.lost();
  }

  /**
   * The runtime lost track of the VM without an exit code, which it reports
   * here instead of through {@link onStop}. A ready session's VM is gone,
   * so the session ends; while it starts, {@link boot} handles the failure.
   *
   * @param error - What the runtime reported.
   */
  override async onError(error: unknown): Promise<void> {
    const meta = await this.meta();
    console.error(`demo session ${meta?.id} container error: ${String(error)}`);
    if (meta?.state === "ready" && !this.vmRunning()) await this.lost();
  }

  /**
   * Ends a session whose VM stopped on its own: forgets the secrets,
   * records the end as "stopped" and tells the open pages. Does nothing
   * once the session is ending or over.
   */
  async lost(): Promise<void> {
    const meta = await this.meta();
    if (meta && (meta.state === "ready" || meta.state === "starting")) {
      await this.ctx.storage.delete("secrets");
      await this.setState("ended");
      const now = Math.floor(Date.now() / 1000);
      const ended = await finish(this.env.DB, {
        id: meta.id,
        now,
        reason: "stopped",
        revoked: 0,
        failed: 0,
      });
      await reportRun(this.env, stopEvent(ended, now, "stopped"));
    }
  }
}
