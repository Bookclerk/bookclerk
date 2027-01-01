/**
 * Stand-ins for the tests: the hosted bot behind `fetch` and `SOCKETS`, and
 * the host's bindings. The database is the real test kit.
 */

import { createTestDatabase, type TestDatabaseProfile } from "@bookclerk/plugin-sdk/testkit";
import type {
  DiscoverBinding,
  HostWebSocket,
  LibraryBinding,
  PatronsBinding,
  SocketConnectOptions,
  SocketsBinding,
} from "@bookclerk/plugin-sdk/workerd";
import type { Context, GuestState } from "../src/guest.ts";
import type { LibraryBook } from "../src/posts.ts";
import { migrationsFor, STATE_BINDING, Store } from "../src/store.ts";

/** A message to the bot, as the bot reads it. */
export type AsRead = { readonly type: string } & Readonly<Record<string, unknown>>;

/** The parsers of the hosted bot that the tests hold the plugin against. */
interface BotParsers {
  /** Where covers may come from. */
  readonly COVER_HOSTS: readonly string[];
  /** Reads a message from a library. */
  readonly parseFrame: (text: string) => AsRead | undefined;
  /** Reads a registration. */
  readonly parseRegistration: (body: string) => { readonly ok: boolean };
  /** Reads an `Authorization` header. */
  readonly parseCredential: (header: string | null) => { readonly secret: string } | undefined;
}

// Imported by address: the Worker's sources are type-checked with the
// Workers types, which this package does not have.
const TOOLS = new URL("../../../../../tools/discord/", import.meta.url);

/** The hosted bot's own code, an oracle for what the plugin sends. */
export const BOT = {
  ...((await import(new URL("frames.ts", TOOLS).href)) as object),
  ...((await import(new URL("library-key.ts", TOOLS).href)) as object),
} as BotParsers;

/** Discord ids used throughout. */
export const ID = { user: "100000000000000001", guild: "300000000000000001" } as const;

/** A code's hash: 32 bytes as canonical base64url. */
export const HASH = `${"h".repeat(42)}g`;

/** The clock of the tests, Unix milliseconds. */
export const NOW = 1_798_300_000_000;

/** An error as the host throws it. */
export class HostError extends Error {
  /** Wire code. */
  readonly code: string;

  /**
   * Creates an error.
   *
   * @param code - Wire code.
   * @param message - Message.
   */
  constructor(code: string, message = code) {
    super(message);
    this.code = code;
  }
}

/** What the host says of one book. */
type BookMatch = Awaited<ReturnType<NonNullable<DiscoverBinding["matches"]>>>[number];

/** What the host says of a book it knows nothing about. */
export const UNKNOWN_MATCH: BookMatch = {
  known: false,
  percent: 0,
  held: false,
  offers: [],
  radar: [],
};

/** One socket of the fake bot. */
export class FakeSocket {
  /** Everything the plugin sent, read by the bot's own parser. */
  readonly sent: (AsRead | undefined)[] = [];
  /** The text of everything the plugin sent. */
  readonly raw: string[] = [];
  /** The heartbeat the plugin asked for. */
  heartbeat: unknown;
  /** The code the plugin closed it with. */
  closed: number | undefined;
  /** What the next `send` throws. */
  broken: Error | undefined;

  /**
   * Takes a message as the bot would.
   *
   * @param text - The message.
   */
  send(text: string): Promise<void> {
    const { broken } = this;
    this.broken = undefined;
    if (broken !== undefined) return Promise.reject(broken);
    this.raw.push(text);
    this.sent.push(BOT.parseFrame(text));
    return Promise.resolve();
  }

  /**
   * Notes the close.
   *
   * @param code - The close code.
   */
  close(code: number): Promise<void> {
    this.closed = code;
    return Promise.resolve();
  }

  /**
   * Notes the heartbeat.
   *
   * @param heartbeat - The heartbeat.
   */
  setHeartbeat(heartbeat: unknown): Promise<void> {
    this.heartbeat = heartbeat;
    return Promise.resolve();
  }
}

/** The bot and the host, as one test sees them. */
export interface World {
  /** What the plugin works with. */
  readonly ctx: Context;
  /** The isolate's state. */
  readonly state: GuestState;
  /** The plugin's database. */
  readonly store: Store;
  /** Open sockets. */
  readonly sockets: FakeSocket[];
  /** How each socket was opened. */
  readonly opened: { url: string; options: SocketConnectOptions | undefined }[];
  /** Bodies of registrations. */
  readonly registrations: Record<string, unknown>[];
  /** Calls to the host's bindings, as `name` and argument. */
  readonly calls: [string, unknown][];
  /** Linked accounts: Discord id to patron id. */
  readonly links: Map<string, string>;
  /** The library's books by edition id; an error is thrown. */
  readonly books: Map<string, LibraryBook | Error>;
  /** What the host says of books, by title. */
  readonly matches: Map<string, BookMatch>;
  /** What the next `connect` throws, first first. */
  readonly refusals: Error[];
  /** Replaces settings, bindings or the clock. */
  with(change: Partial<Context>): Context;
  /** Stops the database. */
  close(): Promise<void>;
}

