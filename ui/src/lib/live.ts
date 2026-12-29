/**
 * The daemon's live socket, `GET /api/live`.
 *
 * One WebSocket per page tells the SPA which topics changed; panels then
 * re-read their ordinary routes. The socket carries topic names only: no
 * rows, ids or secrets. While it is down (connecting, refused, daemon
 * restarting) panels fall back to their old polling timers, so nothing goes
 * stale for longer than it used to.
 *
 * In the desktop window, whose custom scheme cannot carry a WebSocket, the
 * same frames come over the window shell's channel instead (see
 * `desktopLive.ts`).
 */

import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import { isDesktopWindow } from "@/lib/desktop";
import { openDesktopLive, tauriBridge } from "@/lib/desktopLive";

/** Subprotocol the daemon speaks on `/api/live`. */
export const LIVE_SUBPROTOCOL = "bookclerk-live.v1";

/** Path of the live socket. */
export const LIVE_PATH = "/api/live";

/** Close code the daemon sends when the session ends or is refused. */
export const CLOSE_UNAUTHORIZED = 4401;

/** First reconnect delay. */
export const BACKOFF_MIN_MS = 1_000;

/** Longest reconnect delay. */
export const BACKOFF_MAX_MS = 30_000;

/** What the daemon reports changes for. */
export type LiveTopic =
  | "library"
  | "jobs"
  | "deliveries"
  | "nodes"
  | "config"
  | "consents"
  | "libraries"
  | "users"
  | "discover"
  | "playback"
  | "notifications"
  | "accounts"
  | "theme";

/**
 * How far each topic had come when the daemon answered: an opaque text per
 * topic that is another one after every change.
 */
export type LiveMarks = ReadonlyMap<string, string>;

/** Response header `GET /api/auth/me` carries its {@link LiveMarks} in. */
export const LIVE_MARKS_HEADER = "bookclerk-live-marks";

/**
 * Reads the {@link LIVE_MARKS_HEADER} header, `topic=mark` pairs between
 * commas.
 *
 * @param header - The header's value, or `null` when the answer has none.
 * @returns The marks; a pair that does not parse is left out, so its topic
 *   counts as changed.
 */
export function parseLiveMarks(header: string | null): LiveMarks {
  const marks = new Map<string, string>();
  for (const pair of (header ?? "").split(",")) {
    const [topic, mark] = pair.trim().split("=");
    if (topic && mark) marks.set(topic, mark);
  }
  return marks;
}

/** Connection state of a {@link LiveClient}. */
export type LiveState = "idle" | "connecting" | "open" | "closed";

/** The part of `WebSocket` the client uses. */
export interface LiveSocket {
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: ((event: { code: number }) => void) | null;
  onerror: ((event: unknown) => void) | null;
  close(code?: number): void;
}

/** What a {@link LiveClient} needs from its environment (swapped in tests). */
export interface LiveEnv {
  /** Page location the socket URL is built from. */
  location: { protocol: string; host: string };
  /** Opens a socket. */
  connect(url: string, protocol: string): LiveSocket;
  /** A number in `[0, 1)` for reconnect jitter. */
  random(): number;
}

/**
 * The socket URL for a page location: `wss:` under `https:`, else `ws:`,
 * on the page's own host (the daemon, or the Vite dev proxy).
 *
 * @param location - The page's protocol and host.
 * @returns The `/api/live` URL.
 */
export function liveUrl(location: { protocol: string; host: string }): string {
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  return `${scheme}//${location.host}${LIVE_PATH}`;
}

/**
 * Reconnect delay after `attempt` failed connections in a row: doubling
 * from {@link BACKOFF_MIN_MS} up to {@link BACKOFF_MAX_MS}, with the upper
 * half jittered so a restarted daemon is not hit by every tab at once.
 *
 * @param attempt - Failed connections so far (0 for the first retry).
 * @param random - A number in `[0, 1)`.
 * @returns The delay in milliseconds.
 */
export function backoffDelay(attempt: number, random: number): number {
  const ceiling = Math.min(BACKOFF_MAX_MS, BACKOFF_MIN_MS * 2 ** Math.max(0, attempt));
  return Math.round(ceiling / 2 + (ceiling / 2) * random);
}

/**
 * Parses a daemon frame.
 *
 * @param data - The message payload.
 * @returns The frame, or `null` for anything unexpected.
 */
