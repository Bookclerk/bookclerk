// In-memory stand-ins for the Worker's bindings: session storage, a session
// namespace over SessionBook, and rate limiters that allow a fixed count.

import type { RateLimiter, SessionNamespace, SessionStub } from "../worker.ts";
import { SessionBook, type SessionStorage } from "../session.ts";

/** Durable Object storage held in a Map, with the last alarm recorded. */
export class MemoryStorage implements SessionStorage {
  /** Stored values. */
  readonly values = new Map<string, unknown>();
  /** The last alarm time set, Unix milliseconds. */
  alarm: number | undefined;

  /**
   * Reads a value, as a structured clone like real storage.
   *
   * @param key - Key.
   * @returns The value.
   */
  async get<T>(key: string): Promise<T | undefined> {
    const value = this.values.get(key);
    return value === undefined ? undefined : (structuredClone(value) as T);
  }

  /**
   * Writes a structured clone of a value.
   *
   * @param key - Key.
   * @param value - Value.
   */
  async put<T>(key: string, value: T): Promise<void> {
    this.values.set(key, structuredClone(value));
  }

  /** Deletes everything. */
  async deleteAll(): Promise<void> {
    this.values.clear();
  }

  /**
   * Records the alarm.
   *
   * @param scheduledTime - When.
   */
  async setAlarm(scheduledTime: number): Promise<void> {
    this.alarm = scheduledTime;
  }
}

/** A session namespace whose objects are SessionBooks over memory storage. */
export class MemoryNamespace implements SessionNamespace {
  /** Each object's storage by name. */
  readonly storages = new Map<string, MemoryStorage>();
  /** The clock every book uses. */
  now: number = Date.UTC(2026, 11, 15, 18, 0, 0);

  /**
   * The object named `name`, created on first use.
   *
   * @param name - Object name.
   * @returns Its stub.
   */
  getByName(name: string): SessionStub {
    let storage = this.storages.get(name);
    if (storage === undefined) {
      storage = new MemoryStorage();
      this.storages.set(name, storage);
    }
    const book = new SessionBook(storage, () => this.now);
    return {
      create: (id, registration, hash) => book.create(id, registration, hash),
      peek: () => book.peek(),
      start: (hash) => book.start(hash),
      claim: (hash) => book.claim(hash),
      deliver: (sealed, hash) => book.deliver(sealed, hash),
      redeem: (secret, hash) => book.redeem(secret, hash),
      expire: () => book.expire(),
    } as SessionStub;
  }
}

/** A rate limiter that allows `limit` requests per key, then refuses. */
export class CountingLimiter implements RateLimiter {
  /** Requests counted per key. */
  readonly counts = new Map<string, number>();
  /** Requests allowed per key. */
  readonly max: number;

  /**
   * Makes a limiter.
   *
   * @param max - Requests allowed per key.
   */
  constructor(max = 1000) {
    this.max = max;
  }

  /**
   * Counts one request.
   *
   * @param options - The key.
   * @returns Whether it is allowed.
   */
  async limit(options: { key: string }): Promise<{ success: boolean }> {
    const n = (this.counts.get(options.key) ?? 0) + 1;
    this.counts.set(options.key, n);
    return { success: n <= this.max };
  }
}
