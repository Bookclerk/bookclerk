// Book clubs end to end: signed commands in, a stand-in for the catalog and
// one for Discord's API, over the Workers runtime's own database.

import assert from "node:assert/strict";
import { env as bindings } from "cloudflare:test";
import { afterEach, beforeEach, describe, it, vi } from "vitest";

import { DAILY_CALLS, DAILY_BROWSING, type CatalogBooks } from "./catalog.ts";
import {
  Clubs,
  MAX_NOMINATIONS,
  MAX_PER_PERSON,
  MAX_PICKS,
  MAX_POLL,
  STALE_MS,
  START_MS,
} from "./clubs.ts";
import type { Env } from "./env.ts";
import { Routing } from "./routing.ts";
import { rank } from "./recommend.ts";
import {
  bookLabel,
  CLUB_TEXT,
  MAX_ANSWER,
  MAX_CONTENT,
  nominationsMessage,
  picksMessage,
  pickMessage,
  pollMessage,
  TEXT,
  themeMessage,
} from "./render.ts";
import {
  emptyRouting,
  fakeDiscord,
  FakeLibrary,
  ID,
  interact,
  link,
  pair,
  SHUT,
  sign,
  testEnv,
  type,
  type Answered,
  type DiscordCall,
  type From,
} from "./test-support/bot.ts";
import { sections } from "./test-support/sections.ts";
import { handle, purge } from "./worker.ts";

/** Someone who manages the server. */
const MANAGER: From = { permissions: "32", user: "200000000000000009" };

/** A member of the server. */
const MEMBER: From = { permissions: "2048" };

/** Another member. */
const OTHER: From = { permissions: "2048", user: ID.other };

/** Another server. */
const ELSEWHERE = "300000000000000002";

/** Where Discord put the poll. */
const POLL_MESSAGE = "700000000000000001";

/** The catalog id of the one book the stand-in knows. */
const DUNE = "W0123456789ABCDEFGHJKMNPQRS";

/**
 * A work id of the stand-in's shelf.
 *
 * @param at - Which book, below 10.
 * @returns The id.
 */
function work(at: number): string {
  return `W${"0".repeat(25)}${String(at)}`;
}

/** What the stand-in finds for every theme, the best first. */
const SHELF = [
  ["Lamp", 0.9, ["Fiction", "Lighthouses"]],
  ["Keeper", 0.8, ["Fiction", "Secrets"]],
  ["Storm", 0.7, ["Fiction", "Weather"]],
  ["Tide", 0.65, ["Fiction", "SEA STORIES"]],
  ["Rock", 0.6, []],
  ["Wreck", 0.5, ["Fiction"]],
].map(([title, score, genres], at) => ({
  id: work(at),
  title: String(title),
  authors: ["A. Writer"],
  score,
  genres,
  description: "About a *lighthouse*.\nAnd more.",
  audio: at === 0,
}));

/** The clock of the store the tests use directly. */
let now = 0;

/** That store. */
let clubs: Clubs;

/** What the bot asked Discord. */
let discord: DiscordCall[];

/** What Discord answers. */
let reply: (line: string) => Response;

/** What the catalog was asked. */
let asked: string[];

/** A stand-in for the catalog. */
const CATALOG: CatalogBooks = {
  suggest: async (text, limit) => {
    asked.push(`suggest ${text} ${String(limit)}`);
    return { ok: true, value: [{ id: DUNE, title: "Dune", authors: ["Frank Herbert"] }] };
  },
  find: async (text) => {
    asked.push(`find ${text}`);
    if (
      text === DUNE ||
      text === "9780441172719" ||
      text === "0-441-17271-7" ||
      text === "B002V0QK4C"
    )
      return { ok: true, value: [{ id: DUNE, title: "Dune", authors: ["Frank Herbert"] }] };
    return text.startsWith("W") || /^[a-z0-9]{10}$/i.test(text)
      ? { ok: true, value: [] }
      : { ok: false, reason: "invalid" };
  },
  search: async (text, limit) => {
    asked.push(`search ${text} ${String(limit)}`);
    return { ok: true, value: { books: SHELF, meaning: true } };
  },
  books: async (ids) => {
    asked.push(`books ${String(ids.length)}`);
    return { ok: true, value: SHELF.filter((book) => ids.includes(book.id)) };
  },
};

