// One sign-in session, kept by a Durable Object named by its session id.
//
// A session moves through four phases: `registered` (the library asked for
// it), `started` (a browser pressed Continue and holds the session cookie),
// `claimed` (Hardcover's callback reached the relay from that browser), and
// for pickup sessions `ready` (the sealed code waits for the library). A
// redirect session ends at `claimed`; a pickup session ends when the library
// fetches the code. Every session is deleted 10 minutes after it was
// registered, by the object's alarm, whatever phase it reached.
//
// The rules live in SessionBook, over a small storage interface, so the
// tests drive them without a Durable Object; LinkSession is the object
// itself, which only forwards to it.

import { DurableObject } from "cloudflare:workers";

import type { Registration } from "./requests.ts";

/** How long a session lives after registration, in milliseconds. */
export const SESSION_TTL_MS = 10 * 60 * 1000;

/** The least time between two pickup polls of one session, in milliseconds. */
export const POLL_INTERVAL_MS = 2000;

/** A stored session. */
export interface SessionRecord {
  /** The session id, which is also the OAuth state. */
  readonly id: string;
  /** What the library registered. Pickup keys are stored as plain arrays. */
  readonly registration: StoredRegistration;
  /** SHA-256 of the pickup secret, base64url; empty for redirect sessions. */
  readonly pickupSecretHash: string;
  /** When the session ends, in Unix milliseconds. */
  readonly expiresAt: number;
  /** Where the session is. */
  readonly phase: "registered" | "started" | "claimed" | "ready";
  /** SHA-256 of the browser's session cookie, base64url, from `started` on. */
  readonly browserHash?: string;
  /** The sealed pickup message, in `ready`. */
  readonly sealed?: string;
  /** When the library last polled, in Unix milliseconds. */
  readonly lastPoll?: number;
}

/** A registration in the form structured clone keeps. */
export type StoredRegistration = Omit<Registration, "mode"> & {
  /** Delivery mode, with the pickup key as a plain number array. */
  readonly mode:
    | {
        /** Redirect mode. */
        readonly kind: "redirect";
        /** Where the browser goes. */
        readonly returnUrl: string;
      }
    | {
        /** Pickup mode. */
        readonly kind: "pickup";
        /** The library's public key bytes. */
        readonly pickupKey: readonly number[];
      };
};

/** The part of Durable Object storage a session uses. */
export interface SessionStorage {
  /** Reads a value. */
  get<T>(key: string): Promise<T | undefined>;
  /** Writes a value. */
  put<T>(key: string, value: T): Promise<void>;
  /** Deletes everything. */
  deleteAll(): Promise<void>;
  /** Schedules the alarm. */
  setAlarm(scheduledTime: number): Promise<void>;
}

/** The storage key of the one record. */
const KEY = "session";

/** Result of starting a session in a browser. */
export type StartResult =
  | {
      /** The browser may go on to Hardcover. */
      readonly ok: true;
      /** The session. */
      readonly session: SessionRecord;
    }
  | {
      /** Refused. */
      readonly ok: false;
      /** `gone`: no such live session; `used`: it was already started. */
      readonly reason: "gone" | "used";
    };

/** Result of Hardcover's callback reaching the relay. */
export type ClaimResult =
  | {
      /** The callback belongs to this session and browser. */
      readonly ok: true;
      /** The session as it was when claimed. */
      readonly session: SessionRecord;
    }
  | {
      /** Refused. */
      readonly ok: false;
      /** `gone`: no live session; `browser`: another browser, or not started. */
      readonly reason: "gone" | "browser";
    };

/** Result of a library's pickup poll. */
export type PollResult =
  | {
      /** The sealed message; the session is deleted. */
      readonly kind: "ready";
      /** Sealed message, base64url. */
      readonly sealed: string;
    }
  | {
      /** Not yet; poll again after the interval. */
      readonly kind: "pending";
    }
  | {
      /** Polled again too soon. */
      readonly kind: "too_soon";
    }
  | {
      /** No such live session, or the secret is wrong. */
      readonly kind: "gone" | "forbidden";
    };

/** The rules of one session, over its storage. */
export class SessionBook {
  /** The object's storage. */
  private readonly storage: SessionStorage;
  /** Clock, Unix milliseconds. */
  private readonly now: () => number;

  /**
   * Wraps a session's storage.
   *
   * @param storage - The object's storage.
   * @param now - Clock, Unix milliseconds.
   */
  constructor(storage: SessionStorage, now: () => number = Date.now) {
    this.storage = storage;
    this.now = now;
  }

  /**
   * The live record, or undefined when there is none or it has expired.
   *
   * @returns The record.
   */
  private async live(): Promise<SessionRecord | undefined> {
    const record = await this.storage.get<SessionRecord>(KEY);
    if (record === undefined || record.expiresAt <= this.now()) return undefined;
    return record;
  }

  /**
   * Stores a new session and sets its alarm.
   *
   * @param id - Session id.
   * @param registration - What the library registered.
   * @param pickupSecretHash - SHA-256 of the pickup secret, or "".
   * @returns The record.
   */
  async create(
    id: string,
    registration: Registration,
    pickupSecretHash: string,
  ): Promise<SessionRecord> {
    const mode: StoredRegistration["mode"] =
      registration.mode.kind === "redirect"
        ? registration.mode
        : { kind: "pickup", pickupKey: [...registration.mode.pickupKey] };
    const record: SessionRecord = {
      id,
      registration: { ...registration, mode },
      pickupSecretHash,
      expiresAt: this.now() + SESSION_TTL_MS,
      phase: "registered",
    };
    await this.storage.put(KEY, record);
    await this.storage.setAlarm(record.expiresAt);
    return record;
  }

