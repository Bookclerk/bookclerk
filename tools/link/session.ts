// One sign-in session, kept by a Durable Object named by its session id.
//
// A session moves through four phases: `registered` (the library asked for
// it), `started` (a browser pressed Continue and holds the session cookie),
// `claimed` (Hardcover's callback reached the relay from that browser) and
// `ready` (the sealed code waits for the library, and the browser shows the
// finish code). It ends when the library presents that finish code, or
// after MAX_WRONG_CODES wrong ones, or when Hardcover did not link. Every
// session is deleted 10 minutes after it was registered, by the object's
// alarm, whatever phase it reached.
//
// The rules live in SessionBook, over a small storage interface, so the
// tests drive them without a Durable Object; LinkSession is the object
// itself, which only forwards to it.

import { DurableObject } from "cloudflare:workers";

import type { Registration } from "./requests.ts";

/** How long a session lives after registration, in milliseconds. */
export const SESSION_TTL_MS = 10 * 60 * 1000;

/** Wrong finish codes that end a session. */
export const MAX_WRONG_CODES = 5;

/** A stored session. */
export interface SessionRecord {
  /** The session id, which is also the OAuth state. */
  readonly id: string;
  /** What the library registered. Pickup keys are stored as plain arrays. */
  readonly registration: StoredRegistration;
  /** SHA-256 of the pickup secret, base64url. */
  readonly pickupSecretHash: string;
  /** When the session ends, in Unix milliseconds. */
  readonly expiresAt: number;
  /** Where the session is. */
  readonly phase: "registered" | "started" | "claimed" | "ready";
  /** SHA-256 of the browser's session cookie, base64url, from `started` on. */
  readonly browserHash?: string;
  /** The sealed pickup message, in `ready`. */
  readonly sealed?: string;
  /** SHA-256 of the session id and finish code, base64url, in `ready`. */
  readonly finishHash?: string;
  /** Wrong finish codes presented so far. */
  readonly wrongCodes: number;
}

/** A registration in the form structured clone keeps. */
export type StoredRegistration = Omit<Registration, "pickupKey"> & {
  /** The library's public key bytes, as a plain number array. */
  readonly pickupKey: readonly number[];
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

/** Result of a library presenting a finish code. */
export type RedeemResult =
  | {
      /** The code was right: the sealed message; the session is deleted. */
      readonly kind: "ready";
      /** Sealed message, base64url. */
      readonly sealed: string;
    }
  | {
      /** The person has not finished at the provider yet; nothing counted. */
      readonly kind: "pending";
    }
  | {
      /** The code was wrong. */
      readonly kind: "wrong";
      /** Tries left. At 0 the session is deleted. */
      readonly left: number;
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
   * @param pickupSecretHash - SHA-256 of the pickup secret.
   * @returns The record.
   */
  async create(
    id: string,
    registration: Registration,
    pickupSecretHash: string,
  ): Promise<SessionRecord> {
    const record: SessionRecord = {
      id,
      registration: { ...registration, pickupKey: [...registration.pickupKey] },
      pickupSecretHash,
      expiresAt: this.now() + SESSION_TTL_MS,
      phase: "registered",
      wrongCodes: 0,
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
    await this.storage.put(KEY, { ...record, phase: "claimed" });
    return { ok: true, session: record };
  }

  /**
   * Stores the sealed message of a claimed session, to be released for its
   * finish code.
   *
   * @param sealed - Sealed message, base64url.
   * @param finishHash - SHA-256 of the session id and finish code.
   * @returns False when the session is gone or not claimed.
   */
  async deliver(sealed: string, finishHash: string): Promise<boolean> {
    const record = await this.live();
    if (record === undefined || record.phase !== "claimed") return false;
    await this.storage.put(KEY, { ...record, phase: "ready", sealed, finishHash });
    return true;
  }

  /**
   * Answers a library that presents a finish code. The storage reads and
   * writes here are the method's only awaits, and a Durable Object takes no
   * other request while one is pending, so parallel guesses count one by
   * one.
   *
   * @param secretHash - SHA-256 of the pickup secret the library presented.
   * @param finishHash - SHA-256 of the session id and the code presented.
   * @returns The sealed message for the right code, or the state.
   */
  async redeem(secretHash: string, finishHash: string): Promise<RedeemResult> {
    const record = await this.live();
    if (record === undefined) return { kind: "gone" };
    if (record.pickupSecretHash !== secretHash) return { kind: "forbidden" };
    if (record.phase !== "ready" || record.sealed === undefined) return { kind: "pending" };
    if (record.finishHash === finishHash) {
      await this.storage.deleteAll();
      return { kind: "ready", sealed: record.sealed };
    }
    const wrongCodes = record.wrongCodes + 1;
    if (wrongCodes >= MAX_WRONG_CODES) await this.storage.deleteAll();
    else await this.storage.put(KEY, { ...record, wrongCodes });
    return { kind: "wrong", left: Math.max(0, MAX_WRONG_CODES - wrongCodes) };
  }

  /** Deletes the session: the alarm's job, and what a refusal at the provider does. */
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
   * @param pickupSecretHash - SHA-256 of the pickup secret.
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
   * @param finishHash - SHA-256 of the session id and finish code.
   * @returns Whether it was stored.
   */
  async deliver(sealed: string, finishHash: string): Promise<boolean> {
    return this.book().deliver(sealed, finishHash);
  }

  /**
   * See {@link SessionBook.redeem}.
   *
   * @param secretHash - SHA-256 of the presented secret.
   * @param finishHash - SHA-256 of the session id and the presented code.
   * @returns The result.
   */
  async redeem(secretHash: string, finishHash: string): Promise<RedeemResult> {
    return this.book().redeem(secretHash, finishHash);
  }

  /** See {@link SessionBook.expire}. */
  async expire(): Promise<void> {
    await this.book().expire();
  }

  /** The alarm: the session's ten minutes are up. */
  override async alarm(): Promise<void> {
    await this.book().expire();
  }
}