function parseFrame(
  data: unknown,
): { type: "hello" | "changed"; topics: LiveTopic[]; marks: LiveMarks } | null {
  if (typeof data !== "string") return null;
  try {
    const body = JSON.parse(data) as {
      v?: unknown;
      type?: unknown;
      topics?: unknown;
      marks?: unknown;
    };
    if (body.v !== 1 || (body.type !== "hello" && body.type !== "changed")) return null;
    if (!Array.isArray(body.topics)) return null;
    const topics = body.topics.filter((topic): topic is LiveTopic => typeof topic === "string");
    const marks = new Map<string, string>();
    for (const [topic, mark] of Object.entries(body.marks ?? {})) {
      if (typeof mark === "string") marks.set(topic, mark);
    }
    return { type: body.type, topics, marks };
  } catch {
    return null;
  }
}

type Subscriber = { topics: ReadonlySet<LiveTopic>; onChange: (topics: LiveTopic[]) => void };

/**
 * One shared connection to `/api/live`. It connects when the first
 * subscriber arrives, reconnects with backoff while anyone listens, and
 * closes when the last one leaves.
 */
export class LiveClient {
  private readonly env: LiveEnv;
  private readonly subscribers = new Set<Subscriber>();
  private readonly stateListeners = new Set<(state: LiveState) => void>();
  private socket: LiveSocket | null = null;
  private retry: ReturnType<typeof setTimeout> | null = null;
  private failures = 0;
  private current: LiveState = "idle";
  /** What the page knew before its panels read; spent on the first hello. */
  private known: LiveMarks | null = null;
  /** Topics the first hello left alone because the panels had read them. */
  private spared: LiveTopic[] = [];
  /** Whether a panel has ever listened here. */
  private listened = false;

  /**
   * @param env - Location, socket factory, and jitter source.
   */
  constructor(env: LiveEnv) {
    this.env = env;
  }

  /**
   * The connection state.
   *
   * @returns The current state.
   */
  get state(): LiveState {
    return this.current;
  }

  /**
   * Takes the marks the daemon sent with an answer the page waited for
   * before it showed any panel. Every panel then reads later than the marks,
   * so the first hello needs to refresh only topics whose mark differs. Marks
   * that come once a panel has listened say nothing about when that panel
   * read, and are ignored.
   *
   * @param marks - The daemon's marks, from {@link parseLiveMarks}.
   */
  knownBefore(marks: LiveMarks) {
    if (!this.listened) this.known = marks;
  }

  /**
   * Notes that a read of the library failed. The first hello leaves alone
   * what did not change, on the ground that the panels have just read it; the
   * panel behind this read did not. Panels are then refreshed as if the
   * daemon had sent no marks: at the first hello, or now when it has passed.
   * That happens once, so a server that keeps failing is not asked in a loop.
   */
  readFailed() {
    this.known = null;
    const spared = this.spared;
    this.spared = [];
    if (spared.length > 0) this.dispatch(spared);
  }

  /**
   * Calls `onChange` with the changed topics among `topics` until the
   * returned function is called.
   *
   * @param topics - Topics to hear about.
   * @param onChange - Called with the changed topics this subscriber asked for.
   * @returns Unsubscribe.
   */
  subscribe(topics: readonly LiveTopic[], onChange: (topics: LiveTopic[]) => void): () => void {
    const subscriber: Subscriber = { topics: new Set(topics), onChange };
    this.subscribers.add(subscriber);
    this.listened = true;
    if (!this.socket && !this.retry) this.open();
    return () => {
      this.subscribers.delete(subscriber);
      if (this.subscribers.size === 0) this.shutdown();
    };
  }

  /**
   * Calls `listener` on every state change until the returned function is called.
   *
   * @param listener - Receives the new state.
   * @returns Unsubscribe.
   */
  onState(listener: (state: LiveState) => void): () => void {
    this.stateListeners.add(listener);
    return () => this.stateListeners.delete(listener);
  }

  private setState(next: LiveState) {
    if (next === this.current) return;
    this.current = next;
    for (const listener of [...this.stateListeners]) listener(next);
  }

  private dispatch(topics: LiveTopic[]) {
    for (const subscriber of [...this.subscribers]) {
      const mine = topics.filter((topic) => subscriber.topics.has(topic));
      if (mine.length > 0) subscriber.onChange(mine);
    }
  }

