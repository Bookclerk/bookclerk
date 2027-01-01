// The routing database (migrations/): which libraries exist, who linked
// which, which server is paired with which, and the codes in flight.

import type { CodeKind } from "./frames.ts";
import type { Registration } from "./library-key.ts";

/** How long a linking code works, in milliseconds. */
export const CODE_TTL_MS = 10 * 60 * 1000;

/** Most codes one library may have waiting. */
export const MAX_CODES = 100;

/** Most libraries one person may link. */
export const MAX_LINKS = 10;

/** Most servers one library may post in, as many as it may post to a minute. */
export const MAX_SERVERS = 10;

/**
 * How long a link or a pairing waits while the library decides, in
 * milliseconds; longer than the library has to answer.
 */
export const RESERVE_MS = 60 * 1000;

/** How long posting to a channel pauses after Discord refused it. */
export const BLOCK_MS = 60 * 60 * 1000;

/** How long a library may stay away before it is deleted. */
export const ABANDONED_MS = 180 * 24 * 60 * 60 * 1000;

/** How long a registration that never connected is kept. */
export const UNUSED_MS = 24 * 60 * 60 * 1000;

/** How long someone counts as a club's member after they last used the bot. */
export const MEMBER_MS = 90 * 24 * 60 * 60 * 1000;

/** How often a member's last use is written down. */
const SEEN_MS = 24 * 60 * 60 * 1000;

/** A club's member whose taste may be asked for. */
export interface Taster {
  /** Discord user id. */
  readonly user: string;
  /** Their default library. */
  readonly library: string;
}

/** A library, as routing needs it. */
export interface LibraryRow {
  /** Library id. */
  readonly id: string;
  /** The name people see. */
  readonly name: string;
}

/** The confirmed link selected for a private question, including its exact agreement. */
export interface Destination extends LibraryRow {
  /** Fresh UUID on every confirmation, even within the same millisecond. */
  readonly agreement: string;
}

/** A code that still works. */
export interface CodeRow {
  /** The library that registered it. */
  readonly library: string;
  /** That library's name. */
  readonly name: string;
  /** Whom it is for. */
  readonly kind: CodeKind;
}

/** Where a server's posts go. */
export interface Pairing {
  /** The paired library. */
  readonly library: string;
  /** That library's name. */
  readonly name: string;
  /** The channel. */
  readonly channel: string;
  /** Until when nothing is posted, Unix milliseconds. */
  readonly blockedUntil: number;
}

/** What became of a request to link or pair once its library agreed. */
export type Outcome =
  /** Linked or paired. */
  | "done"
  /** A newer request with the same library took its place. */
  | "replaced"
  /** It was ended while the library decided, or another library was faster. */
  | "ended";

/** Reads and writes routing rows. */
export class Routing {
  /** The database. */
  readonly #db: D1Database;
  /** The clock, in Unix milliseconds. */
  readonly #now: () => number;

  /**
   * Wraps the database.
   *
   * @param db - The database, with its migrations applied.
   * @param now - The clock.
   */
  constructor(db: D1Database, now: () => number = Date.now) {
    this.#db = db;
    this.#now = now;
  }