beforeEach(async () => {
  await emptyRouting();
  now = Date.now();
  clubs = new Clubs(bindings.ROUTING, () => now);
  asked = [];
  reply = () => Response.json({ id: POLL_MESSAGE, channel_id: ID.channel });
  discord = fakeDiscord((line) => reply(line));
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/**
 * The bindings with the catalog.
 *
 * @param extra - Bindings to replace.
 * @returns The bindings.
 */
function withCatalog(extra: Partial<Env> = {}): Env {
  return testEnv({ CATALOG, ...extra });
}

/**
 * Nominates books by hand, each as another person.
 *
 * @param count - How many.
 * @param guild - Server id.
 */
async function fill(count: number, guild: string = ID.guild): Promise<void> {
  for (let i = 1; i <= count; i++) {
    const book = { title: `Book ${String(i)}`, authors: `Writer ${String(i)}` };
    const user = String(210_000_000_000_000_000n + BigInt(i));
    assert.equal((await clubs.nominate(guild, user, book)).kind, "added");
  }
}

/**
 * How far the numbers of the list are from its positions.
 *
 * @returns Turns a position, from 1, into the number of that book.
 */
async function offset(): Promise<(position: number) => number> {
  const first = (await clubs.round(ID.guild)).nominations[0]?.id ?? 0;
  return (position) => first + position - 1;
}

/**
 * The text of an answer.
 *
 * @param answer - The answer.
 * @returns Its content.
 */
function textOf(answer: Answered): string | undefined {
  return answer.data?.content;
}

/**
 * Chooses entries of a menu.
 *
 * @param id - The menu.
 * @param values - What was chosen.
 * @param from - Who chose.
 * @returns The first answer.
 */
function choose(id: string, values: number[], from: From = MEMBER): Promise<Answered> {
  return interact(3, { custom_id: id, values: values.map(String) }, from);
}

/**
 * The titles on the test server's list.
 *
 * @returns The titles, oldest first.
 */
async function titles(): Promise<string[]> {
  return (await clubs.round(ID.guild)).nominations.map((book) => book.title);
}

describe("nominating", () => {
  /** Delay a real test-catalog response until after the private acknowledgement. */
  function slowCatalog(): Env {
    return withCatalog({
      CATALOG: {
        ...CATALOG,
        find: async (book) => {
          await new Promise((resolve) => setTimeout(resolve, 650));
          return CATALOG.find(book);
        },
      },
    });
  }

  it("completes a slow private acknowledgement before one public announcement", async () => {
    let release!: () => void;
    const waiting = new Promise<void>((resolve) => {
      release = resolve;
    });
    const env = withCatalog({
      CATALOG: {
        ...CATALOG,
        find: async (book) => {
          await waiting;
          return CATALOG.find(book);
        },
      },
    });
    const body = JSON.stringify({
      type: 2,
      application_id: ID.application,
      token: "interaction-token",
      guild_id: ID.guild,
      channel_id: ID.channel,
      member: { user: { id: ID.user, username: "reader" }, permissions: MEMBER.permissions },
      authorizing_integration_owners: { 0: ID.guild },
      data: { name: "nominate", options: [{ type: 3, name: "book", value: DUNE }] },
    });
    const left: Promise<unknown>[] = [];
    const write = vi.spyOn(Clubs.prototype, "nominate");
    const first = await handle(
      new Request("https://discord.bookclerk.example/v1/interactions", {
        method: "POST",
        body,
        headers: await sign(body),
      }),
      env,
      { waitUntil: (work) => void left.push(work) },
    );
    assert.deepEqual(await first.json(), { type: 5, data: { flags: 64 } });
    assert.equal(discord.length, 0);
    assert.equal(write.mock.calls.length, 0);
    release();
    await Promise.all(left);
    assert.equal(write.mock.calls.length, 1);
    assert.deepEqual(await titles(), ["Dune"]);
    assert.deepEqual(
      discord.map((call) => call.line),
      [
        `PATCH /webhooks/${ID.application}/interaction-token/messages/@original`,
        `POST /webhooks/${ID.application}/interaction-token`,
      ],
    );
    assert.equal(discord[0]?.body.content, CLUB_TEXT.saved);
    const announced = discord[1]?.body;
    assert.equal(
      announced?.content,
      "Nominated **Dune** by Frank Herbert. It is the first on the list.",
    );
    assert.equal(announced?.["flags"], 4);
    assert.deepEqual(announced?.["allowed_mentions"], { parse: [] });
    assert.ok(discord.every((call) => call.authorization === null));
  });

  it("never repeats an uncertain public POST or announces a deferred refusal", async () => {
    const env = slowCatalog();
    const write = vi.spyOn(Clubs.prototype, "nominate");
    reply = (line) => {
      if (line.startsWith("POST")) throw new Error("response lost");
      return Response.json({});
    };
    const answer = await interact(3, { custom_id: `nominate:${DUNE}` }, MEMBER, env);
    assert.deepEqual(answer, { type: 5, data: { flags: 64 } });
    const repeated = await type("nominate", { book: DUNE }, OTHER, env);
    assert.deepEqual(repeated, { type: 5, data: { flags: 64 } });
    assert.deepEqual(
      discord.map((call) => call.line.split(" ")[0]),
      ["PATCH", "POST", "PATCH"],
    );
    assert.equal(discord[2]?.body.content, CLUB_TEXT.again);
    assert.equal(write.mock.calls.length, 2);
    assert.deepEqual(await titles(), ["Dune"]);
  });

  it("keeps an accepted book on the list if the private edit could not be completed", async () => {
    reply = () => new Response("", { status: 403 });
    const answer = await type("nominate", { book: DUNE }, MEMBER, slowCatalog());
    assert.deepEqual(answer, { type: 5, data: { flags: 64 } });
    assert.deepEqual(await titles(), ["Dune"]);
    assert.equal(discord.length, 1);
    assert.match(discord[0]?.line ?? "", /^PATCH /);
  });

  it("keeps a timed out button lookup from adding a stale book", async () => {
    let finish!: (reply: unknown) => void;
    const waiting = new Promise((resolve) => {
      finish = resolve;
    });
    const env = withCatalog({ CATALOG: { ...CATALOG, find: () => waiting } });
    const write = vi.spyOn(Clubs.prototype, "nominate");
    const first = await interact(3, { custom_id: `nominate:${DUNE}` }, MEMBER, env);
    assert.deepEqual(first, { type: 5, data: { flags: 64 } });
    assert.equal(discord[0]?.body.content, CLUB_TEXT.catalogAway);
    finish(await CATALOG.find(DUNE));
    assert.deepEqual(await titles(), []);
    assert.equal(write.mock.calls.length, 0);
    assert.equal(discord.length, 1);
  });

  it("bounds command and catalog limits and never submits an expired lookup", async () => {
    const stalled = { limit: () => new Promise<never>(() => {}) };
    const closed = withCatalog({ LIMIT_COMMANDS: stalled });
    const denied = await interact(3, { custom_id: `nominate:${DUNE}` }, MEMBER, closed);
    assert.equal(textOf(denied), TEXT.commandUnavailable);
    let release!: () => void;
    const gate = new Promise<{ success: boolean }>((resolve) => {
      release = () => resolve({ success: true });
    });
    const blocked = withCatalog({ LIMIT_CLUB: { limit: () => gate } });
    const count = vi.spyOn(Clubs.prototype, "countCall");
    const first = await type("nominate", { book: DUNE }, MEMBER, blocked);
    assert.deepEqual(first, { type: 5, data: { flags: 64 } });
    assert.equal(discord[0]?.body.content, CLUB_TEXT.catalogAway);
    release();
    assert.deepEqual(await titles(), []);
    assert.equal(count.mock.calls.length, 0);
    assert.deepEqual(asked, []);
  });

  it("warns about an unconfirmed write without repeating it", async () => {
    const write = vi
      .spyOn(Clubs.prototype, "nominate")
      .mockRejectedValueOnce(new Error("secret"))
      .mockImplementationOnce(() => new Promise(() => {}));
    const immediate = await type("nominate", { book: DUNE }, MEMBER, withCatalog());
    assert.equal(textOf(immediate), CLUB_TEXT.unconfirmed);
    assert.equal(immediate.data?.flags, 64 | 4);
    const deferred = await type("nominate", { book: DUNE }, MEMBER, withCatalog());
    assert.deepEqual(deferred, { type: 5, data: { flags: 64 } });
    assert.equal(discord[0]?.body.content, CLUB_TEXT.unconfirmed);
    assert.equal(discord.length, 1);
    assert.equal(write.mock.calls.length, 2);
  });

  it("works for someone with no linked library, and shows everyone the book", async () => {
    const answer = await type("nominate", { book: DUNE }, MEMBER, withCatalog());
    assert.equal(answer.type, 4);
    // Not private.
    assert.equal((answer.data?.flags ?? 64) & 64, 0);
    assert.equal(
      textOf(answer),
      "Nominated **Dune** by Frank Herbert. It is the first on the list.",
    );
    assert.deepEqual(asked, [`find ${DUNE}`]);
    const isbn = await type("nominate", { book: "9780441172719" }, OTHER, withCatalog());
    assert.equal(textOf(isbn), CLUB_TEXT.again);
    assert.equal(isbn.data?.flags, 64 | 4);
    const list = await type("nominations", {}, OTHER);
    assert.equal(list.data?.flags, 4);
    assert.match(textOf(list) ?? "", /\(1 of at most 25\):\n- \*\*Dune\*\* by Frank Herbert$/);
    assert.equal(discord.length, 0);
  });

  it("takes a book the catalog lacks by title and author, as plain text", async () => {
    const typed = { book: "My *Zine*", author: "@everyone" };
    const answer = await type("nominate", typed, MEMBER, withCatalog());
    assert.match(textOf(answer) ?? "", /Nominated \*\*My \\\*Zine\\\*\*\* by \\@everyone\./);
    assert.deepEqual(asked, []);
    const same = { book: "my *zine*", author: "@EVERYONE" };
    assert.equal(textOf(await type("nominate", same, OTHER)), CLUB_TEXT.again);
    const bare = await type("nominate", { book: "Dune" }, MEMBER, withCatalog());
    assert.equal(textOf(bare), CLUB_TEXT.needsAuthor);
    const blank = { book: "\u202e", author: "X" };
    assert.equal(textOf(await type("nominate", blank, MEMBER)), CLUB_TEXT.needsAuthor);
  });

  it("says so when the catalog is away or the id is gone", async () => {
    assert.equal(textOf(await type("nominate", { book: DUNE }, MEMBER)), CLUB_TEXT.catalogAway);
    const broken = withCatalog({
      CATALOG: { ...CATALOG, find: () => Promise.reject(new Error("down")) },
    });
    const away = await type("nominate", { book: DUNE }, MEMBER, broken);
    assert.equal(textOf(away), CLUB_TEXT.catalogAway);
    const gone = `W${"0".repeat(26)}`;
    const unknown = await type("nominate", { book: gone }, MEMBER, withCatalog());
    assert.equal(textOf(unknown), CLUB_TEXT.unknownBook);
    const limited = withCatalog({ LIMIT_CLUB: SHUT });
    const busy = await type("nominate", { book: DUNE }, MEMBER, limited);
    assert.equal(textOf(busy), CLUB_TEXT.catalogAway);
  });

  it("limits each person and the list, and only works in a server", async () => {
    assert.equal(textOf(await type("nominate", { book: "x", author: "y" })), CLUB_TEXT.serverOnly);
    for (let i = 0; i < MAX_PER_PERSON; i++)
      await type("nominate", { book: `Mine ${String(i)}`, author: "Me" }, MEMBER);
    const more = await type("nominate", { book: "One more", author: "Me" }, MEMBER);
    assert.equal(textOf(more), CLUB_TEXT.limit);
    await fill(MAX_NOMINATIONS - MAX_PER_PERSON);
    const full = await type("nominate", { book: "Too late", author: "Me" }, OTHER);
    assert.equal(textOf(full), CLUB_TEXT.full);
    // Another server's list is its own.
    const there = { ...MEMBER, guild: ELSEWHERE };
    const other = await type("nominate", { book: "One more", author: "Me" }, there);
    assert.match(textOf(other) ?? "", /^Nominated/);
  });

  it("restricts withdrawal suggestions and removals to the nominator regardless of role", async () => {
    await type("nominate", { book: "Mine", author: "Me" }, MEMBER);
    await type("nominate", { book: "Yours", author: "You" }, OTHER);
    const typing = (from: From): Promise<Answered> =>
      interact(
        4,
        { name: "withdraw", options: [{ type: 3, name: "book", value: "", focused: true }] },
        from,
      );
    const [mine] = (await typing(MEMBER)).data?.choices ?? [];
    assert.equal(mine?.name, "Mine by Me");
    assert.deepEqual((await typing(MANAGER)).data?.choices, []);
    assert.equal(textOf(await type("withdraw", { book: "YOURS" }, MANAGER)), CLUB_TEXT.notYours);
    assert.equal(await clubs.withdraw(ID.guild, Number(mine.value.split(":")[1]), ID.other), false);
    assert.equal(textOf(await type("withdraw", { book: "yours" }, MEMBER)), CLUB_TEXT.notYours);
    const stolen = await type("withdraw", { book: mine.value }, OTHER);
    assert.equal(textOf(stolen), CLUB_TEXT.notYours);
    assert.equal(stolen.data?.flags, 64 | 4);
    const taken = await type("withdraw", { book: mine.value }, MEMBER);
    assert.equal(taken.data?.flags, 4);
    assert.equal(textOf(taken), "Withdrew **Mine** by Me from the nominations.");
    const theirs = await type("withdraw", { book: "YOURS" }, OTHER);
    assert.equal(theirs.data?.flags, 4);
    assert.equal(textOf(theirs), "Withdrew **Yours** by You from the nominations.");
    const empty = await type("nominations", {}, MEMBER);
    assert.equal(textOf(empty), CLUB_TEXT.empty);
    assert.equal(empty.data?.flags, 64 | 4);
  });

  it("announces only a successful removal with escaped title and author and no user identifiers", async () => {
    const book = "@everyone *Mine*";
    await type("nominate", { book, author: "<@123>" }, MEMBER);
    const lost = vi.spyOn(Clubs.prototype, "withdraw").mockResolvedValueOnce(false);
    const denied = await type("withdraw", { book }, MEMBER);
    assert.equal(denied.data?.flags, 64 | 4);
    assert.equal(textOf(denied), CLUB_TEXT.notYours);
    lost.mockRestore();
    const done = await type("withdraw", { book }, MEMBER);
    assert.equal(done.data?.flags, 4);
    assert.equal(
      textOf(done),
      "Withdrew **\\@everyone \\*Mine\\*** by \\<\\@123\\> from the nominations.",
    );
    assert.ok(!JSON.stringify(done).includes(ID.user));
    assert.equal(discord.length, 0);
  });

  it("is forgotten with the person, in every server", async () => {
    await type("nominate", { book: "Mine", author: "Me" }, MEMBER);
    await type("nominate", { book: "Mine", author: "Me" }, { ...MEMBER, guild: ELSEWHERE });
    await type("nominate", { book: "Yours", author: "You" }, OTHER);
    assert.equal(textOf(await type("forget", {}, MEMBER)), TEXT.forgotten);
    assert.deepEqual(await titles(), ["Yours"]);
    assert.deepEqual((await clubs.round(ELSEWHERE)).nominations, []);
  });
});

describe("suggestions", () => {
  /**
   * Types into `/nominate`.
   *
   * @param text - The text so far.
   * @param env - Bindings.
   * @param from - Who types.
   * @returns The suggestions.
   */
  async function typing(
    text: string,
    env: Env = withCatalog(),
    from: From = MEMBER,
  ): Promise<{ name: string; value: string }[] | undefined> {
    const options = [{ type: 3, name: "book", value: text, focused: true }];
    const answer = await interact(4, { name: "nominate", options }, from, env);
    assert.equal(answer.type, 8);
    return answer.data?.choices;
  }

  it("offers the catalog's books by id", async () => {
    assert.deepEqual(await typing("dun"), [{ name: "Dune by Frank Herbert", value: DUNE }]);
    assert.deepEqual(asked, ["suggest dun 10"]);
  });

  it("offers nothing, and asks nothing, when it should not", async () => {
    assert.deepEqual(await typing("d"), []);
    assert.deepEqual(await typing("dune", testEnv()), []);
    assert.deepEqual(await typing("dune", withCatalog({ LIMIT_SUGGEST: SHUT })), []);
    assert.deepEqual(await typing("dune", withCatalog({ LIMIT_CLUB: SHUT })), []);
    assert.deepEqual(await typing("dune", withCatalog(), {}), []);
    const broken = {
      limit: async () => {
        throw new Error("failed");
      },
    };
    assert.deepEqual(await typing("dune", withCatalog({ LIMIT_SUGGEST: broken })), []);
    assert.deepEqual(asked, []);
  });

  it("stops at the day's limit, before the commands do", async () => {
    await clubs.countCall(1);
    const set = (calls: number): Promise<unknown> =>
      bindings.ROUTING.prepare("UPDATE catalog_calls SET calls = ?").bind(calls).run();
    await set(DAILY_BROWSING - 1);
    assert.equal((await typing("dune"))?.length, 1);
    assert.deepEqual(await typing("dune"), []);
    assert.match(
      textOf(await type("nominate", { book: DUNE }, MEMBER, withCatalog())) ?? "",
      /^Nominated/,
    );
    await set(DAILY_CALLS);
    const spent = await type("nominate", { book: DUNE }, OTHER, withCatalog());
    assert.equal(textOf(spent), CLUB_TEXT.catalogAway);
  });

  it("does not wait for a slow catalog", async () => {
    const slow: CatalogBooks = { ...CATALOG, suggest: () => new Promise(() => undefined) };
    assert.deepEqual(await typing("dune", withCatalog({ CATALOG: slow })), []);
  });
});

describe("searching the global catalog", () => {
  /** Checks visibility and that the original search is edited exactly once. */
  async function search(query: string, env: Env = withCatalog(), scope?: string): Promise<string> {
    const options = scope === undefined ? { query } : { query, scope };
    const first = await type("book", { ...options, private: true }, MEMBER, env);
    assert.deepEqual(first, { type: 5, data: { flags: 64 } });
    // Only Lamp has a confirmed audio format. A private query can produce
    // this one public catalog lookup, never a search for what the user typed.
    if (JSON.stringify(discord.at(-1)?.body).includes("Lamp")) {
      assert.deepEqual(discord.shift(), {
        line: "GET https://itunes.apple.com/search?term=Lamp+A.+Writer&media=audiobook&entity=audiobook&country=us&limit=10",
        authorization: null,
        body: {},
      });
    }
    assert.equal(discord.length, 1);
    const edit = discord.shift();
    assert.equal(
      edit?.line,
      `PATCH /webhooks/${ID.application}/interaction-token/messages/@original`,
    );
    assert.deepEqual(edit.body["allowed_mentions"], { parse: [] });
    if (edit.body.content !== undefined) {
      assert.deepEqual(edit.body["components"], []);
      return edit.body.content;
    }
    const wire = JSON.stringify(edit.body);
    assert.doesNotMatch(wire, /Check pricing/);
    assert.doesNotMatch(wire, /View another book|"type":3,/);
    return wire;
  }

  it("acknowledges a signed search while checking the links and fails closed on timeout", async () => {
    vi.spyOn(Routing.prototype, "destination").mockReturnValueOnce(new Promise(() => undefined));
    const body = JSON.stringify({
      type: 2,
      application_id: ID.application,
      token: "interaction-token",
      user: { id: ID.user, username: "reader" },
      data: {
        name: "book",
        options: [
          { type: 5, name: "private", value: true },
          { type: 3, name: "query", value: "my private wish" },
        ],
      },
    });
    const left: Promise<unknown>[] = [];
    const first = await handle(
      new Request("https://discord.bookclerk.example/v1/interactions", {
        method: "POST",
        body,
        headers: await sign(body),
      }),
      withCatalog(),
      { waitUntil: (work) => void left.push(work) },
    );
    assert.deepEqual(await first.json(), { type: 5, data: { flags: 64 } });
    assert.equal(discord.length, 0);
    await Promise.all(left);
    assert.equal(discord[0]?.body.content, TEXT.searchUnavailable);
    assert.deepEqual(asked, []);
  });

  it("shows a cold ranked response that arrives after eight seconds", async () => {
    const cold = {
      ...CATALOG,
      search: async (text: string, limit: number) => {
        await new Promise((resolve) => setTimeout(resolve, 8100));
        return CATALOG.search(text, limit);
      },
    };
    assert.match(await search("The Hobbit", withCatalog({ CATALOG: cold })), /Lamp/);
    assert.deepEqual(asked, ["search The Hobbit 10", "books 1"]);
  });

  it("charges routing and quotas against one deadline and never sends a late fallback", async () => {
    vi.spyOn(Date, "now").mockImplementation(() => now);
    vi.spyOn(Routing.prototype, "destination").mockImplementation(async () => {
      now += 3500;
      return undefined;
    });
    const limit = async () => {
      now += 15_400;
      return { success: true };
    };
    let finish!: (result: unknown) => void;
    const slow = new Promise((resolve) => {
      finish = resolve;
    });
    const env = withCatalog({
      LIMIT_THEMES: { limit },
      CATALOG: { ...CATALOG, search: () => slow },
    });
    const timeout = vi.spyOn(AbortSignal, "timeout");
    const answer = await search("Dune", env);
    assert.equal(answer, TEXT.searchUnavailable);
    assert.ok(timeout.mock.calls.some(([ms]) => ms === 1750));
    finish({ ok: false, reason: "not_loaded" });
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.deepEqual(asked, []);
    assert.deepEqual(discord, []);
  }, 3000);

  it("searches names and themes for unlinked people, even in a paired server", async () => {
    const routing = new Routing(bindings.ROUTING);
    const library = await FakeLibrary.register();
    await pair(routing, ID.guild, library.id, ID.channel);
    for (const query of [
      "Dune",
      "Frank Herbert",
      "The Wheel of Time",
      "a lonely lighthouse keeper",
    ]) {
      assert.match(await search(query), /Lamp.*Writer/);
      assert.deepEqual(asked.splice(0), [`search ${query} 10`, "books 1"]);
    }
    assert.equal(await search("private", withCatalog(), "library"), TEXT.noLink);
    assert.deepEqual(asked, []);
  });

  it("never falls back from a waiting, offline or refusing library and honors an explicit global request", async () => {
    const routing = new Routing(bindings.ROUTING);
    const library = await FakeLibrary.register();
    await routing.reserveLink(ID.user, library.id);
    assert.equal(await search("waiting"), TEXT.linkPending);
    await link(routing, ID.user, library.id);
    assert.equal(await search("private"), TEXT.offline);
    await library.connect();
    const access = library.answer({ kind: "suits", held: false });
    assert.match(await search("Dune", withCatalog(), "global"), /Lamp/);
    assert.equal((await access).question.kind, "suits");
    await type("book", { private: true, query: "secret" }, MEMBER, withCatalog());
    const ask = await library.answer({ kind: "refused", reason: "not_linked" });
    assert.deepEqual(ask.question, { kind: "search", query: "secret", withAccess: true });
    await vi.waitFor(() => assert.equal(discord[0]?.body.content, TEXT.noLink));
    assert.deepEqual(asked, ["search Dune 10", "books 1"]);
  });

  it("uses exact ids and does not turn a missing ISBN or ASIN into an unrelated recommendation", async () => {
    for (const query of ["9780441172719", "0-441-17271-7", "B002V0QK4C", DUNE]) {
      assert.match(await search(query), /Dune[\s\S]*Frank Herbert/);
      assert.deepEqual(asked.splice(0), [`find ${query}`, "books 1"]);
    }
    assert.match(await search("B000000000"), /Nothing in/);
    assert.match(await search("Lighthouse"), /Lamp/);
    assert.deepEqual(asked, [
      "find B000000000",
      "find Lighthouse",
      "search Lighthouse 10",
      "books 1",
    ]);
  });

  it("offers title matches when no ranked index is selected, without weakening filters", async () => {
    const missing = withCatalog({
      CATALOG: { ...CATALOG, search: async () => ({ ok: false, reason: "not_loaded" }) },
    });
    assert.match(await search("Dune", missing), /Titles only/);
    assert.equal(await search("author:Herbert", missing), TEXT.searchUnavailable);
    assert.deepEqual(asked, ["suggest Dune 10", "books 1"]);
  });

  it("replaces the note when search fails and shares the existing catalog budgets", async () => {
    const broken = withCatalog({
      CATALOG: {
        ...CATALOG,
        search: async () => {
          throw new Error("private details");
        },
      },
    });
    assert.equal(await search("Dune", broken), TEXT.searchUnavailable);
    assert.equal(await search("Dune", testEnv()), TEXT.searchUnavailable);
    assert.equal(await search("Dune", withCatalog({ LIMIT_THEMES: SHUT })), TEXT.searchLimited);
    assert.equal(await search("Dune", withCatalog({ LIMIT_CLUB: SHUT })), TEXT.searchLimited);
    await bindings.ROUTING.prepare("UPDATE catalog_calls SET calls = ?")
      .bind(DAILY_BROWSING - 1)
      .run();
    assert.equal(await search("Dune"), TEXT.searchLimited);
    assert.deepEqual(asked, []);
    assert.match(await search(DUNE), /Dune/);
    assert.equal(await search(DUNE), TEXT.searchLimited);
  });

  it("rejects invalid and duplicate scopes instead of guessing where to send a query", async () => {
    const query = { name: "query", type: 3, value: "secret" };
    const scope = (value: unknown) => ({ name: "scope", type: 3, value });
    for (const options of [
      [query, scope(null)],
      [query, scope("all")],
      [query, { ...scope("global"), type: 5 }],
      [query, scope("global"), scope("library")],
    ]) {
      for (const name of ["book", "series", "recommend"]) {
        const first = await interact(2, { name, options }, MEMBER, withCatalog());
        assert.equal(first.data?.content, TEXT.unknown);
      }
    }
    assert.deepEqual(asked, []);
  });
});

describe("recommending for a theme", () => {
  /**
   * Asks for a theme.
   *
   * @param from - Who asks.
   * @param env - Bindings.
   * @returns What the bot shows in the end.
   */
  async function shown(
    from: From = MEMBER,
    env: Env = withCatalog(),
  ): Promise<{ content: string; titles: string[]; buttons: string[] }> {
    discord.length = 0;
    const first = await type("recommend", { query: "light@houses" }, from, env);
    // In a server the answer is for everyone.
    const flags = 0;
    assert.deepEqual(first, { type: 5, data: { flags } });
    const [edit] = discord;
    assert.ok(edit);
    if (edit.body.content !== undefined)
      return { content: edit.body.content, titles: [], buttons: [] };
    const { text, titles, buttons } = sections(edit.body);
    return { content: text, titles, buttons: buttons.filter((id) => id === "propose") };
  }

  it("offers five books to a club with private detail buttons and a nomination form", async () => {
    const { content, titles: found, buttons } = await shown();
    assert.match(content, /^## light\\@houses\n-# Club picks · Private details\n/);
    assert.deepEqual(found, ["1. Lamp", "2. Keeper", "3. Storm", "4. Tide", "5. Rock"]);
    assert.deepEqual(buttons, ["propose"]);
    assert.deepEqual(asked, ["search light@houses 25", "books 6"]);
    assert.match(
      content,
      /\*\*Lamp\*\*\nA\\\. Writer[\s\S]*Audiobook\nAbout a \\\*lighthouse\\\*\\\. And more\\\./,
    );
    const dune = await interact(3, { custom_id: `nominate:${DUNE}` }, MEMBER, withCatalog());
    // A message of its own: the list stays for the others.
    assert.equal(dune.type, 4);
    assert.match(textOf(dune) ?? "", /^Nominated \*\*Dune/);
    const slow = withCatalog({ LIMIT_COMMANDS: SHUT });
    const fast = await interact(3, { custom_id: `nominate:${DUNE}` }, MEMBER, slow);
    assert.equal(textOf(fast), TEXT.tooManyTries);
  });

  it("keeps ranked titles and club exclusions when optional details exhaust the time left", async () => {
    await clubs.nominate(ID.guild, ID.user, { work: work(0), title: "Lamp", authors: "A. Writer" });
    const clock = Date.now.bind(Date);
    let elapsed = 0;
    vi.spyOn(Date, "now").mockImplementation(() => clock() + elapsed);
    const reads = vi.spyOn(Routing.prototype, "tasters");
    const catalog = {
      ...CATALOG,
      search: async (text: string, limit: number) => {
        elapsed += 18_200;
        return CATALOG.search(text, limit);
      },
      books: () => new Promise<never>(() => {}),
    };
    const result = await shown(MEMBER, withCatalog({ CATALOG: catalog }));
    assert.deepEqual(result.titles, ["1. Keeper", "2. Storm", "3. Tide", "4. Rock", "5. Wreck"]);
    assert.deepEqual(result.buttons, ["propose"]);
    assert.equal(reads.mock.calls.length, 0);
    assert.equal(discord.length, 1);
  }, 3000);

  it("lifts what resembles the club's books, and leaves those out", async () => {
    const book = { work: work(3), title: "Tide", authors: "A. Writer" };
    await clubs.nominate(ID.guild, ID.user, book);
    const details = new Map(
      [0, 1, 2, 3, 4].map((at) => [
        work(at),
        {
          description: "",
          genres: at >= 2 ? ["Fiction", "Sea"] : at === 0 ? ["Fiction", "Law"] : ["fiction"],
          audio: false,
          series: "",
        },
      ]),
    );
    const found = [0, 1, 2, 3, 4].map((at) => ({
      work: work(at),
      title: "T",
      authors: "",
      score: 0.9 - at / 25,
    }));
    const order = (club: string[]): string[] =>
      rank(found, details, club).map((one) => one.work.slice(-1));
    assert.deepEqual(order([]), ["0", "1", "2", "3", "4"]);
    assert.deepEqual(order([work(3)]), ["2", "4", "0", "1"]);
    // A genre of half the club's books lifts half as far.
    assert.deepEqual(order([work(3), work(0)]), ["2", "1", "4"]);
    assert.equal((await shown()).titles.includes("4. Tide"), false);
    assert.deepEqual(await clubs.works(ELSEWHERE), []);
  });

  it("keeps mass-produced variants and duplicate titles in reserve for a theme", () => {
    const slogan = "The stars are calling, a funny sci-fi quote";
    const found = [
      "Twin Moons",
      "Graph Paper " + slogan,
      "TWIN — Moons!",
      "Lined Notebook " + slogan,
      "Planner " + slogan,
      "Starlight " + slogan,
      "Orbit " + slogan,
      "Supernova " + slogan,
      "The Last Comet",
    ].map((title, i) => ({ title, authors: "", score: 1 - i / 20, work: work(i) }));
    const plain = { audio: false, description: "", series: "", genres: [] };
    const details = new Map([
      [work(5), { ...plain, audio: true }],
      [work(6), { ...plain, description: "A voyage." }],
      [work(7), { ...plain, series: "Galaxy" }],
    ]);
    const order = (rows: typeof found) => rows.map((row) => row.work.slice(-1));
    assert.deepEqual(order(rank(found, details, [])), [
      "0",
      "5",
      "6",
      "7",
      "8",
      "1",
      "2",
      "3",
      "4",
    ]);
    // Losing optional details must still leave all five slots available.
    assert.deepEqual(order(rank(found, new Map(), [])), [
      "0",
      "8",
      "1",
      "2",
      "3",
      "4",
      "5",
      "6",
      "7",
    ]);
    // Only distinct titles count. A pair sharing a long subtitle is insufficient.
    assert.deepEqual(order(rank(found, details, [work(1)])), [
      "0",
      "3",
      "4",
      "5",
      "6",
      "7",
      "8",
      "2",
    ]);
  });

  it("answers privately in a direct message, with nothing to nominate", async () => {
    const { titles: found, buttons } = await shown({});
    assert.equal(found.length, 5);
    assert.deepEqual(buttons, []);
  });

  it("says when it cannot look or finds nothing", async () => {
    assert.equal((await shown(MEMBER, testEnv())).content, CLUB_TEXT.noTheme);
    const shut = withCatalog({ LIMIT_CLUB: SHUT });
    assert.equal((await shown(MEMBER, shut)).content, CLUB_TEXT.noTheme);
    const with_ = (reply_: unknown): Env =>
      withCatalog({ CATALOG: { ...CATALOG, search: () => Promise.resolve(reply_) } });
    const unloaded = with_({ ok: false, reason: "not_loaded" });
    assert.equal((await shown(MEMBER, unloaded)).content, CLUB_TEXT.noTheme);
    const empty = with_({ ok: true, value: { books: [], meaning: false } });
    assert.equal((await shown(MEMBER, empty)).content, CLUB_TEXT.nothingFound);
    // Without the details the books are still worth showing.
    const books = (): Promise<unknown> => Promise.reject(new Error("cut short"));
    const bare = await shown(MEMBER, withCatalog({ CATALOG: { ...CATALOG, books } }));
    assert.equal(bare.titles.length, 5);
    const often = withCatalog({ LIMIT_THEMES: SHUT });
    assert.equal((await shown(MEMBER, often)).content, CLUB_TEXT.noTheme);
    await clubs.countCall(DAILY_CALLS, DAILY_BROWSING);
    assert.equal((await shown()).content, CLUB_TEXT.noTheme);
    // Nominating a book by its id still works.
    const picked = await type("nominate", { book: DUNE }, MEMBER, withCatalog());
    assert.match(textOf(picked) ?? "", /^Nominated/);
    // Nor does the note stay when the database fails.
    await bindings.ROUTING.prepare("DROP TABLE catalog_calls").run();
    try {
      assert.equal((await shown()).content, CLUB_TEXT.noTheme);
    } finally {
      await bindings.ROUTING.prepare(
        "CREATE TABLE catalog_calls (day INTEGER PRIMARY KEY, calls INTEGER NOT NULL) STRICT",
      ).run();
    }
  });

  it("does not start a list in a server that never added the bot", async () => {
    const personal = { ...MEMBER, personal: true };
    const { titles: found, buttons } = await shown(personal);
    assert.equal(found.length, 5);
    assert.deepEqual(buttons, []);
    const id = `nominate:${DUNE}`;
    const pressed = await interact(3, { custom_id: id }, personal, withCatalog());
    assert.equal(textOf(pressed), CLUB_TEXT.serverOnly);
    assert.equal(pressed.type, 4);
    assert.equal(pressed.data?.flags, 64 | 4);
  });

  it("keeps native sections, formats and nomination access without Embed Links", async () => {
    const { content, titles: found, buttons } = await shown({ ...MEMBER, bot: "3072" });
    assert.equal(found.length, 5);
    assert.match(content, /Audiobook/);
    assert.deepEqual(buttons, ["propose"]);
  });
});

describe("club lookups", () => {
  it("shares each list by default and keeps a private lookup visible only to the caller", async () => {
    await fill(1);
    const [first] = (await clubs.round(ID.guild)).nominations;
    assert.ok(first);
    await clubs.pick(ID.guild, first.id);
    await fill(1);
    for (const name of ["nominations", "picks"]) {
      const shared = await type(name, {}, MEMBER);
      assert.equal(shared.data?.flags, 4);
      for (const value of [false, true]) {
        const options = [{ name: "private", type: 5, value }];
        const answer = await interact(2, { name, options }, MEMBER);
        assert.equal(textOf(answer), textOf(shared));
        assert.equal(answer.data?.flags, value ? 64 | 4 : 4);
      }
    }
    assert.equal(discord.length, 0);
  });
});

describe("a vote", () => {
  it("requires a server install for club commands and controls, and the bot's own poll permission", async () => {
    await fill(2);
    for (const outside of [{}, { ...MANAGER, personal: true }]) {
      for (const command of ["vote", "pick", "clearclub", "nominations", "picks"])
        assert.equal(textOf(await type(command, {}, outside)), CLUB_TEXT.serverOnly);
      assert.equal(textOf(await choose("vote:3", [1, 2], outside)), CLUB_TEXT.serverOnly);
      assert.equal(textOf(await choose("pick", [1], outside)), CLUB_TEXT.serverOnly);
      const clear = await interact(3, { custom_id: "clearclub" }, outside);
      assert.equal(textOf(clear), CLUB_TEXT.serverOnly);
    }
    const mute = { ...MEMBER, bot: "19456" };
    assert.equal(textOf(await type("vote", {}, mute)), CLUB_TEXT.cannotPoll);
    assert.equal(textOf(await choose("vote:3", [1, 2], mute)), CLUB_TEXT.cannotPoll);
    assert.equal((await titles()).length, 2);
  });

  it("posts the shortlist with a poll and forgets who nominated", async () => {
    await fill(1);
    assert.equal(textOf(await type("vote", {}, MANAGER)), CLUB_TEXT.tooFew);
    await type("nominate", { book: "Mine", author: "Me" }, MEMBER);
    const answer = await type("vote", {}, MEMBER);
    assert.equal(answer.type, 4);
    assert.equal((answer.data?.flags ?? 64) & 64, 0);
    assert.match(textOf(answer) ?? "", /shortlist:\n- \*\*Book 1\*\* by Writer 1\n- \*\*Mine\*\*/);
    assert.equal(answer.data?.poll?.duration, 72);
    assert.deepEqual(
      answer.data.poll.answers.map((one) => one.poll_media.text),
      ["Book 1 by Writer 1", "Mine by Me"],
    );
    const users = await bindings.ROUTING.prepare(
      "SELECT COUNT(user_id) AS n FROM nominations",
    ).first("n");
    assert.equal(users, 0);
    assert.deepEqual((await clubs.round(ID.guild)).poll, {
      channel: ID.channel,
      message: POLL_MESSAGE,
    });
    assert.equal(discord[0]?.authorization, null);

    const late = await type("nominate", { book: "Late", author: "Me" }, OTHER);
    assert.equal(textOf(late), CLUB_TEXT.voting);
    assert.equal(textOf(await type("withdraw", { book: "Mine" }, MANAGER)), CLUB_TEXT.notYours);
    assert.match(textOf(await type("nominations", {}, MEMBER)) ?? "", /^The vote is on/);
  });

  it("lets a member authorized by Discord choose when the list is longer than a poll", async () => {
    await fill(MAX_POLL + 2);
    const asks = await type("vote", {}, MEMBER);
    assert.equal(asks.data?.flags, 64 | 4);
    const [menu] = asks.data?.components?.[0]?.components ?? [];
    assert.equal(menu?.custom_id, "vote:3");
    assert.equal(menu.options?.length, MAX_POLL + 2);
    assert.equal((await titles()).length, MAX_POLL + 2);
    const ids = menu.options.map((one) => Number(one.value));
    const posted = await choose("vote:3", ids.slice(1, 4));
    assert.equal(posted.data?.poll?.answers.length, 3);
    assert.deepEqual(await titles(), ["Book 2", "Book 3", "Book 4"]);
    const during = textOf(await type("nominations", {}, MEMBER)) ?? "";
    assert.match(during, /\n9 more wait for the next round\.$/);
    // The menu is still there, but a second poll would split the votes.
    assert.equal(textOf(await choose("vote:3", ids.slice(0, 3))), CLUB_TEXT.running);
    assert.equal(textOf(await type("vote", {}, MANAGER)), CLUB_TEXT.running);
    assert.deepEqual(await titles(), ["Book 2", "Book 3", "Book 4"]);
    // A book that waits cannot win, and is on the list again afterwards.
    assert.equal(textOf(await choose("pick", ids.slice(0, 1))), CLUB_TEXT.changed);
    assert.match(textOf(await choose("pick", ids.slice(1, 2))) ?? "", /^The next read is/);
    assert.equal((await titles()).length, MAX_POLL - 1);
    assert.ok((await titles()).includes("Book 1"));
  });

  it("works on when Discord does not say where the poll is", async () => {
    await fill(2);
    reply = () => new Response("", { status: 404 });
    await type("vote", {}, MANAGER);
    assert.equal((await clubs.round(ID.guild)).voting, true);
    assert.ok((textOf(await type("pick", {}, MANAGER)) ?? "").startsWith(CLUB_TEXT.noTally));
    // Another manager was as quick: there is one poll.
    assert.equal(textOf(await type("vote", {}, MANAGER)), CLUB_TEXT.running);
    // The poll may never have shown up, so it can be posted again later.
    now = Date.now() + START_MS;
    const again = await clubs.startVote(ID.guild, [1, 2].map(await offset()));
    assert.equal(again?.number, 2);
    const place = { channel: ID.channel, message: POLL_MESSAGE };
    await clubs.setPoll(ID.guild, 1, place);
    assert.equal((await clubs.round(ID.guild)).poll, undefined);
    await clubs.setPoll(ID.guild, 2, place);
    assert.deepEqual((await clubs.round(ID.guild)).poll, place);
  });

  it("keeps its books when another manager starts one in the same moment", async () => {
    await fill(3);
    const position = await offset();
    now = Date.now();
    const first = await clubs.startVote(ID.guild, [position(1), position(2)]);
    assert.equal(first?.books.length, 2);
    assert.equal(await clubs.startVote(ID.guild, [position(2), position(3)]), undefined);
    assert.equal(await clubs.pick(ID.guild, position(3)), undefined);
    assert.equal((await clubs.pick(ID.guild, position(1)))?.title, "Book 1");
  });
});

describe("picking", () => {
  /**
   * Starts a vote between two books and answers with its votes.
   *
   * @param votes - Votes for each.
   * @param final - Whether it has ended.
   * @returns What `/pick` shows then.
   */
  async function afterVote(votes: number[], final = true): Promise<DiscordCall> {
    await fill(2);
    const posted = await type("vote", {}, MANAGER);
    discord.length = 0;
    const answers = (posted.data?.poll?.answers ?? []).map((one, at) => ({
      ...one,
      answer_id: at + 1,
    }));
    const answer_counts = votes.map((count, at) => ({ id: at + 1, count, me_voted: false }));
    const results = { is_finalized: final, answer_counts };
    reply = () => Response.json({ poll: { answers, results } });
    assert.deepEqual(await type("pick", {}, MEMBER), { type: 5, data: { flags: 64 } });
    const [read, edit] = discord;
    assert.equal(read?.line, `GET /channels/${ID.channel}/messages/${POLL_MESSAGE}`);
    assert.equal(read.authorization, "Bot test-bot-token");
    assert.ok(edit);
    return edit;
  }

  it("counts the votes and leaves the choice to the person who used /pick", async () => {
    const edit = await afterVote([2, 5]);
    assert.match(edit.body.content, /^The poll has ended\. \*\*Book 2\*\* .* with 5 votes\./);
    const rows = edit.body["components"] as {
      components: { options: { label: string; value: string }[] }[];
    }[];
    const options = rows[0]?.components[0]?.options ?? [];
    assert.deepEqual(
      options.map((one) => one.label),
      ["Book 2", "Book 1"],
    );
    const id = Number(options[0]?.value);
    // A menu of one server names nothing in another.
    const there = await choose("pick", [id], { ...MANAGER, guild: ELSEWHERE });
    assert.equal(textOf(there), CLUB_TEXT.changed);
    const picked = await choose("pick", [id]);
    assert.equal(picked.type, 4);
    assert.match(textOf(picked) ?? "", /^The next read is \*\*Book 2\*\* by Writer 2\./);
    assert.equal(textOf(await choose("pick", [id])), CLUB_TEXT.changed);
    assert.deepEqual(await clubs.round(ID.guild), {
      voting: false,
      nominations: [],
      waiting: [],
    });

    const history = await type("picks", {}, MEMBER);
    assert.equal(history.data?.flags, 4);
    const picks = textOf(history) ?? "";
    assert.match(picks, /^This server's picks\n- \*\*Book 2\*\* by Writer 2, <t:[0-9]+:D>$/);
    const again = await type("nominate", { book: "Book 2", author: "Writer 2" }, MEMBER);
    assert.match(textOf(again) ?? "", /picked it before, <t:/);
  });

  it("says when books are level, when nobody voted and when the poll is open", async () => {
    const level = (await afterVote([1, 1])).body.content;
    assert.match(level, /2 books are level, with 1 vote each:\n- \*\*Book 1/);
    await clubs.clear(ID.guild);
    reply = () => Response.json({ id: POLL_MESSAGE, channel_id: ID.channel });
    assert.match((await afterVote([], false)).body.content, /still open\. Nobody has voted/);
  });

  it("can do without a vote, but not without a book", async () => {
    assert.equal(textOf(await type("pick", {}, MANAGER)), CLUB_TEXT.empty);
    const empty = await type("picks", {}, MEMBER);
    assert.equal(textOf(empty), CLUB_TEXT.noPicks);
    assert.equal(empty.data?.flags, 64 | 4);
    await fill(1);
    const asks = await type("pick", {}, MANAGER);
    assert.equal(asks.data?.flags, 64 | 4);
    assert.equal(asks.data?.components?.[0]?.components[0]?.options?.length, 1);
  });

  it("keeps a bounded number of picks", async () => {
    for (let i = 0; i <= MAX_PICKS; i++) {
      await clubs.nominate(ID.guild, ID.user, { title: `P${String(i)}`, authors: "" });
      const [book] = (await clubs.round(ID.guild)).nominations;
      assert.ok(book);
      await clubs.pick(ID.guild, book.id);
    }
    const picks = await clubs.picks(ID.guild);
    assert.equal(picks.length, MAX_PICKS);
    assert.equal(picks[0]?.title, `P${String(MAX_PICKS)}`);
    assert.match(textOf(await type("picks", {}, MEMBER)) ?? "", /latest picks/);
  });
});

describe("what is kept", () => {
  it("is deleted only after the person who used /clearclub confirms", async () => {
    await fill(2);
    const asks = await type("clearclub", {}, MEMBER);
    assert.equal(asks.data?.flags, 64 | 4);
    assert.equal(asks.data?.components?.[0]?.components[0]?.custom_id, "clearclub");
    assert.equal((await titles()).length, 2);
    const done = await interact(3, { custom_id: "clearclub" }, MEMBER);
    assert.equal(textOf(done), CLUB_TEXT.cleared);
    assert.deepEqual(await titles(), []);
  });

  it("goes with the bot, once Discord says it left", async () => {
    await fill(1);
    await fill(1, ELSEWHERE);
    await bindings.ROUTING.prepare("UPDATE clubs SET checked_at = 0").run();
    reply = () => new Response("", { status: 500 });
    await purge(testEnv());
    // Checked again another day, behind the others.
    assert.deepEqual(await clubs.unchecked(10), []);
    assert.equal((await titles()).length, 1);
    await bindings.ROUTING.prepare("UPDATE clubs SET checked_at = 0").run();
    // A block on the way there is not Discord saying that the bot left.
    reply = () => new Response("<html>", { status: 403 });
    await purge(testEnv());
    assert.equal((await titles()).length, 1);
    await bindings.ROUTING.prepare("UPDATE clubs SET checked_at = 0").run();
    reply = (line) =>
      line.endsWith(ID.guild) ? Response.json({}) : Response.json({ code: 10004 }, { status: 404 });
    await purge(testEnv());
    assert.deepEqual(await titles(), ["Book 1"]);
    assert.deepEqual((await clubs.round(ELSEWHERE)).nominations, []);
    assert.deepEqual(await clubs.unchecked(10), []);
  });

  it("stops asking Discord when it does not answer", async () => {
    for (let i = 0; i < 5; i++) await fill(1, `31000000000000000${String(i)}`);
    await bindings.ROUTING.prepare("UPDATE clubs SET checked_at = 0").run();
    reply = () => new Response("", { status: 500 });
    await purge(testEnv());
    assert.equal(discord.length, 3);
    assert.equal((await clubs.unchecked(10)).length, 2);
  });

  it("keeps the books of a running vote together", async () => {
    now -= STALE_MS + 1000;
    await fill(1);
    now = Date.now();
    await type("nominate", { book: "New", author: "Me" }, MEMBER);
    await type("vote", {}, MANAGER);
    await purge(testEnv());
    assert.deepEqual(await titles(), ["Book 1", "New"]);
  });

  it("does not grow old on a list nobody finishes", async () => {
    now -= STALE_MS + 1000;
    await fill(2);
    await clubs.countCall(1);
    const position = await offset();
    assert.ok(await clubs.startVote(ID.guild, [position(1), position(2)]));
    const { DISCORD_BOT_TOKEN: _, ...untold } = testEnv();
    await purge(untold);
    assert.deepEqual(await clubs.round(ID.guild), {
      voting: false,
      nominations: [],
      waiting: [],
    });
    const days = await bindings.ROUTING.prepare("SELECT COUNT(*) AS n FROM catalog_calls").first(
      "n",
    );
    assert.equal(days, 0);
  });
});

describe("club messages", () => {
  it("fit Discord's limits however long the words are", () => {
    const long = (
      id: number,
    ): { id: number; title: string; authors: string; pickedAt: number } => ({
      id,
      title: "*".repeat(200),
      authors: "📚".repeat(100),
      pickedAt: 1e12,
    });
    const books = Array.from({ length: MAX_NOMINATIONS }, (_, i) => long(i + 1));
    const ten = books.slice(0, MAX_POLL);
    const tally = { final: true, votes: ten.map(() => 7) };
    const poll = pollMessage(ten, 32);
    for (const { content } of [
      nominationsMessage({ voting: false, nominations: books, waiting: [] }),
      picksMessage(books),
      pickMessage(ten, tally),
      poll,
    ]) {
      assert.ok(content.length <= MAX_CONTENT, String(content.length));
      assert.match(content, /\nand [0-9]+ more(\n|$)/);
    }
    for (const answer of poll.poll?.answers ?? []) {
      assert.ok(answer.poll_media.text.length <= MAX_ANSWER);
      assert.doesNotMatch(answer.poll_media.text, /\p{Cs}/u);
    }
  });

  it("fit five recommended books in one message", () => {
    const book = { work: work(1), title: "*".repeat(200), authors: "_".repeat(200) };
    const genres = Array.from({ length: 5 }, () => "[".repeat(30));
    const details = { description: "*".repeat(220), genres, audio: true, series: "" };
    const five = Array.from({ length: 5 }, () => ({ book, details }));
    const { embeds = [] } = themeMessage("*".repeat(100), five, { cards: true, buttons: true });
    const size = embeds.reduce(
      (sum, card) => sum + card.title.length + (card.description ?? "").length,
      0,
    );
    assert.ok(size <= 6000, String(size));
    assert.ok(embeds.every((card) => card.title.length <= 256));
  });

  it("name the author only where there is room for it", () => {
    const book = { title: "T".repeat(40), authors: "A Long Name Indeed" };
    assert.equal(bookLabel(book, 100), `${book.title} by A Long Name Indeed`);
    assert.equal(bookLabel(book, 50), book.title);
    assert.equal(bookLabel(book, 57), `${book.title} by A Long Name…`);
    assert.equal(bookLabel({ title: "T", authors: "" }, 100), "T");
  });
});
