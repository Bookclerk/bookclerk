// What the routing database keeps for book clubs (migrations/0002_clubs.sql):
// the list a server's members nominate from, its newest poll and its past
// picks.

/** Most books on one server's list. A menu in Discord holds no more. */
export const MAX_NOMINATIONS = 25;

/** Most books one person may have on a server's list. */
export const MAX_PER_PERSON = 3;

/** Fewest books a poll makes sense with. */
export const MIN_POLL = 2;

/** Most books in one poll, which is Discord's limit. */
export const MAX_POLL = 10;

/** Most past picks kept for one server. */
export const MAX_PICKS = 200;

/** How long a book stays on a list nobody finishes, in milliseconds. */
export const STALE_MS = 180 * 24 * 60 * 60 * 1000;

/** One day, in milliseconds. */
const DAY_MS = 24 * 60 * 60 * 1000;

/** A book someone nominates. */
export interface ClubBook {
  /** Its work id in the global catalog, absent when it was typed by hand. */
  readonly work?: string;
  /** Its title. Untrusted text in one line. */
  readonly title: string;
  /** Who wrote it, as one line of untrusted text; empty when unknown. */
  readonly authors: string;
}

/** A book on a server's list. */
export interface Nomination {
  /** Its number, never used again. */
  readonly id: number;
  /** Its title. */
  readonly title: string;
  /** Who wrote it, or an empty text. */
  readonly authors: string;
}

/** A book a server picked. */
export interface PastPick {
  /** Its title. */
  readonly title: string;
  /** Who wrote it, or an empty text. */
  readonly authors: string;
  /** When, in Unix milliseconds. */
  readonly pickedAt: number;
}

/** Where a poll is. */
export interface PollPlace {
  /** Discord channel id. */
  readonly channel: string;
  /** Discord message id. */
  readonly message: string;
}

/** Where a server's round stands. */
export interface Round {
  /** Whether a poll decides now, so nothing can be nominated. */
  readonly voting: boolean;
  /** The newest poll, absent when there is none or its place is unknown. */
  readonly poll?: PollPlace;
  /** The list, oldest first. During a vote, the poll's books in its order. */
  readonly nominations: readonly Nomination[];
}

/** What became of a nomination. */
export type Nominated =
  | {
      /** It is on the list. */
      readonly kind: "added";
      /** How many books the list has now. */
      readonly count: number;
      /** When the server last picked it, Unix milliseconds. */
      readonly pickedAt?: number;
    }
  | {
      /**
       * It is not, because a vote runs, the list is full, the person used
       * all their places, or the book is there already.
       */
      readonly kind: "voting" | "full" | "limit" | "again";
    };

/**
 * What makes two nominations the same book.
 *
 * @param book - The book.
 * @returns The key.
 */
function keyOf(book: ClubBook): string {
  if (book.work !== undefined) return `w:${book.work}`;
  return `t:${JSON.stringify([book.title.toLowerCase(), book.authors.toLowerCase()])}`;
}

