// The Worker's bindings, shared by the routes and the library object.

import type { LibrarySocket } from "./library.ts";

/** A rate-limiting binding. */
export interface RateLimiter {
  /** Counts one request against a key; success is false once over the limit. */
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

/** The Worker's bindings. */
export interface Env {
  /** The Discord application's public key, 64 hex digits. Unset until registered. */
  readonly DISCORD_PUBLIC_KEY?: string;
  /** The Discord application's id. Unset until registered. */
  readonly DISCORD_APPLICATION_ID?: string;
  /** The bot token, a secret. Unset until registered. */
  readonly DISCORD_BOT_TOKEN?: string;
  /** The routing database (migrations/). Absent until it is created. */
  readonly ROUTING?: D1Database;
  /** One object per library, holding its sockets. */
  readonly LIBRARIES: DurableObjectNamespace<LibrarySocket>;
  /** Registrations and sign-ins per client IP. */
  readonly LIMIT_LIBRARY: RateLimiter;
  /** All registrations together. */
  readonly LIMIT_REGISTER: RateLimiter;
  /** Codes tried per Discord user. */
  readonly LIMIT_CODES: RateLimiter;
  /** Commands per Discord user. */
  readonly LIMIT_COMMANDS: RateLimiter;
  /** Messages per library. */
  readonly LIMIT_FRAMES: RateLimiter;
  /** Posts per library. */
  readonly LIMIT_POSTS: RateLimiter;
}

/**
 * Counts a request against a limit.
 *
 * @param limiter - The binding.
 * @param key - What to count by.
 * @returns True when the request may go on.
 */
export async function allowed(limiter: RateLimiter, key: string): Promise<boolean> {
  return (await limiter.limit({ key })).success;
}