  private open() {
    this.retry = null;
    this.setState("connecting");
    let socket: LiveSocket;
    try {
      socket = this.env.connect(liveUrl(this.env.location), LIVE_SUBPROTOCOL);
    } catch {
      this.scheduleRetry(false);
      return;
    }
    this.socket = socket;
    socket.onmessage = (event) => {
      if (this.socket !== socket) return;
      const frame = parseFrame(event.data);
      if (!frame) return;
      if (frame.type === "hello") {
        this.failures = 0;
        this.setState("open");
        // The daemon's baseline is read just before `hello`: a change that
        // landed after a panel's own read but before the baseline (or while
        // the socket was down) is never announced, so a hello counts as a
        // change to the topics it advertises. Only the page's first one can
        // tell what did not change since before the panels read.
        const known = this.known;
        this.known = null;
        const same = (topic: LiveTopic) => {
          const before = known?.get(topic);
          return before !== undefined && before === frame.marks.get(topic);
        };
        this.spared = frame.topics.filter(same);
        this.dispatch(frame.topics.filter((topic) => !same(topic)));
        return;
      }
      this.dispatch(frame.topics);
    };
    socket.onclose = (event) => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.scheduleRetry(event.code === CLOSE_UNAUTHORIZED);
    };
    socket.onerror = () => {
      // A close event follows; it schedules the retry.
    };
  }

  private scheduleRetry(unauthorized: boolean) {
    this.setState("closed");
    if (this.subscribers.size === 0) return;
    // Signed out: the panels' own requests notice and sign the page out;
    // keep trying only slowly in case the session comes back.
    const delay = unauthorized ? BACKOFF_MAX_MS : backoffDelay(this.failures, this.env.random());
    this.failures += 1;
    this.retry = setTimeout(() => this.open(), delay);
  }

  private shutdown() {
    if (this.retry) clearTimeout(this.retry);
    this.retry = null;
    const socket = this.socket;
    this.socket = null;
    socket?.close(1000);
    this.failures = 0;
    this.setState("idle");
  }
}

let shared: LiveClient | null = null;

/**
 * The page's shared {@link LiveClient}.
 *
 * @returns The client, created on first use.
 */
export function liveClient(): LiveClient {
  const bridge = isDesktopWindow() ? tauriBridge() : null;
  shared ??= new LiveClient({
    location: window.location,
    connect: (url, protocol) => {
      // The desktop window: the shell's channel instead of a socket.
      if (bridge) return openDesktopLive(bridge);
      const socket = new WebSocket(url, protocol);
      // The client assigns its handlers right after; this adapter only
      // narrows the DOM event types to what it reads.
      const adapter: LiveSocket = {
        onmessage: null,
        onclose: null,
        onerror: null,
        close: (code) => socket.close(code),
      };
      socket.onmessage = (event) => adapter.onmessage?.({ data: event.data });
      socket.onclose = (event) => adapter.onclose?.({ code: event.code });
      socket.onerror = (event) => adapter.onerror?.(event);
      return adapter;
    },
    random: Math.random,
  });
  return shared;
}

/**
 * Tells the page's client that a read failed ({@link LiveClient.readFailed});
 * nothing when no panel has asked for one yet.
 */
export function noteReadFailed() {
  shared?.readFailed();
}

/** How {@link watchLive} refreshes. */
export interface LiveRefreshOptions {
  /** Poll interval while the socket is not open; 0 for none. */
  pollMs: number;
  /**
   * Poll interval while it is open, for what changes without a row
   * changing (a node going quiet, presence ageing). Omitted: no polling
   * while open.
   */
  openPollMs?: number;
}

/** How many times as long as a refresh took it is left alone afterwards. */
const REST_TIMES = 4;

/** Longest a refresh is left alone, however slow the server is. */
export const REST_MAX_MS = 10_000;

/** A refresh with no answer by now no longer holds up the next one. */
export const REFRESH_LOST_MS = 30_000;

/**
 * Paces refreshes that live updates ask for by how fast the server answers.
 *
 * A job that writes rows changes a topic many times a minute, and each change
 * asks for the panel's routes again. On a small server those reads take
 * longer than the next change takes to arrive, so they would pile up behind
 * the page the reader is waiting for. Here one refresh runs at a time and
 * then rests {@link REST_TIMES} times as long as it took, up to
 * {@link REST_MAX_MS}; whatever changed meanwhile is read by one refresh
 * when the rest ends. A fast server is asked at once, as before.
 *
 * @param refresh - Re-reads the panel's routes. Its promise covers those
 *   reads only: a lookup at a store that it starts would delay the next
 *   refresh. One that returns nothing is over at once and never waits.
 * @returns `ask` to refresh now or as soon as the pace allows, and `stop` to
 *   drop a waiting refresh.
 */