  /**
   * Registers a library.
   *
   * @param id - Its new id.
   * @param registration - Its name and secret hash.
   */
  async addLibrary(id: string, registration: Registration): Promise<void> {
    await this.#db
      .prepare("INSERT INTO libraries (id, secret_hash, name, created_at) VALUES (?, ?, ?, ?)")
      .bind(id, registration.secretHash, registration.name, this.#now())
      .run();
  }

  /**
   * The hash a library's secret must match.
   *
   * @param id - Library id.
   * @returns The hash, or undefined for an unknown library.
   */
  async secretHash(id: string): Promise<string | undefined> {
    const hash = await this.#db
      .prepare("SELECT secret_hash FROM libraries WHERE id = ?")
      .bind(id)
      .first<string>("secret_hash");
    return hash ?? undefined;
  }

  /**
   * A library's name.
   *
   * @param id - Library id.
   * @returns The name, or undefined for an unknown library.
   */
  async libraryName(id: string): Promise<string | undefined> {
    const name = await this.#db
      .prepare("SELECT name FROM libraries WHERE id = ?")
      .bind(id)
      .first<string>("name");
    return name ?? undefined;
  }

  /**
   * Rechecks a link before showing a private answer. A new link to the same
   * library does not authorize the previous link's answers.
   *
   * @param user - Who asked.
   * @param id - Library id.
   * @param agreement - The selected version. Older pending questions have none.
   * @returns The library name if that link is still confirmed.
   */
  async linkedName(
    user: string,
    id: string,
    agreement: string | undefined,
  ): Promise<string | undefined> {
    if (!agreement) return undefined;
    const name = await this.#db
      .prepare(
        `SELECT l.name FROM links k JOIN libraries l ON l.id = k.library_id
         WHERE k.user_id = ? AND k.library_id = ? AND k.waits_until = 0 AND k.request_id = ?`,
      )
      .bind(user, id, agreement)
      .first<string>("name");
    return name ?? undefined;
  }

  /**
   * Changes a library's name.
   *
   * @param id - Library id.
   * @param name - The new name.
   */
  async rename(id: string, name: string): Promise<void> {
    await this.#db
      .prepare("UPDATE libraries SET name = ?1 WHERE id = ?2 AND name <> ?1")
      .bind(name, id)
      .run();
  }

  /**
   * Notes that a library is in use.
   *
   * @param id - Library id.
   */
  async seen(id: string): Promise<void> {
    await this.#db
      .prepare("UPDATE libraries SET seen_at = ? WHERE id = ?")
      .bind(this.#now(), id)
      .run();
  }

  /**
   * Deletes a library with its links, pairings and codes.
   *
   * @param id - Library id.
   */
  async removeLibrary(id: string): Promise<void> {
    await this.#db.prepare("DELETE FROM libraries WHERE id = ?").bind(id).run();
  }

  /**
   * Libraries that have not connected for {@link ABANDONED_MS}.
   *
   * @param limit - Most returned.
   * @returns Their ids.
   */
  async abandoned(limit: number): Promise<string[]> {
    const { results } = await this.#db
      .prepare("SELECT id FROM libraries WHERE seen_at < ? ORDER BY seen_at LIMIT ?")
      .bind(this.#now() - ABANDONED_MS, limit)
      .all<{ id: string }>();
    return results.map((row) => row.id);
  }

  /**
   * Deletes codes, waiting links and waiting pairings that have run out,
   * and registrations nobody ever used.
   */
  async purge(): Promise<void> {
    const now = this.#now();
    await this.#db.batch([
      this.#db.prepare("DELETE FROM codes WHERE expires_at <= ?").bind(now),
      this.#db.prepare("DELETE FROM links WHERE waits_until BETWEEN 1 AND ?").bind(now),
      this.#db.prepare("DELETE FROM pair_requests WHERE waits_until <= ?").bind(now),
      this.#db
        .prepare("DELETE FROM libraries WHERE seen_at IS NULL AND created_at < ?")
        .bind(now - UNUSED_MS),
      this.#db
        .prepare(
          `DELETE FROM club_members WHERE seen_at < ? OR NOT EXISTS
             (SELECT 1 FROM links k WHERE k.user_id = club_members.user_id)`,
        )
        .bind(now - MEMBER_MS),
    ]);
  }

  /**
   * Registers a code for {@link CODE_TTL_MS}.
   *
   * @param library - Library id.
   * @param kind - Whom it is for.
   * @param hash - SHA-256 of the code.
   * @returns False when the code is in use or the library has
   *   {@link MAX_CODES} waiting.
   */
  async addCode(library: string, kind: CodeKind, hash: string): Promise<boolean> {
    const now = this.#now();
    const [, added] = await this.#db.batch([
      this.#db
        .prepare("DELETE FROM codes WHERE expires_at <= ?1 AND (hash = ?2 OR library_id = ?3)")
        .bind(now, hash, library),
      this.#db
        .prepare(
          `INSERT INTO codes (hash, library_id, kind, expires_at)
           SELECT ?1, ?2, ?3, ?4
           WHERE (SELECT COUNT(*) FROM codes WHERE library_id = ?2) < ?5
           ON CONFLICT (hash) DO NOTHING`,
        )
        .bind(hash, library, kind, now + CODE_TTL_MS, MAX_CODES),
    ]);
    return added?.meta.changes === 1;
  }

  /**
   * Looks at a code without using it up.
   *
   * @param hash - SHA-256 of the code.
   * @returns The code, or undefined when it does not work.
   */
  async peekCode(hash: string): Promise<CodeRow | undefined> {
    const row = await this.#db
      .prepare(
        `SELECT c.library_id AS library, l.name, c.kind
         FROM codes c JOIN libraries l ON l.id = c.library_id
         WHERE c.hash = ? AND c.expires_at > ?`,
      )
      .bind(hash, this.#now())
      .first<CodeRow>();
    return row ?? undefined;
  }

  /**
   * Uses a code up. Only one caller ever gets it.
   *
   * @param hash - SHA-256 of the code.
   * @param kind - Whom it must be for; another kind is left alone.
   * @returns The library that registered it, or undefined.
   */
  async takeCode(hash: string, kind: CodeKind): Promise<string | undefined> {
    const library = await this.#db
      .prepare(
        "DELETE FROM codes WHERE hash = ? AND kind = ? AND expires_at > ? RETURNING library_id",
      )
      .bind(hash, kind, this.#now())
      .first<string>("library_id");
    return library ?? undefined;
  }

  /**
   * The libraries a person linked, the default first.
   *
   * @param user - Discord user id.
   * @returns The libraries.
   */
  async librariesOf(user: string): Promise<LibraryRow[]> {
    const { results } = await this.#db
      .prepare(
        `SELECT l.id, l.name FROM links k JOIN libraries l ON l.id = k.library_id
         WHERE k.user_id = ? AND k.waits_until = 0
         ORDER BY k.chosen_at DESC, k.linked_at, l.id`,
      )
      .bind(user)
      .all<LibraryRow>();
    return results;
  }

  /**
   * Picks a confirmed link. A paired server wins only among
   * this person's links, then the order is the same as `/libraries`.
   *
   * @param user - Discord user id.
   * @param guild - Server id, absent outside a server.
   * @returns The selected agreement, "pending" while confirming or changing
   *   a link, or undefined when we know this person has no links.
   */
  async destination(user: string, guild?: string): Promise<Destination | "pending" | undefined> {
    const row = await this.#db
      .prepare(
        `SELECT l.id, l.name, k.waits_until, k.request_id AS agreement
         FROM links k JOIN libraries l ON l.id = k.library_id
         WHERE k.user_id = ?1 AND (k.waits_until = 0 OR k.waits_until > ?2)
         ORDER BY k.waits_until = 0 DESC,
           k.library_id = (SELECT library_id FROM pairings WHERE guild_id = ?3) DESC,
           k.chosen_at DESC, k.linked_at, l.id LIMIT 1`,
      )
      .bind(user, this.#now(), guild ?? null)
      .first<LibraryRow & { waits_until: number; agreement: string | null }>();
    if (row === null) return undefined;
    if (row.waits_until !== 0) return "pending";
    // Older Workers cleared request_id on confirmation. Assign a version
    // once, without overwriting a concurrent confirmation or taking its
    // version for this question. A lost race must never route globally.
    const agreement =
      row.agreement ??
      (await this.#db
        .prepare(
          `UPDATE links SET request_id = ? WHERE user_id = ? AND library_id = ?
           AND waits_until = 0 AND request_id IS NULL RETURNING request_id`,
        )
        .bind(crypto.randomUUID(), user, row.id)
        .first<string>("request_id"));
    return agreement ? { id: row.id, name: row.name, agreement } : "pending";
  }

  /**
   * Holds a place for a link until the library agrees, for
   * {@link RESERVE_MS}. A link that is there already stays as it is.
   *
   * @param user - Discord user id.
   * @param library - Library id.
   * @returns False when the person has {@link MAX_LINKS} other libraries,
   *   waiting ones included, or the library is unknown.
   */
  async reserveLink(user: string, library: string): Promise<boolean> {
    const now = this.#now();
    const [, , held] = await this.#db.batch([
      this.#db
        .prepare("DELETE FROM links WHERE user_id = ? AND waits_until BETWEEN 1 AND ?")
        .bind(user, now),
      this.#db
        .prepare(
          // What they chose with /taste holds for the next library too.
          `INSERT INTO links (user_id, library_id, linked_at, waits_until, taste)
           SELECT ?1, id, ?3, ?4,
             COALESCE((SELECT MIN(taste) FROM links WHERE user_id = ?1), 1) FROM libraries
           WHERE id = ?2 AND (SELECT COUNT(*) FROM links WHERE user_id = ?1) < ?5
           ON CONFLICT (user_id, library_id) DO NOTHING`,
        )
        .bind(user, library, now, now + RESERVE_MS, MAX_LINKS),
      // Asked again while it waits, it waits for the newer answer.
      this.#db
        .prepare(
          `UPDATE links SET waits_until = iif(waits_until = 0, 0, ?3)
           WHERE user_id = ?1 AND library_id = ?2`,
        )
        .bind(user, library, now + RESERVE_MS),
    ]);
    return held?.meta.changes === 1;
  }

  /**
   * Names the request that a place held by {@link reserveLink} waits for. It
   * replaces the request before.
   *
   * @param user - Discord user id.
   * @param library - Library id.
   * @returns The request's id.
   */
  async requestLink(user: string, library: string): Promise<string> {
    const id = crypto.randomUUID();
    await this.#db
      .prepare(
        `UPDATE links SET request_id = ?
         WHERE user_id = ? AND library_id = ? AND waits_until > 0`,
      )
      .bind(id, user, library)
      .run();
    return id;
  }

  /**
   * Completes a request of {@link requestLink}. A confirmed link uses the
   * request slot for a fresh agreement UUID, including on reconfirmation.
   *
   * @param user - Discord user id.
   * @param library - Library id.
   * @param request - The request's id.
   * @returns What became of it.
   */
  async link(user: string, library: string, request: string): Promise<Outcome> {
    const [linked, row] = await this.#db.batch([
      this.#db
        .prepare(
          `UPDATE links SET waits_until = 0, request_id = ?, agreed_at = ?
           WHERE user_id = ? AND library_id = ? AND (waits_until = 0 OR request_id = ?)`,
        )
        .bind(crypto.randomUUID(), this.#now(), user, library, request),
      this.#db
        .prepare("SELECT 1 FROM links WHERE user_id = ? AND library_id = ?")
        .bind(user, library),
    ]);
    if (linked?.meta.changes === 1) return "done";
    return row !== undefined && row.results.length > 0 ? "replaced" : "ended";
  }

  /**
   * Makes a linked library the person's default.
   *
   * @param user - Discord user id.
   * @param library - Library id.
   */
  async choose(user: string, library: string): Promise<void> {
    await this.#db
      .prepare("UPDATE links SET chosen_at = ? WHERE user_id = ? AND library_id = ?")
      .bind(this.#now(), user, library)
      .run();
  }

  /**
   * Ends one link.
   *
   * @param user - Discord user id.
   * @param library - Library id.
   */
  async unlink(user: string, library: string): Promise<void> {
    await this.#db.batch([
      this.#db
        .prepare("DELETE FROM links WHERE user_id = ? AND library_id = ?")
        .bind(user, library),
      this.#db
        .prepare(
          `DELETE FROM club_members WHERE user_id = ?1
             AND NOT EXISTS (SELECT 1 FROM links WHERE user_id = ?1)`,
        )
        .bind(user),
    ]);
  }

  /**
   * Chooses whether a person's taste counts in clubs. Turning it off also
   * deletes the servers they were seen in.
   *
   * @param user - Discord user id.
   * @param on - Whether it counts.
   * @returns False when they linked no library.
   */
  async setTaste(user: string, on: boolean): Promise<boolean> {
    const [set] = await this.#db.batch([
      this.#db.prepare("UPDATE links SET taste = ? WHERE user_id = ?").bind(on ? 1 : 0, user),
      this.#db
        .prepare("DELETE FROM club_members WHERE user_id = ? AND ? = 0")
        .bind(user, on ? 1 : 0),
    ]);
    return (set?.meta.changes ?? 0) > 0;
  }

  /**
   * Notes that a person uses the bot in a server. Nothing is noted of someone
   * who linked no library or whose taste does not count.
   *
   * @param guild - Server id.
   * @param user - Discord user id.
   */
  async seeMember(guild: string, user: string): Promise<void> {
    const now = this.#now();
    const counts =
      "EXISTS (SELECT 1 FROM links WHERE user_id = ?2 AND waits_until = 0 AND taste = 1)";
    const recent =
      "SELECT 1 FROM club_members WHERE guild_id = ?1 AND user_id = ?2 AND seen_at > ?4";
    await this.#db.batch([
      this.#db
        .prepare(
          `INSERT INTO clubs (guild_id, checked_at) SELECT ?1, ?3
           WHERE ${counts} AND NOT EXISTS (${recent})
           ON CONFLICT (guild_id) DO NOTHING`,
        )
        .bind(guild, user, now, now - SEEN_MS),
      this.#db
        .prepare(
          `INSERT INTO club_members (guild_id, user_id, seen_at) SELECT ?1, ?2, ?3
           WHERE ${counts} AND NOT EXISTS (${recent})
           ON CONFLICT (guild_id, user_id) DO UPDATE SET seen_at = excluded.seen_at`,
        )
        .bind(guild, user, now, now - SEEN_MS),
    ]);
  }

  /**
   * Members of a server whose tastes may be asked for, chosen at random.
   *
   * @param guild - Server id.
   * @param limit - Most members.
   * @param perLibrary - Most members of one library.
   * @returns The members, each with their default library.
   */
  async tasters(guild: string, limit: number, perLibrary: number): Promise<Taster[]> {
    const { results } = await this.#db
      .prepare(
        `SELECT user, library FROM
           (SELECT user, library,
                   row_number() OVER (PARTITION BY library ORDER BY random()) AS place FROM
             (SELECT k.user_id AS user, k.library_id AS library,
                     row_number() OVER (PARTITION BY k.user_id
                       ORDER BY k.chosen_at DESC, k.linked_at, k.library_id) AS choice
              FROM club_members m JOIN links k ON k.user_id = m.user_id
              WHERE m.guild_id = ? AND m.seen_at >= ? AND k.waits_until = 0 AND k.taste = 1)
            WHERE choice = 1)
         WHERE place <= ? ORDER BY random() LIMIT ?`,
      )
      .bind(guild, this.#now() - MEMBER_MS, perLibrary, limit)
      .all<Taster>();
    return results;
  }

  /**
   * Ends a link that its library no longer knows, unless the library agreed
   * to it again since it was asked.
   *
   * @param user - Discord user id.
   * @param library - Library id.
   * @param asked - When the library was asked, Unix milliseconds.
   * @param agreement - For a deferred private question, the exact routed link.
   */
  async dropLink(user: string, library: string, asked: number, agreement?: string): Promise<void> {
    await this.#db
      .prepare(
        `DELETE FROM links
         WHERE user_id = ?1 AND library_id = ?2 AND waits_until = 0
         AND ((?4 IS NULL AND agreed_at <= ?3) OR request_id = ?4)`,
      )
      .bind(user, library, asked, agreement ?? null)
      .run();
  }

  /**
   * Deletes everything kept about a person, also links that still wait for
   * their library.
   *
   * @param user - Discord user id.
   * @returns The libraries they were linked to or about to be.
   */
  async forget(user: string): Promise<string[]> {
    const [links] = await this.#db.batch<{ library_id: string }>([
      this.#db.prepare("DELETE FROM links WHERE user_id = ? RETURNING library_id").bind(user),
      this.#db.prepare("DELETE FROM club_members WHERE user_id = ?").bind(user),
    ]);
    return (links?.results ?? []).map((row) => row.library_id);
  }

  /**
   * A server's pairing.
   *
   * @param guild - Server id.
   * @returns The pairing, or undefined.
   */
  async pairing(guild: string): Promise<Pairing | undefined> {
    const row = await this.#db
      .prepare(
        `SELECT p.library_id AS library, l.name, p.channel_id AS channel,
                p.blocked_until AS blockedUntil
         FROM pairings p JOIN libraries l ON l.id = p.library_id WHERE p.guild_id = ?`,
      )
      .bind(guild)
      .first<Pairing>();
    return row ?? undefined;
  }

  /**
   * How many servers a library is paired with.
   *
   * @param library - Library id.
   * @returns The count.
   */
  async serversOf(library: string): Promise<number> {
    const count = await this.#db
      .prepare("SELECT COUNT(*) AS n FROM pairings WHERE library_id = ?")
      .bind(library)
      .first<number>("n");
    return count ?? 0;
  }

  /**
   * Notes that a library is asked to be paired with a server, for
   * {@link RESERVE_MS}. It replaces the server's request before. Requests
   * that wait count toward {@link MAX_SERVERS}, so that several at once can't
   * pass it.
   *
   * @param guild - Server id.
   * @param library - Library id.
   * @param channel - Channel id posts will go to.
   * @returns The request's id, or undefined when the library has no room for
   *   the server.
   */
  async requestPair(guild: string, library: string, channel: string): Promise<string | undefined> {
    const id = crypto.randomUUID();
    const now = this.#now();
    const { meta } = await this.#db
      .prepare(
        `INSERT OR REPLACE INTO pair_requests (guild_id, library_id, id, channel_id, waits_until)
         SELECT ?1, id, ?3, ?4, ?5 FROM libraries WHERE id = ?2 AND ?7 >
           (SELECT COUNT(*) FROM
             (SELECT guild_id FROM pairings WHERE library_id = ?2 AND guild_id <> ?1
              UNION SELECT guild_id FROM pair_requests
              WHERE library_id = ?2 AND guild_id <> ?1 AND waits_until > ?6))`,
      )
      .bind(guild, library, id, channel, now + RESERVE_MS, now, MAX_SERVERS)
      .run();
    return meta.changes === 0 ? undefined : id;
  }

  /**
   * Ends a server's request that waits for its library.
   *
   * @param guild - Server id.
   * @returns Whether there was one.
   */
  async endPairRequest(guild: string): Promise<boolean> {
    const { meta } = await this.#db
      .prepare("DELETE FROM pair_requests WHERE guild_id = ?")
      .bind(guild)
      .run();
    return meta.changes === 1;
  }

  /**
   * Completes a request of {@link requestPair}: pairs the server with the
   * library, or moves the same library's posts to another channel.
   *
   * @param guild - Server id.
   * @param library - Library id.
   * @param request - The request's id.
   * @returns What became of it.
   */
  async pair(guild: string, library: string, request: string): Promise<Outcome> {
    const [paired, , newer] = await this.#db.batch([
      this.#db
        .prepare(
          `INSERT INTO pairings (guild_id, library_id, channel_id)
           SELECT guild_id, library_id, channel_id FROM pair_requests
           WHERE guild_id = ?1 AND library_id = ?2 AND id = ?3
           ON CONFLICT (guild_id) DO UPDATE SET channel_id = excluded.channel_id, blocked_until = 0
           WHERE library_id = ?2`,
        )
        .bind(guild, library, request),
      this.#db
        .prepare("DELETE FROM pair_requests WHERE guild_id = ? AND id = ?")
        .bind(guild, request),
      // The same library holds the server through a newer request, one that
      // still waits or one that was settled first.
      this.#db
        .prepare(
          `SELECT 1 FROM pair_requests WHERE guild_id = ?1 AND library_id = ?2
           UNION ALL SELECT 1 FROM pairings WHERE guild_id = ?1 AND library_id = ?2`,
        )
        .bind(guild, library),
    ]);
    if (paired?.meta.changes === 1) return "done";
    return newer !== undefined && newer.results.length > 0 ? "replaced" : "ended";
  }

  /**
   * Ends a server's pairing, and a request for one that waits for the same
   * library.
   *
   * @param guild - Server id.
   * @param library - The library it must be paired with.
   * @returns Whether there was either.
   */
  async unpair(guild: string, library: string): Promise<boolean> {
    const ended = await this.#db.batch(
      ["pairings", "pair_requests"].map((table) =>
        this.#db
          .prepare(`DELETE FROM ${table} WHERE guild_id = ? AND library_id = ?`)
          .bind(guild, library),
      ),
    );
    return ended.some(({ meta }) => meta.changes === 1);
  }

  /**
   * Ends a pairing whose channel is gone, unless posts go to another one by
   * now.
   *
   * @param guild - Server id.
   * @param library - The library that posted.
   * @param channel - The channel it posted in.
   */
  async dropPairing(guild: string, library: string, channel: string): Promise<void> {
    await this.#db
      .prepare("DELETE FROM pairings WHERE guild_id = ? AND library_id = ? AND channel_id = ?")
      .bind(guild, library, channel)
      .run();
  }

  /**
   * Pauses posting to a server's channel for {@link BLOCK_MS}, after Discord
   * refused.
   *
   * @param guild - Server id.
   * @param channel - The channel that was refused.
   */
  async block(guild: string, channel: string): Promise<void> {
    await this.#db
      .prepare("UPDATE pairings SET blocked_until = ? WHERE guild_id = ? AND channel_id = ?")
      .bind(this.#now() + BLOCK_MS, guild, channel)
      .run();
  }
}
