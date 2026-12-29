/**
 * What the plugin keeps in its `DISCORD_STATE` database: this library's
 * sign-in to the bot, the servers connected to it, and new books on their
 * way to them. Who is linked is not here: the host keeps those links.
 */

import type {
  DatabaseBinding,
  DbValue,
  PluginMigration,
  PreparedStatement,
} from "@bookclerk/plugin-sdk/workerd";

/** Binding name of the database in `plugin.toml`. */
export const STATE_BINDING = "DISCORD_STATE";

/** Most new books kept until the next post; the rest is only counted. */
export const MAX_FRESH = 1000;

/** `tried_ms` of a post that is not part of a finished round yet. */
const DRAFT = -1;

/** The tables. */
const TABLES: readonly string[] = [
  // One row at most, `slot` = "bot". The secret is only ever written as part
  // of the header, a form every log of the host blanks.
  "CREATE TABLE IF NOT EXISTS discord_sign_in (slot TEXT NOT NULL PRIMARY KEY, library TEXT NOT NULL, header TEXT NOT NULL)",
  "CREATE TABLE IF NOT EXISTS discord_servers (guild TEXT NOT NULL PRIMARY KEY)",
  // Editions acquired since the last post.
  "CREATE TABLE IF NOT EXISTS discord_fresh (edition TEXT NOT NULL PRIMARY KEY, at_ms INTEGER NOT NULL)",
  // Works that were posted, so that a second download posts nothing.
  "CREATE TABLE IF NOT EXISTS discord_announced (work TEXT NOT NULL PRIMARY KEY)",
  // Posts the bot has not confirmed yet, one per server, and drafts.
  "CREATE TABLE IF NOT EXISTS discord_posts (id TEXT NOT NULL PRIMARY KEY, guild TEXT NOT NULL, body TEXT NOT NULL, at_ms INTEGER NOT NULL, tried_ms INTEGER NOT NULL)",
  // Links and connections the bot may still call too late.
  "CREATE TABLE IF NOT EXISTS discord_agreed (nonce TEXT NOT NULL PRIMARY KEY, kind TEXT NOT NULL, who TEXT NOT NULL, at_ms INTEGER NOT NULL)",
];

/** The database's one migration so far. */
const MIGRATION: PluginMigration = {
  id: "discord-state-v1",
  operations: TABLES.map((value) => ({ kind: "schema", value })),
};

/**
 * The `databaseMigrations` answer.
 *
 * @param binding - Binding name from `plugin.toml`.
 * @returns The migrations of {@link STATE_BINDING}, none for another name.
 */
export function migrationsFor(binding: string): PluginMigration[] {
  return binding === STATE_BINDING ? [MIGRATION] : [];
}

/** How the library signs in to the bot. */
export interface SignIn {
  /** The id the bot gave it. */
  readonly library: string;
  /** Its secret. Never logged. */
  readonly secret: string;
}

/**
 * The `Authorization` header a library signs in with.
 *
 * @param signIn - Its sign-in.
 * @returns The header's value. Never logged.
 */
export function headerOf(signIn: SignIn): string {
  return `Bearer ${signIn.library}.${signIn.secret}`;
}

/** A post waiting for the bot's word that it is up. */
export interface Post {
  /** Its id, the same each time it is sent. */
  readonly id: string;
  /** The server. */
  readonly guild: string;
  /** The message to the bot, as text. */
  readonly body: string;
}

/** Something the library agreed to for a person. */
export interface Agreed {
  /** Linked a person, or connected a server. */
  readonly kind: "link" | "pair";
  /** Discord id of the person or the server. */
  readonly who: string;
}

/**
 * A TEXT value.
 *
 * @param value - The text.
 * @returns The bind value.
 */
function text(value: string): DbValue {
  return { kind: "text", value };
}

/**
 * An INTEGER value.
 *
 * @param value - A whole number.
 * @returns The bind value.
 */