export function paced(refresh: () => void | Promise<void>): { ask: () => void; stop: () => void } {
  let busy = false;
  let waiting = false;
  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const after = (ms: number, then: () => void) => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      then();
    }, ms);
  };
  const ready = () => {
    busy = false;
    if (waiting && !stopped) run();
  };
  const run = () => {
    waiting = false;
    const answer = refresh();
    if (!answer) return;
    busy = true;
    const started = Date.now();
    let over = false;
    const end = () => {
      if (over || stopped) return;
      over = true;
      after(Math.min(REST_MAX_MS, (Date.now() - started) * REST_TIMES), ready);
    };
    after(REFRESH_LOST_MS, end);
    answer.then(end, end);
  };
  return {
    ask: () => {
      if (busy) waiting = true;
      else run();
    },
    stop: () => {
      stopped = true;
      if (timer) clearTimeout(timer);
    },
  };
}

/**
 * Calls `refresh` when one of `topics` changes, and polls on a timer
 * while the socket is down (and, with `openPollMs`, while it is up).
 *
 * @param client - The live client.
 * @param topics - Topics that should trigger a refresh.
 * @param refresh - Re-reads the panel's routes.
 * @param options - Poll intervals.
 * @returns Stops watching.
 */
export function watchLive(
  client: LiveClient,
  topics: readonly LiveTopic[],
  refresh: () => void,
  options: LiveRefreshOptions,
): () => void {
  let timer: ReturnType<typeof setInterval> | null = null;
  let every: number | undefined;
  const schedule = (state: LiveState) => {
    const ms = state === "open" ? options.openPollMs : options.pollMs;
    // Connecting, closed and idle share one cadence: retries that flap
    // between them must not keep restarting (and so starving) the timer.
    if (ms === every && (timer || !ms)) return;
    if (timer) clearInterval(timer);
    timer = null;
    every = ms;
    if (ms && ms > 0) timer = setInterval(refresh, ms);
  };
  const stopState = client.onState(schedule);
  const unsubscribe = client.subscribe(topics, () => refresh());
  schedule(client.state);
  return () => {
    stopState();
    unsubscribe();
    if (timer) clearInterval(timer);
  };
}

/**
 * React binding of {@link watchLive} on the shared client. `refresh` may
 * change between renders without reconnecting. A slow server is asked less
 * often ({@link paced}).
 *
 * It does not make the panel's first read: a socket that opens skips the
 * topics that did not change since the page asked who is signed in, so the
 * panel reads for itself when it mounts (`useLoad`).
 *
 * @param topics - Topics that should trigger a refresh.
 * @param refresh - Re-reads the panel's routes.
 * @param options - Poll intervals, and `enabled` (default true).
 * @returns The socket state, for a status hint.
 */
export function useLiveRefresh(
  topics: readonly LiveTopic[],
  refresh: () => void | Promise<void>,
  options: LiveRefreshOptions & { enabled?: boolean },
): LiveState {
  const latest = useRef(refresh);
  useEffect(() => {
    latest.current = refresh;
  }, [refresh]);
  const enabled = options.enabled ?? true;
  // The shared client's state, read straight from it (idle while disabled).
  const subscribeState = useCallback(
    (onChange: () => void) => (enabled ? liveClient().onState(onChange) : () => {}),
    [enabled],
  );
  const state = useSyncExternalStore(subscribeState, () => (enabled ? liveClient().state : "idle"));
  const key = [...topics].sort().join(",");
  const { pollMs, openPollMs } = options;
  // One pace for as long as the panel is shown. An answer can change the
  // intervals or disable the watch below; a change that arrived while it was
  // on its way must still be read.
  const pace = useRef<ReturnType<typeof paced> | null>(null);
  useEffect(() => {
    const own = paced(() => latest.current());
    pace.current = own;
    return own.stop;
  }, []);
  useEffect(() => {
    if (!enabled) return;
    return watchLive(
      liveClient(),
      key.split(",").filter(Boolean) as LiveTopic[],
      () => pace.current?.ask(),
      { pollMs, openPollMs },
    );
  }, [enabled, key, pollMs, openPollMs]);
  return state;
}