/** Reads and writes club rows. */
export class Clubs {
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
   * Puts a book on a server's list, within its limits.
   *
   * @param guild - Server id.
   * @param user - Who nominates it.
   * @param book - The book.
   * @returns What became of it.
   */
  async nominate(guild: string, user: string, book: ClubBook): Promise<Nominated> {
    const key = keyOf(book);
    const [, added, state] = await this.#db.batch<Record<string, number | null>>([
      this.#db
        .prepare(
          "INSERT INTO clubs (guild_id, checked_at) VALUES (?, ?) ON CONFLICT (guild_id) DO NOTHING",
        )
        .bind(guild, this.#now()),
      this.#db
        .prepare(
          `INSERT INTO nominations (guild_id, book_key, work_id, title, authors, user_id, nominated_at)
           SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
           WHERE (SELECT voting FROM clubs WHERE guild_id = ?1) = 0
             AND (SELECT COUNT(*) FROM nominations WHERE guild_id = ?1) < ?8
             AND (SELECT COUNT(*) FROM nominations WHERE guild_id = ?1 AND user_id = ?6) < ?9
           ON CONFLICT (guild_id, book_key) DO NOTHING`,
        )
        .bind(
          guild,
          key,
          book.work ?? null,
          book.title,
          book.authors,
          user,
          this.#now(),
          MAX_NOMINATIONS,
          MAX_PER_PERSON,
        ),
      this.#db
        .prepare(
          `SELECT voting,
             (SELECT COUNT(*) FROM nominations WHERE guild_id = ?1) AS count,
             (SELECT COUNT(*) FROM nominations WHERE guild_id = ?1 AND book_key = ?2) AS here,
             (SELECT MAX(picked_at) FROM picks WHERE guild_id = ?1 AND book_key = ?2) AS picked
           FROM clubs WHERE guild_id = ?1`,
        )
        .bind(guild, key),
    ]);
    const row = state?.results[0];
    const count = row?.["count"] ?? 0;
    if (added?.meta.changes === 1) {
      const picked = row?.["picked"] ?? undefined;
      return { kind: "added", count, ...(picked === undefined ? {} : { pickedAt: picked }) };
    }
    if (row?.["voting"] === 1) return { kind: "voting" };
    if (row?.["here"] === 1) return { kind: "again" };
    return { kind: count >= MAX_NOMINATIONS ? "full" : "limit" };
  }

  /**
   * Where a server's round stands.
   *
   * @param guild - Server id.
   * @returns The round; empty for a server that never used the commands.
   */
  async round(guild: string): Promise<Round> {
    const [club, list] = await this.#db.batch([
      this.#db
        .prepare(
          `SELECT voting, poll_channel AS channel, poll_message AS message
           FROM clubs WHERE guild_id = ?`,
        )
        .bind(guild),
      this.#db
        .prepare("SELECT id, title, authors FROM nominations WHERE guild_id = ? ORDER BY id")
        .bind(guild),
    ]);
    const row = club?.results[0] as
      { voting: number; channel: string | null; message: string | null } | undefined;
    const placed = row !== undefined && row.channel !== null && row.message !== null;
    return {
      voting: row?.voting === 1,
      ...(placed ? { poll: { channel: row.channel ?? "", message: row.message ?? "" } } : {}),
      nominations: (list?.results ?? []) as Nomination[],
    };
  }

  /**
   * The books a person may take off a server's list.
   *
   * @param guild - Server id.
   * @param user - Discord user id, or undefined for someone who may remove
   *   every book.
   * @returns The books, oldest first.
   */
  async removable(guild: string, user: string | undefined): Promise<Nomination[]> {
    const { results } = await this.#db
      .prepare(
        `SELECT id, title, authors FROM nominations
         WHERE guild_id = ?1 AND (?2 IS NULL OR user_id = ?2)
           AND (SELECT voting FROM clubs WHERE guild_id = ?1) = 0
         ORDER BY id`,
      )
      .bind(guild, user ?? null)
      .all<Nomination>();
    return results;
  }

  /**
   * Takes a book off a server's list. Not during a vote, whose poll it is in.
   *
   * @param guild - Server id.
   * @param id - The nomination.
   * @param user - Who must have nominated it, or undefined for anyone.
   * @returns Whether it was removed.
   */
  async withdraw(guild: string, id: number, user: string | undefined): Promise<boolean> {
    const { meta } = await this.#db
      .prepare(
        `DELETE FROM nominations
         WHERE guild_id = ?1 AND id = ?2 AND (?3 IS NULL OR user_id = ?3)
           AND (SELECT voting FROM clubs WHERE guild_id = ?1) = 0`,
      )
      .bind(guild, id, user ?? null)
      .run();
    return meta.changes === 1;
  }

  /**
   * Closes a server's list for a vote. The books left out of it, and who
   * nominated the others, are deleted.
   *
   * @param guild - Server id.
   * @param ids - The poll's books, all on the list.
   * @returns The books in the poll's order, or undefined when one of them is
   *   no longer on the list. Nothing is changed then.
   */
  async startVote(guild: string, ids: readonly number[]): Promise<Nomination[] | undefined> {
    const chosen = JSON.stringify(ids);
    const complete = `(SELECT COUNT(*) FROM nominations
      WHERE guild_id = ?1 AND id IN (SELECT value FROM json_each(?2))) = ?3`;
    const [, started, kept] = await this.#db.batch([
      this.#db
        .prepare(
          `DELETE FROM nominations
           WHERE guild_id = ?1 AND id NOT IN (SELECT value FROM json_each(?2)) AND ${complete}`,
        )
        .bind(guild, chosen, ids.length),
      this.#db
        .prepare(
          `UPDATE clubs SET voting = 1, poll_channel = NULL, poll_message = NULL
           WHERE guild_id = ?1 AND ${complete}`,
        )
        .bind(guild, chosen, ids.length),
      this.#db
        .prepare(
          `UPDATE nominations SET user_id = NULL
           WHERE guild_id = ?1 AND (SELECT voting FROM clubs WHERE guild_id = ?1) = 1
           RETURNING id, title, authors`,
        )
        .bind(guild),
    ]);
    if (started?.meta.changes !== 1) return undefined;
    return ((kept?.results ?? []) as Nomination[]).toSorted((a, b) => a.id - b.id);
  }

  /**
   * Notes where the poll of a vote is.
   *
   * @param guild - Server id.
   * @param poll - The poll.
   */
  async setPoll(guild: string, poll: PollPlace): Promise<void> {
    await this.#db
      .prepare(
        "UPDATE clubs SET poll_channel = ?, poll_message = ? WHERE guild_id = ? AND voting = 1",
      )
      .bind(poll.channel, poll.message, guild)
      .run();
  }

  /**
   * Picks a book from a server's list and ends the round: the list is
   * emptied and nominations open again. Only one caller ever ends a round.
   *
   * @param guild - Server id.
   * @param id - The nomination that was picked.
   * @returns The book, or undefined when it is no longer on the list.
   */
  async pick(guild: string, id: number): Promise<PastPick | undefined> {
    const [picked] = await this.#db.batch<PastPick>([
      this.#db
        .prepare(
          `INSERT INTO picks (guild_id, book_key, work_id, title, authors, picked_at)
           SELECT guild_id, book_key, work_id, title, authors, ?3 FROM nominations
           WHERE guild_id = ?1 AND id = ?2
           RETURNING title, authors, picked_at AS pickedAt`,
        )
        .bind(guild, id, this.#now()),
      this.#db
        .prepare(
          `UPDATE clubs SET voting = 0, poll_channel = NULL, poll_message = NULL
           WHERE guild_id = ?1
             AND EXISTS (SELECT 1 FROM nominations WHERE guild_id = ?1 AND id = ?2)`,
        )
        .bind(guild, id),
      this.#db
        .prepare(
          `DELETE FROM nominations WHERE guild_id = ?1
             AND EXISTS (SELECT 1 FROM nominations WHERE guild_id = ?1 AND id = ?2)`,
        )
        .bind(guild, id),
      this.#db
        .prepare(
          `DELETE FROM picks WHERE guild_id = ?1 AND id NOT IN
             (SELECT id FROM picks WHERE guild_id = ?1 ORDER BY id DESC LIMIT ?2)`,
        )
        .bind(guild, MAX_PICKS),
    ]);
    return picked?.results[0];
  }

  /**
   * What a server picked before.
   *
   * @param guild - Server id.
   * @returns The picks, newest first.
   */
  async picks(guild: string): Promise<PastPick[]> {
    const { results } = await this.#db
      .prepare(
        `SELECT title, authors, picked_at AS pickedAt FROM picks
         WHERE guild_id = ? ORDER BY id DESC`,
      )
      .bind(guild)
      .all<PastPick>();
    return results;
  }

  /**
   * Deletes everything kept for a server's club.
   *
   * @param guild - Server id.
   */
  async clear(guild: string): Promise<void> {
    await this.#db.prepare("DELETE FROM clubs WHERE guild_id = ?").bind(guild).run();
  }

  /**
   * Takes everything a person nominated off every list. In a vote that has
   * started, nothing says who nominated what.
   *
   * @param user - Discord user id.
   */
  async forget(user: string): Promise<void> {
    await this.#db.prepare("DELETE FROM nominations WHERE user_id = ?").bind(user).run();
  }

  /**
   * Counts one question to the global catalog against the day's limit.
   *
   * @param limit - Most questions a day.
   * @returns True when it may be asked.
   */
  async countCall(limit: number): Promise<boolean> {
    // At the limit nothing is written, so a flood costs one read each.
    const counted = await this.#db
      .prepare(
        `INSERT INTO catalog_calls (day, calls) VALUES (?1, 1)
         ON CONFLICT (day) DO UPDATE SET calls = calls + 1 WHERE calls < ?2
         RETURNING calls`,
      )
      .bind(Math.floor(this.#now() / DAY_MS), limit)
      .first<number>("calls");
    return counted !== null;
  }

  /** Deletes books on lists nobody finished, and the counts of past days. */
  async purge(): Promise<void> {
    const now = this.#now();
    await this.#db.batch([
      this.#db.prepare("DELETE FROM nominations WHERE nominated_at < ?").bind(now - STALE_MS),
      // Without its books a vote could never be finished.
      this.#db.prepare(
        `UPDATE clubs SET voting = 0, poll_channel = NULL, poll_message = NULL
         WHERE voting = 1
           AND NOT EXISTS (SELECT 1 FROM nominations n WHERE n.guild_id = clubs.guild_id)`,
      ),
      this.#db.prepare("DELETE FROM catalog_calls WHERE day < ?").bind(Math.floor(now / DAY_MS)),
    ]);
  }

  /**
   * The servers whose membership was checked longest ago, at least a day.
   *
   * @param limit - Most returned.
   * @returns Their ids.
   */
  async unchecked(limit: number): Promise<string[]> {
    const { results } = await this.#db
      .prepare("SELECT guild_id FROM clubs WHERE checked_at < ? ORDER BY checked_at LIMIT ?")
      .bind(this.#now() - DAY_MS, limit)
      .all<{ guild_id: string }>();
    return results.map((row) => row.guild_id);
  }

  /**
   * Notes that the bot is still in a server.
   *
   * @param guild - Server id.
   */
  async checked(guild: string): Promise<void> {
    await this.#db
      .prepare("UPDATE clubs SET checked_at = ? WHERE guild_id = ?")
      .bind(this.#now(), guild)
      .run();
  }
}