  /**
   * Reads the live session, for the confirm page.
   *
   * @returns The record, or undefined.
   */
  async peek(): Promise<SessionRecord | undefined> {
    return this.live();
  }

  /**
   * Binds the session to the browser that pressed Continue. A session
   * starts once.
   *
   * @param browserHash - SHA-256 of the cookie the relay is about to set.
   * @returns The record, or why not.
   */
  async start(browserHash: string): Promise<StartResult> {
    const record = await this.live();
    if (record === undefined) return { ok: false, reason: "gone" };
    if (record.phase !== "registered") return { ok: false, reason: "used" };
    const started: SessionRecord = { ...record, phase: "started", browserHash };
    await this.storage.put(KEY, started);
    return { ok: true, session: started };
  }

  /**
   * Claims the session for Hardcover's callback, from the browser that
   * started it. A session is claimed once, so a code is relayed once.
   *
   * @param browserHash - SHA-256 of the cookie the callback carried.
   * @returns The record, or why not.
   */
  async claim(browserHash: string): Promise<ClaimResult> {
    const record = await this.live();
    if (record === undefined) return { ok: false, reason: "gone" };
    if (record.phase !== "started" || record.browserHash !== browserHash)
      return { ok: false, reason: "browser" };
    if (record.registration.mode.kind === "redirect") {
      await this.storage.deleteAll();
    } else {
      await this.storage.put(KEY, { ...record, phase: "claimed" });
    }
    return { ok: true, session: record };
  }

  /**
   * Stores the sealed message of a claimed pickup session.
   *
   * @param sealed - Sealed message, base64url.
   * @returns False when the session is gone or not a claimed pickup.
   */
  async deliver(sealed: string): Promise<boolean> {
    const record = await this.live();
    if (record === undefined || record.phase !== "claimed") return false;
    await this.storage.put(KEY, { ...record, phase: "ready", sealed });
    return true;
  }

  /**
   * Answers a library's pickup poll.
   *
   * @param secretHash - SHA-256 of the secret the library presented.
   * @returns The sealed message once ready, or the state.
   */
  async poll(secretHash: string): Promise<PollResult> {
    const record = await this.live();
    if (record === undefined || record.registration.mode.kind !== "pickup") return { kind: "gone" };
    if (record.pickupSecretHash !== secretHash) return { kind: "forbidden" };
    const now = this.now();
    if (record.lastPoll !== undefined && now - record.lastPoll < POLL_INTERVAL_MS)
      return { kind: "too_soon" };
    if (record.phase === "ready" && record.sealed !== undefined) {
      await this.storage.deleteAll();
      return { kind: "ready", sealed: record.sealed };
    }
    await this.storage.put(KEY, { ...record, lastPoll: now });
    return { kind: "pending" };
  }

  /** Deletes the session: the alarm's job. */
  async expire(): Promise<void> {
    await this.storage.deleteAll();
  }
}

/** The Durable Object that keeps one session; see SessionBook. */
export class LinkSession extends DurableObject {
  /**
   * The session rules over this object's storage.
   *
   * @returns The book.
   */
  private book(): SessionBook {
    return new SessionBook(this.ctx.storage);
  }

  /**
   * See {@link SessionBook.create}.
   *
   * @param id - Session id.
   * @param registration - What the library registered.
   * @param pickupSecretHash - SHA-256 of the pickup secret, or "".
   * @returns The record.
   */
  async create(
    id: string,
    registration: Registration,
    pickupSecretHash: string,
  ): Promise<SessionRecord> {
    return this.book().create(id, registration, pickupSecretHash);
  }

  /**
   * See {@link SessionBook.peek}.
   *
   * @returns The record, or undefined.
   */
  async peek(): Promise<SessionRecord | undefined> {
    return this.book().peek();
  }

  /**
   * See {@link SessionBook.start}.
   *
   * @param browserHash - SHA-256 of the cookie.
   * @returns The record, or why not.
   */
  async start(browserHash: string): Promise<StartResult> {
    return this.book().start(browserHash);
  }

  /**
   * See {@link SessionBook.claim}.
   *
   * @param browserHash - SHA-256 of the cookie.
   * @returns The record, or why not.
   */
  async claim(browserHash: string): Promise<ClaimResult> {
    return this.book().claim(browserHash);
  }

  /**
   * See {@link SessionBook.deliver}.
   *
   * @param sealed - Sealed message.
   * @returns Whether it was stored.
   */
  async deliver(sealed: string): Promise<boolean> {
    return this.book().deliver(sealed);
  }

  /**
   * See {@link SessionBook.poll}.
   *
   * @param secretHash - SHA-256 of the presented secret.
   * @returns The poll result.
   */
  async poll(secretHash: string): Promise<PollResult> {
    return this.book().poll(secretHash);
  }

  /** The alarm: the session's ten minutes are up. */
  override async alarm(): Promise<void> {
    await this.book().expire();
  }
}
