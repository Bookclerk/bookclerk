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

/**
 * How long a vote whose poll never showed up keeps another from starting, in
 * milliseconds. Discord says within seconds where a poll is.
 */
export const START_MS = 60 * 1000;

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
  /** The books to choose from, oldest first: the poll's during a vote. */
  readonly nominations: readonly Nomination[];
  /** During a vote, the books that wait for the next round. */
  readonly waiting: readonly Nomination[];
}

/** A vote that was started. */
export interface Vote {
  /** Its number, for {@link Clubs.setPoll}. */
  readonly number: number;
  /** Its books, in the poll's order. */
  readonly books: readonly Nomination[];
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

/** Ends every vote whose books are gone. */
const END_VOTES = `UPDATE clubs SET voting = 0, poll_channel = NULL, poll_message = NULL
  WHERE voting = 1 AND NOT EXISTS
    (SELECT 1 FROM nominations n WHERE n.guild_id = clubs.guild_id AND n.in_poll = 1)`;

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
        .prepare(
          "SELECT id, title, authors, in_poll FROM nominations WHERE guild_id = ? ORDER BY id",
        )
        .bind(guild),
    ]);
    const row = club?.results[0] as
      { voting: number; channel: string | null; message: string | null } | undefined;
    const voting = row?.voting === 1;
    const all = ((list?.results ?? []) as (Nomination & { in_poll: number })[]).map(
      ({ in_poll: polled, ...book }) => ({ book, chosen: !voting || polled === 1 }),
    );
    const placed = row !== undefined && row.channel !== null && row.message !== null;
    return {
      voting,
      ...(placed ? { poll: { channel: row.channel ?? "", message: row.message ?? "" } } : {}),
      nominations: all.filter((one) => one.chosen).map((one) => one.book),
      waiting: all.filter((one) => !one.chosen).map((one) => one.book),
    };
  }

  /**
   * The books a person may take off a server's list. None of a running vote.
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
           AND in_poll = 0
         ORDER BY id`,
      )
      .bind(guild, user ?? null)
      .all<Nomination>();
    return results;
  }

  /**
   * Takes a book off a server's list. Not one of a running vote.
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
           AND in_poll = 0`,
      )
      .bind(guild, id, user ?? null)
      .run();
    return meta.changes === 1;
  }

  /**
   * Starts a vote. Who nominated its books is deleted. The other books stay
   * for the next round. When the place of the running vote's poll is still
   * unknown after {@link START_MS}, because Discord may not have shown it, a
   * vote can be started again.
   *
   * @param guild - Server id.
   * @param ids - The poll's books, each once and on the list.
   * @returns The vote, or undefined when a poll is running already or one of
   *   the books is no longer on the list. Nothing is changed then.
   */
  async startVote(guild: string, ids: readonly number[]): Promise<Vote | undefined> {
    const chosen = "id IN (SELECT value FROM json_each(?2))";
    const now = this.#now();
    const start = crypto.randomUUID();
    const [started, books] = await this.#db.batch([
      this.#db
        .prepare(
          `UPDATE clubs
           SET voting = 1, vote = vote + 1, voted_at = ?4, started_by = ?6,
             poll_channel = NULL, poll_message = NULL
           WHERE guild_id = ?1 AND (voting = 0 OR (poll_message IS NULL AND voted_at <= ?5))
             AND (SELECT COUNT(*) FROM nominations WHERE guild_id = ?1 AND ${chosen}) = ?3
           RETURNING vote`,
        )
        .bind(guild, JSON.stringify(ids), ids.length, now, now - START_MS, start),
      // Only when the statement before started this vote.
      this.#db
        .prepare(
          `UPDATE nominations
           SET in_poll = ${chosen}, user_id = iif(${chosen}, NULL, user_id)
           WHERE guild_id = ?1
             AND (SELECT COUNT(*) FROM nominations WHERE guild_id = ?1 AND ${chosen}) = ?3
             AND EXISTS (SELECT 1 FROM clubs
                         WHERE guild_id = ?1 AND started_by = ?4)
           RETURNING id, title, authors, in_poll`,
        )
        .bind(guild, JSON.stringify(ids), ids.length, start),
    ]);
    const number = (started?.results[0] as { vote: number } | undefined)?.vote;
    if (number === undefined) return undefined;
    const polled = ((books?.results ?? []) as (Nomination & { in_poll: number })[])
      .filter((book) => book.in_poll === 1)
      .map(({ id, title, authors }) => ({ id, title, authors }))
      .toSorted((one, two) => one.id - two.id);
    return { number, books: polled };
  }

  /**
   * Notes where the poll of a vote is, unless a newer vote was started.
   *
   * @param guild - Server id.
   * @param vote - The vote's number.
   * @param poll - The poll.
   */
  async setPoll(guild: string, vote: number, poll: PollPlace): Promise<void> {
    await this.#db
      .prepare(
        `UPDATE clubs SET poll_channel = ?, poll_message = ?
         WHERE guild_id = ? AND vote = ? AND voting = 1`,
      )
      .bind(poll.channel, poll.message, guild, vote)
      .run();
  }

  /**
   * Picks a book and ends the round: the book and the others of the vote
   * leave the list, and nominations open again. Only one caller ever ends a
   * round. During a vote only its books can be picked.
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
             AND in_poll = (SELECT voting FROM clubs WHERE guild_id = ?1)
           RETURNING title, authors, picked_at AS pickedAt`,
        )
        .bind(guild, id, this.#now()),
      // Deletes nothing when the book could not be picked.
      this.#db
        .prepare(
          `DELETE FROM nominations WHERE guild_id = ?1 AND (id = ?2 OR in_poll = 1)
             AND EXISTS (SELECT 1 FROM nominations
                         WHERE guild_id = ?1 AND id = ?2
                           AND in_poll = (SELECT voting FROM clubs WHERE guild_id = ?1))`,
        )
        .bind(guild, id),
      this.#db.prepare(`${END_VOTES} AND guild_id = ?`).bind(guild),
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
   * Takes everything a person nominated off every list. For the books of a
   * running vote, nothing says who nominated them.
   *
   * @param user - Discord user id.
   */
  async forget(user: string): Promise<void> {
    await this.#db.prepare("DELETE FROM nominations WHERE user_id = ?").bind(user).run();
  }

  /**
   * The catalog books a server nominated or picked, the newest first.
   *
   * @param guild - Server id.
   * @returns Their work ids, each once.
   */
  async works(guild: string): Promise<string[]> {
    const { results } = await this.#db
      .prepare(
        `SELECT work_id, MAX(at) AS at FROM
           (SELECT work_id, nominated_at AS at FROM nominations WHERE guild_id = ?1
            UNION ALL SELECT work_id, picked_at AS at FROM picks WHERE guild_id = ?1)
         WHERE work_id IS NOT NULL GROUP BY work_id ORDER BY at DESC, work_id`,
      )
      .bind(guild)
      .all<{ work_id: string }>();
    return results.map((row) => row.work_id);
  }

  /**
   * Counts questions to the global catalog against the day's limit.
   *
   * @param limit - Most questions a day.
   * @param calls - How many this one counts as.
   * @returns True when it may be asked.
   */
  async countCall(limit: number, calls = 1): Promise<boolean> {
    if (calls > limit) return false;
    // At the limit nothing is written, so a flood costs one read each.
    const counted = await this.#db
      .prepare(
        `INSERT INTO catalog_calls (day, calls) VALUES (?1, ?3)
         ON CONFLICT (day) DO UPDATE SET calls = calls + ?3 WHERE calls + ?3 <= ?2
         RETURNING calls`,
      )
      .bind(Math.floor(this.#now() / DAY_MS), limit, calls)
      .first<number>("calls");
    return counted !== null;
  }

  /** Deletes books on lists nobody finished, and the counts of past days. */
  async purge(): Promise<void> {
    const now = this.#now();
    await this.#db.batch([
      // The books of a vote stay together until the vote itself is old.
      this.#db
        .prepare(
          `DELETE FROM nominations WHERE nominated_at < ?1 AND (in_poll = 0 OR guild_id IN
             (SELECT guild_id FROM clubs WHERE voted_at < ?1))`,
        )
        .bind(now - STALE_MS),
      this.#db.prepare(END_VOTES),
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
   * Notes that a server was checked, so that others come first next time.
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