function int(value: number): DbValue {
  return { kind: "int64", value: BigInt(value) };
}

/** The plugin's database. */
export class Store {
  /** The binding. */
  readonly #db: DatabaseBinding;

  /**
   * Wraps the binding.
   *
   * @param db - The `DISCORD_STATE` binding.
   */
  constructor(db: DatabaseBinding) {
    this.#db = db;
  }

  /**
   * A statement with its values.
   *
   * @param sql - The statement.
   * @param values - Its values.
   * @returns The bound statement.
   */
  #sql(sql: string, ...values: DbValue[]): PreparedStatement {
    return this.#db.prepare(sql).bind(...values);
  }

  /**
   * Reads rows of TEXT columns.
   *
   * @param statement - The query.
   * @param columns - The columns.
   * @returns The columns of each row, in order.
   * @throws The binding's error, and an `Error` for a value of another type.
   */
  async #read(statement: PreparedStatement, ...columns: string[]): Promise<string[][]> {
    const { results } = await statement.all();
    return (results ?? []).map((row) =>
      columns.map((column) => {
        const value = row[column];
        if (value?.kind !== "text") throw new Error(`${column} is not text`);
        return value.value;
      }),
    );
  }

  /**
   * The library's sign-in.
   *
   * @returns The sign-in, or `undefined` before the first registration.
   */
  async signIn(): Promise<SignIn | undefined> {
    const [row] = await this.#read(
      this.#sql("SELECT library, header FROM discord_sign_in WHERE slot = ?", text("bot")),
      "library",
      "header",
    );
    const [library, header] = row ?? [];
    if (library === undefined || header === undefined) return undefined;
    return { library, secret: header.slice(headerOf({ library, secret: "" }).length) };
  }

  /**
   * Keeps a new sign-in, unless another computer that runs this plugin was
   * faster.
   *
   * @param signIn - The sign-in the bot confirmed.
   * @returns The sign-in that counts.
   */
  async keepSignIn(signIn: SignIn): Promise<SignIn> {
    await this.#sql(
      "INSERT OR IGNORE INTO discord_sign_in (slot, library, header) VALUES (?, ?, ?)",
      text("bot"),
      text(signIn.library),
      text(headerOf(signIn)),
    ).run();
    return (await this.signIn()) ?? signIn;
  }

  /**
   * Forgets a sign-in the bot no longer knows, and with it the connected
   * servers, which the bot has forgotten too.
   *
   * @param library - The id that was refused.
   */
  async dropSignIn(library: string): Promise<void> {
    if ((await this.signIn())?.library !== library) return;
    await this.#db.batch([
      this.#sql("DELETE FROM discord_sign_in WHERE library = ?", text(library)).asRun(),
      this.#sql("DELETE FROM discord_servers").asRun(),
      this.#sql("DELETE FROM discord_posts").asRun(),
    ]);
  }

  /**
   * The connected servers.
   *
   * @returns Their Discord ids.
   */
  async servers(): Promise<string[]> {
    const rows = await this.#read(
      this.#sql("SELECT guild FROM discord_servers ORDER BY guild LIMIT 100"),
      "guild",
    );
    return rows.flat();
  }

  /**
   * Connects a server.
   *
   * @param guild - Its Discord id.
   */
  async addServer(guild: string): Promise<void> {
    await this.#sql("INSERT OR IGNORE INTO discord_servers (guild) VALUES (?)", text(guild)).run();
  }

  /**
   * Disconnects a server and drops what was on its way there.
   *
   * @param guild - Its Discord id.
   */
  async dropServer(guild: string): Promise<void> {
    await this.#db.batch([
      this.#sql("DELETE FROM discord_servers WHERE guild = ?", text(guild)).asRun(),
      this.#sql("DELETE FROM discord_posts WHERE guild = ?", text(guild)).asRun(),
    ]);
  }

  /**
   * Remembers what the library agreed to, until the bot would have said
   * that it came too late. Someone who was there already is remembered only
   * while an earlier question for them may still turn out too late.
   *
   * @param nonce - The question.
   * @param agreed - What was agreed to.
   * @param added - Whether they were not there before.
   * @param now - Unix milliseconds.
   */
  async agree(nonce: string, agreed: Agreed, added: boolean, now: number): Promise<void> {
    // What was agreed to before has ended since, so it keeps nothing.
    if (added)
      await this.#sql(
        "DELETE FROM discord_agreed WHERE kind = ? AND who = ?",
        text(agreed.kind),
        text(agreed.who),
      ).run();
    else if (!(await this.#agreed(agreed))) return;
    await this.#sql(
      "INSERT OR IGNORE INTO discord_agreed (nonce, kind, who, at_ms) VALUES (?, ?, ?, ?)",
      text(nonce),
      text(agreed.kind),
      text(agreed.who),
      int(now),
    ).run();
  }

  /**
   * Whether a question for the same person or server is remembered.
   *
   * @param agreed - Who, and as what.
   * @returns True when one is.
   */
  async #agreed(agreed: Agreed): Promise<boolean> {
    const rows = await this.#read(
      this.#sql(
        "SELECT who FROM discord_agreed WHERE kind = ? AND who = ? LIMIT 1",
        text(agreed.kind),
        text(agreed.who),
      ),
      "who",
    );
    return rows.length > 0;
  }

  /**
   * Takes back what was agreed to for a question.
   *
   * @param nonce - The question.
   * @returns What ends with it, or `undefined` when that was never noted or
   *   another question for the same person or server still holds.
   */
  async takeAgreed(nonce: string): Promise<Agreed | undefined> {
    const [row] = await this.#read(
      this.#sql("SELECT kind, who FROM discord_agreed WHERE nonce = ?", text(nonce)),
      "kind",
      "who",
    );
    const [kind, who] = row ?? [];
    if (who === undefined) return undefined;
    await this.#sql("DELETE FROM discord_agreed WHERE nonce = ?", text(nonce)).run();
    const agreed: Agreed = { kind: kind === "link" ? "link" : "pair", who };
    return (await this.#agreed(agreed)) ? undefined : agreed;
  }

  /**
   * Notes a new book for the next post.
   *
   * @param edition - Its edition id.
   * @param now - Unix milliseconds.
   */
  async addFresh(edition: string, now: number): Promise<void> {
    await this.#sql(
      "INSERT OR IGNORE INTO discord_fresh (edition, at_ms) VALUES (?, ?)",
      text(edition),
      int(now),
    ).run();
  }

  /**
   * The new books waiting for the next post, the first first.
   *
   * @returns At most {@link MAX_FRESH} edition ids.
   */
  async fresh(): Promise<string[]> {
    const rows = await this.#read(
      this.#sql(
        "SELECT edition FROM discord_fresh ORDER BY at_ms, edition LIMIT ?",
        int(MAX_FRESH),
      ),
      "edition",
    );
    return rows.flat();
  }

  /** Forgets the new books waiting for a post. */
  async clearFresh(): Promise<void> {
    await this.#sql("DELETE FROM discord_fresh").run();
  }

  /**
   * Whether a work was posted before.
   *
   * @param work - The library's work id.
   * @returns True when it was.
   */
  async announced(work: string): Promise<boolean> {
    const rows = await this.#read(
      this.#sql("SELECT work FROM discord_announced WHERE work = ?", text(work)),
      "work",
    );
    return rows.length > 0;
  }

  /**
   * Turns waiting books into posts: afterwards the books are posted, or on
   * their way, exactly once. All posts together can be larger than one
   * request may be, so each is written down on its own as a draft, which
   * nothing sends. One last step makes them count and forgets the books; a
   * round that stops before it starts over.
   *
   * @param editions - The editions dealt with.
   * @param works - The works the posts speak of.
   * @param posts - One post per server, possibly none.
   * @param now - Unix milliseconds.
   */
  async queue(
    editions: readonly string[],
    works: readonly string[],
    posts: readonly Post[],
    now: number,
  ): Promise<void> {
    const each = (sql: string, rows: DbValue[][]): PreparedStatement[] =>
      rows.length === 0 ? [] : [this.#db.prepare(sql).bindEach(rows).asRun()];
    await this.#sql("DELETE FROM discord_posts WHERE tried_ms = ?", int(DRAFT)).run();
    for (const post of posts)
      await this.#sql(
        "INSERT OR IGNORE INTO discord_posts (id, guild, body, at_ms, tried_ms) VALUES (?, ?, ?, ?, ?)",
        text(post.id),
        text(post.guild),
        text(post.body),
        int(now),
        int(DRAFT),
      ).run();
    await this.#db.batch([
      this.#sql("UPDATE discord_posts SET tried_ms = 0 WHERE tried_ms = ?", int(DRAFT)).asRun(),
      ...each(
        "INSERT OR IGNORE INTO discord_announced (work) VALUES (?)",
        works.map((work) => [text(work)]),
      ),
      ...each(
        "DELETE FROM discord_fresh WHERE edition = ?",
        editions.map((edition) => [text(edition)]),
      ),
    ]);
  }

  /**
   * Posts the bot has not confirmed: the untried first, then the ones tried
   * longest ago. Their texts are read one by one, since a reply has a limit
   * too.
   *
   * @param limit - Most posts.
   * @returns The posts.
   */
  async posts(limit: number): Promise<Post[]> {
    const rows = await this.#read(
      this.#sql(
        "SELECT id, guild FROM discord_posts WHERE tried_ms >= 0 ORDER BY tried_ms, at_ms, id LIMIT ?",
        int(limit),
      ),
      "id",
      "guild",
    );
    const posts: Post[] = [];
    for (const [id = "", guild = ""] of rows) {
      const [row] = await this.#read(
        this.#sql("SELECT body FROM discord_posts WHERE id = ?", text(id)),
        "body",
      );
      // Settled meanwhile otherwise.
      if (row?.[0] !== undefined) posts.push({ id, guild, body: row[0] });
    }
    return posts;
  }

  /**
   * Notes that posts are being sent.
   *
   * @param ids - The posts, at least one.
   * @param now - Unix milliseconds.
   */
  async tried(ids: readonly string[], now: number): Promise<void> {
    const update = this.#db.prepare("UPDATE discord_posts SET tried_ms = ? WHERE id = ?");
    await this.#db.batch([update.bindEach(ids.map((id) => [int(now), text(id)])).asRun()]);
  }

  /**
   * The server a post is for.
   *
   * @param id - The post.
   * @returns The server, or `undefined` for a post that is not waiting.
   */
  async postServer(id: string): Promise<string | undefined> {
    const [row] = await this.#read(
      this.#sql("SELECT guild FROM discord_posts WHERE id = ?", text(id)),
      "guild",
    );
    return row?.[0];
  }

  /**
   * Forgets a post.
   *
   * @param id - The post.
   */
  async dropPost(id: string): Promise<void> {
    await this.#sql("DELETE FROM discord_posts WHERE id = ?", text(id)).run();
  }

  /**
   * Gives up on posts and forgets agreements from before a moment.
   *
   * @param posts - Posts older than this, Unix milliseconds.
   * @param agreed - Agreements older than this, Unix milliseconds.
   */
  async forgetBefore(posts: number, agreed: number): Promise<void> {
    await this.#db.batch([
      this.#sql("DELETE FROM discord_posts WHERE at_ms < ?", int(posts)).asRun(),
      this.#sql("DELETE FROM discord_agreed WHERE at_ms < ?", int(agreed)).asRun(),
    ]);
  }
}
