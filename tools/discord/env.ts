// The Worker's bindings, shared by the routes and the library object.

import type { CatalogBooks } from "./catalog.ts";
import type { LibrarySocket } from "./library.ts";

/** A rate-limiting binding. */
export interface RateLimiter {
  /** Counts one request against a key; success is false once over the limit. */
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

/**
 * The Worker's bindings. The deploy sets the three `DISCORD_BOT_*` values as
 * secrets; until then the interactions route answers 503.
 */
export interface Env {
  /** Disable outbound store requests in isolated catalog replays. */
  readonly PUBLIC_STORE_PRICES?: "off";
  /** Optional key for public Google Books offers. */
  readonly GOOGLE_BOOKS_KEY?: string;
  /** The Discord application's public key, 64 hex digits. */
  readonly DISCORD_BOT_KEY?: string;
  /** The Discord application's id. */
  readonly DISCORD_BOT_ID?: string;
  /** The bot token. */
  readonly DISCORD_BOT_TOKEN?: string;
  /** The routing database (migrations/). */
  readonly ROUTING?: D1Database;
  /**
   * The global catalog's Worker. Without it books are nominated by title
   * and author.
   */
  readonly CATALOG?: CatalogBooks;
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
  /** Suggestions per Discord user. */
  readonly LIMIT_SUGGEST: RateLimiter;
  /** Global searches and theme recommendations per Discord user. */
  readonly LIMIT_THEMES: RateLimiter;
  /** Questions to the global catalog per Discord server. */
  readonly LIMIT_CLUB: RateLimiter;
  /** Questions about its patrons' tastes per library. */
  readonly LIMIT_TASTES: RateLimiter;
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