/**
 * A book of the library.
 *
 * @param n - Tells books apart.
 * @param extra - What to change.
 * @returns The book, with one edition `e<n>`.
 */
export function book(n: number, extra: Partial<LibraryBook> = {}): LibraryBook {
  return {
    workId: `w${String(n)}`,
    kind: "book",
    title: `Book ${String(n)}`,
    genres: [],
    names: [{ kind: "author", id: "a", name: "Ann Author" }],
    editions: [{ editionId: `e${String(n)}`, title: `Book ${String(n)}`, mediaKind: "audio" }],
    held: true,
    ...extra,
  };
}

/**
 * A fresh world.
 *
 * @param profile - The database's capability profile.
 * @returns The world.
 */
export async function world(profile: TestDatabaseProfile = "first-party"): Promise<World> {
  const db = await createTestDatabase({ profile, migrations: migrationsFor(STATE_BINDING) });
  const sockets: FakeSocket[] = [];
  const opened: World["opened"] = [];
  const registrations: Record<string, unknown>[] = [];
  const calls: [string, unknown][] = [];
  const links = new Map<string, string>();
  const books = new Map<string, LibraryBook | Error>();
  const matches = new Map<string, BookMatch>();
  const refusals: Error[] = [];
  const socketsBinding = {
    connect: (url: string, options?: SocketConnectOptions) => {
      opened.push({ url, options });
      const refusal = refusals.shift();
      if (refusal !== undefined) return Promise.reject(refusal);
      const socket = new FakeSocket();
      sockets.push(socket);
      return Promise.resolve(socket as unknown as HostWebSocket);
    },
    getWebSockets: () => Promise.resolve(sockets as unknown as HostWebSocket[]),
  } as unknown as SocketsBinding;
  const patrons = {
    linked: (id: string) => Promise.resolve(links.get(id)),
    unlink: (id: string) => {
      calls.push(["unlink", id]);
      links.delete(id);
      return Promise.resolve();
    },
    redeemCode: (params: { externalId?: string }) => {
      calls.push(["redeemCode", params]);
      if (params.externalId === undefined) return Promise.resolve(undefined);
      links.set(params.externalId, "7");
      return Promise.resolve("7");
    },
  } as unknown as PatronsBinding;
  const library = {
    books: {
      search: (search: unknown) => {
        calls.push(["search", search]);
        const found = [...books.values()].filter((one) => !(one instanceof Error));
        return Promise.resolve({ books: found.map((one) => ({ ...one, authors: "A, B" })) });
      },
      get: (lookup: { book: { editionId?: string; workId?: string } }) => {
        calls.push(["get", lookup]);
        const found =
          (lookup.book.workId === undefined
            ? books.get(lookup.book.editionId ?? "")
            : [...books.values()].find(
                (one) => !(one instanceof Error) && one.workId === lookup.book.workId,
              )) ?? new HostError("not_found");
        return found instanceof Error ? Promise.reject(found) : Promise.resolve(found);
      },
    },
  } as unknown as LibraryBinding;
  const shelf = (id: string, count: number): { shelfId: string; title: string; books: number } => ({
    shelfId: id,
    title: id,
    books: count,
  });
  const discover = {
    shelves: {
      list: () => Promise.resolve([shelf("none", 0), shelf("s1", 2), shelf("s2", 30)]),
      get: ({ shelfId, limit = 0 }: { shelfId: string; limit?: number }) => {
        calls.push(["shelf", shelfId]);
        const count = shelfId === "s1" ? 2 : limit;
        // The first book is on both shelves.
        const titles = Array.from({ length: count }, (_, at) =>
          at === 0 ? "Everywhere" : `${shelfId} ${String(at)}`,
        );
        return Promise.resolve({ books: titles.map((title) => ({ title, listings: [] })) });
      },
    },
    matches: (query: { books: readonly { title: string }[]; withOffers?: boolean }) => {
      calls.push(["matches", query]);
      // A store that never answers.
      if (query.withOffers && query.books.some(({ title }) => title === "Slow"))
        return new Promise(() => undefined);
      return Promise.resolve(
        query.books.map(({ title }) => matches.get(title) ?? { ...UNKNOWN_MATCH }),
      );
    },
  } as unknown as DiscoverBinding;
  const ctx: Context = {
    settings: { libraryName: "Maple Street", postNewBooks: true },
    fetch: (_url, init) => {
      registrations.push(JSON.parse(String(init.body)) as Record<string, unknown>);
      const id = String(registrations.length).padStart(22, "L");
      return Promise.resolve(new Response(JSON.stringify({ id }), { status: 201 }));
    },
    db: db.binding,
    sockets: socketsBinding,
    patrons,
    library,
    discover,
    now: () => NOW,
  };
  return {
    ctx,
    state: { opening: undefined },
    store: new Store(db.binding),
    sockets,
    opened,
    registrations,
    calls,
    links,
    books,
    matches,
    refusals,
    with: (change) => ({ ...ctx, ...change }),
    close: () => db.close(),
  };
}
