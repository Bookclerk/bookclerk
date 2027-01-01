// Ephemeral remote replay. No request supplies an interaction, query, account,
// destination or callback. A fresh key signs the built-in fixtures. Wrangler
// substitutes a local mailbox for all access to Discord, including webhook edits.

import { inTime, RESPONSE, type FirstAnswer } from "./answers.ts";
import { readBooks, readFound, type CatalogBooks } from "./catalog.ts";
import { editAnswer as transport } from "./discord.ts";
import type { Env } from "./env.ts";
import type { Asked } from "./library.ts";
import { isObject } from "./library-key.ts";
import { CASES, type Observation, type ReplayCase } from "./preview-cases.ts";
import { editAnswer, listen } from "./preview-discord.ts";
import { booksMessage, CLUB_TEXT, EPHEMERAL, TEXT, type Message } from "./render.ts";
import { handle, INTERACTIONS_PATH } from "./worker.ts";

/** The entire preview environment. */
interface Preview {
  /** Single-run secret. */
  readonly STAGE_KEY: string;
  /** Expiry in milliseconds, set by Actions. */
  readonly STAGE_UNTIL: string;
  /** The deployed global catalog. */
  readonly CATALOG: CatalogBooks;
}

/**
 * Accepts one scenario only when the run credential matches and is live.
 *
 * @param method - HTTP method.
 * @param path - Path including any query string.
 * @param supplied - Supplied replay key.
 * @param key - Expected credential.
 * @param until - Expiry in milliseconds.
 * @param now - Current time in milliseconds.
 * @returns The approved scenario, or undefined.
 */
export function replayCase(
  method: string,
  path: string,
  supplied: string | null,
  key: string,
  until: string,
  now: number,
): ReplayCase | undefined {
  if (
    method !== "POST" ||
    supplied === null ||
    !/^[0-9a-f]{64}$/.test(supplied) ||
    !/^[0-9a-f]{64}$/.test(key) ||
    !/^[1-9]\d{12}$/.test(until) ||
    !(now < Number(until))
  )
    return undefined;
  const encode = new TextEncoder();
  if (!crypto.subtle.timingSafeEqual(encode.encode(supplied), encode.encode(key))) return undefined;
  return CASES.find((name) => path === "/replay/" + name);
}

/** A private query that must never cross the catalog binding. */
const PRIVATE = "closed shelf";

/** Public queries and a canary shared only by synthetic library cases. */
const INPUT: Readonly<Record<ReplayCase, string>> = {
  title: "the hobbit",
  author: "Jane Austen",
  series: "Harry Potter",
  theme: "survival on Mars",
  recommend: "survival on Mars",
  autocomplete: "the hobbit",
  isbn: "9780261102217",
  asin: "B08G9PRS1K",
  explicit: "dune",
  linked: PRIVATE,
  offline: PRIVATE,
  pending: PRIVATE,
  library: PRIVATE,
  "routing-error": PRIVATE,
  "catalog-error": "dune",
  timeout: "dune",
  "suggest-timeout": "dune",
  "asin-control": "B08G9PRS1K",
  "isbn-control": "9780261102217",
  unsigned: PRIVATE,
};

/** Synthetic application identifier. */
const APPLICATION = "123456789012345678";
/** The only replay user. */
const USER = "200000000000000001";
/** The only replay server. */
const GUILD = "300000000000000001";

/**
 * Signs a command or autocomplete request with a disposable key.
 *
 * @param name - The fixed case.
 * @param token - Its mailbox.
 * @returns Request for the production handler and its public verification key.
 */
async function signed(name: ReplayCase, token: string): Promise<{ request: Request; key: string }> {
  const suggest = name === "autocomplete" || name === "suggest-timeout";
  const scope = name === "explicit" ? "global" : name === "library" ? "library" : undefined;
  const data = {
    name: suggest ? "nominate" : name === "recommend" ? "recommend" : "search",
    options: [
      {
        name: suggest ? "book" : name === "recommend" ? "theme" : "query",
        value: INPUT[name],
        type: 3,
        ...(suggest ? { focused: true } : {}),
      },
      ...(scope ? [{ name: "scope", value: scope, type: 3 }] : []),
    ],
  };
  const body = JSON.stringify({
    type: suggest ? 4 : 2,
    application_id: APPLICATION,
    token,
    data,
    guild_id: GUILD,
    channel_id: "400000000000000001",
    member: { user: { id: USER, username: "reader" }, permissions: "0" },
    app_permissions: "562949953440768",
    authorizing_integration_owners: suggest ? { 0: GUILD } : { 1: USER },
  });
  const pair = (await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  const hex = (b: ArrayBuffer): string =>
    Array.from(new Uint8Array(b), (n) => n.toString(16).padStart(2, "0")).join("");
  const key = hex((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  const timestamp = String(Math.floor(Date.now() / 1000));
  const signature = hex(
    await crypto.subtle.sign(
      "Ed25519",
      pair.privateKey,
      new TextEncoder().encode(timestamp + body),
    ),
  );
  const request = new Request("https://replay.invalid" + INTERACTIONS_PATH, {
    method: "POST",
    body,
    headers: {
      "Content-Type": "application/json",
      "X-Signature-Timestamp": timestamp,
      ...(name === "unsigned" ? {} : { "X-Signature-Ed25519": signature }),
    },
  });
  return { request, key };
}

/**
 * The two D1 reads used by these commands. No database or private link
 * can be reached from the preview.
 *
 * @param scenario - Which synthetic account state to return.
 * @returns A D1 stand-in that refuses unfamiliar statements.
 */
function database(scenario: ReplayCase): D1Database {
  return {
    prepare: (sql: string) => ({
      bind: () => ({
        first: async () => {
          if (sql.includes("INSERT INTO catalog_calls")) return 1;
          if (!sql.includes("FROM links k JOIN libraries l") || scenario === "routing-error")
            throw new Error("database unavailable");
          if (["linked", "offline", "explicit", "pending"].includes(scenario))
            return { id: "selected", name: PRIVATE, waits_until: scenario === "pending" ? 1 : 0 };
          return null;
        },
      }),
    }),
  } as unknown as D1Database;
}

/** Observations local to one invocation. */
class Trace {
  /** Attempted catalog reads, including controls. */
  calls = 0;
  /** Wall time awaiting completed service calls. */
  catalogMs = 0;
  /** A forbidden call attempted to cross the service boundary. */
  blocked = false;
  /** The ranked service explicitly reported an unloaded search snapshot. */
  unloaded = false;
  /** Catalog result count, or -1 when the response did not validate. */
  found = -1;
  /** The selected library received the question. */
  asked = 0;

  /**
   * Which catalog read is allowed at this step.
   *
   * @param name - Fixed scenario.
   * @returns The method, or undefined to block the call.
   */
  private expected(name: ReplayCase): keyof CatalogBooks | undefined {
    if (this.calls === 1) {
      if (name === "autocomplete" || name === "suggest-timeout") return "suggest";
      if (["asin", "isbn", "asin-control", "isbn-control"].includes(name)) return "find";
      return "search";
    }
    if (this.calls !== 2) return undefined;
    if (name === "recommend") return this.found > 0 ? "books" : undefined;
    return this.unloaded ? "suggest" : undefined;
  }

  /**
   * Only known public fixtures may reach the real catalog.
   *
   * @param name - Scenario.
   * @param real - Catalog binding.
   * @returns A monitored service, with fault injection for the controls.
   */
  catalog(name: ReplayCase, real: CatalogBooks): CatalogBooks {
    const call = async (
      method: keyof CatalogBooks,
      query: string,
      invoke: () => Promise<unknown>,
    ): Promise<unknown> => {
      this.calls++;
      if (INPUT[name] === PRIVATE || query !== INPUT[name] || method !== this.expected(name)) {
        this.blocked = true;
        throw new Error("blocked catalog call");
      }
      if (name === "catalog-error") throw new Error("unavailable");
      if (name === "timeout" || name === "suggest-timeout") return new Promise<never>(() => {});
      const at = Date.now();
      try {
        const reply = name.endsWith("-control")
          ? {
              ok: true,
              value: [{ id: "W" + "0".repeat(26), title: "Fixture", authors: ["Reader"] }],
            }
          : await invoke();
        if (method === "search")
          this.unloaded =
            isObject(reply) && reply["ok"] === false && reply["reason"] === "not_loaded";
        if (method !== "books")
          this.found = (method === "search" ? readFound(reply) : readBooks(reply))?.length ?? -1;
        return reply;
      } finally {
        this.catalogMs += Date.now() - at;
      }
    };
    return {
      search: (query, n) => call("search", query, () => real.search(query, n)),
      suggest: (query, n) => call("suggest", query, () => real.suggest(query, n)),
      find: (query) => call("find", query, () => real.find(query)),
      books: (ids) => call("books", INPUT[name], () => real.books(ids)),
    };
  }

  /**
   * Replaces the library socket with a single synthetic private result.
   *
   * @param name - Scenario.
   * @returns A stand-in with no durable state.
   */
  libraries(name: ReplayCase): Env["LIBRARIES"] {
    return {
      getByName: (id: string) => ({
        ask: async ({ application, token, question }: Asked) => {
          this.asked++;
          if (
            id !== "selected" ||
            question.kind !== "search" ||
            question.query !== PRIVATE ||
            !["linked", "offline"].includes(name)
          ) {
            this.blocked = true;
            throw new Error("unexpected library request");
          }
          if (name === "offline") return "offline";
          await editAnswer(
            application,
            token,
            booksMessage("search", PRIVATE, {
              books: [{ title: "Private fixture", authors: [] }],
              more: 0,
            }),
          );
          return "sent";
        },
      }),
    } as unknown as Env["LIBRARIES"];
  }
}

/**
 * Verifies routing, privacy, completion and the visible result locally.
 *
 * @param name - Replay case.
 * @param trace - Its service calls.
 * @param first - Initial Discord response.
 * @param messages - Captured replacements.
 * @returns Whether all expectations were met.
 */
function matches(
  name: ReplayCase,
  trace: Trace,
  first: FirstAnswer,
  messages: readonly Message[],
): boolean {
  if (trace.blocked || trace.asked !== Number(name === "linked" || name === "offline"))
    return false;
  if (INPUT[name] === PRIVATE && trace.calls !== 0) return false;
  if (name === "unsigned") return messages.length === 0;
  if (name === "autocomplete" || name === "suggest-timeout") {
    const data = first.data;
    if (
      first.type !== RESPONSE.suggestions ||
      !data ||
      !("choices" in data) ||
      messages.length !== 0 ||
      trace.calls !== 1
    )
      return false;
    return name === "autocomplete"
      ? data.choices.some(({ name }) => /hobbit/i.test(name))
      : data.choices.length === 0;
  }
  const [reply] = messages;
  if (
    first.type !== RESPONSE.deferred ||
    !first.data ||
    !("flags" in first.data) ||
    first.data.flags !== EPHEMERAL ||
    reply === undefined ||
    messages.length !== 1
  )
    return false;
  const text = reply.content;
  if (name !== "linked" && JSON.stringify(reply).toLowerCase().includes(PRIVATE)) return false;
  switch (name) {
    case "linked":
      return text.includes("Private fixture") && text.includes(PRIVATE);
    case "offline":
      return text === TEXT.offline;
    case "pending":
      return text === TEXT.linkPending;
    case "library":
      return text === TEXT.noLink;
    case "routing-error":
      return text === TEXT.searchUnavailable;
    case "catalog-error":
    case "timeout":
      return trace.calls === 1 && text === TEXT.searchUnavailable;
    case "recommend":
      return trace.calls === 2 && trace.found > 0 && (reply.embeds?.length ?? 0) > 0;
    default: {
      if (trace.calls !== 1 || trace.found < 0 || !text.includes("Global catalog")) return false;
      if (trace.found === 0)
        return (name === "isbn" || name === "asin") && text.startsWith("Nothing in");
      const expected = {
        title: "hobbit",
        author: "austen",
        series: "potter",
        theme: "found in",
        explicit: "dune",
        isbn: "hobbit",
        asin: "hail mary",
        "asin-control": "fixture",
        "isbn-control": "fixture",
      };
      return text.toLowerCase().includes(expected[name]);
    }
  }
}

/**
 * Runs the real interaction handler with temporary state. The first line is
 * sent immediately, so a slow search cannot hide a missed acknowledgement.
 *
 * @param name - Fixed replay case.
 * @param catalog - Real read-only catalog binding.
 * @returns Two lines of numeric observations, never any message content.
 */
async function replay(name: ReplayCase, catalog: CatalogBooks): Promise<Response> {
  const token = crypto.randomUUID();
  const { key, request } = await signed(name, token);
  const open = { limit: async () => ({ success: true }) };
  const trace = new Trace();
  const env: Env = {
    DISCORD_BOT_ID: APPLICATION,
    DISCORD_BOT_KEY: key,
    ROUTING: database(name),
    LIBRARIES: trace.libraries(name),
    CATALOG: trace.catalog(name, catalog),
    LIMIT_COMMANDS: open,
    LIMIT_SUGGEST: open,
    LIMIT_LIBRARY: open,
    LIMIT_CODES: open,
    LIMIT_REGISTER: open,
    LIMIT_THEMES: open,
    LIMIT_TASTES: open,
    LIMIT_CLUB: open,
    LIMIT_FRAMES: open,
    LIMIT_POSTS: open,
  };
  const { messages, close } = listen(token);
  const left: Promise<unknown>[] = [];
  const start = Date.now();
  const stream = new ReadableStream<Uint8Array>({
    async start(controller) {
      const line = (x: object): void =>
        controller.enqueue(new TextEncoder().encode(JSON.stringify(x) + "\n"));
      try {
        const response = await inTime(
          handle(request, env, { waitUntil: (work) => void left.push(work) }),
          3000,
        );
        const ackMs = Date.now() - start;
        line({ ackMs });
        const first = await response.json<FirstAnswer>();
        await inTime(Promise.all(left), 22_000);
        const valid =
          response.status === (name === "unsigned" ? 401 : 200) &&
          matches(name, trace, first, messages);
        const text = messages.length === 1 ? messages[0]?.content : undefined;
        const unloaded = !trace.unloaded
          ? "none"
          : text === (name === "recommend" ? CLUB_TEXT.noTheme : TEXT.searchUnavailable)
            ? "unavailable"
            : trace.found > 0 &&
                text?.startsWith("Found in **Global catalog") &&
                text.split("\n")[0]?.includes("titles only")
              ? "titles"
              : "unexpected";
        line({
          ok: valid && !trace.unloaded,
          miss: (name === "asin" || name === "isbn") && trace.found === 0,
          unloaded,
          blocked: trace.blocked,
          calls: trace.calls,
          catalogMs: trace.catalogMs,
          ackMs,
          totalMs: Date.now() - start,
        } satisfies Observation);
      } catch {
        line({ failed: true });
      } finally {
        close();
        controller.close();
      }
    },
  });
  return new Response(stream, {
    headers: { "content-type": "application/x-ndjson", "cache-control": "no-store, no-transform" },
  });
}

export default {
  /** Reject all requests if the transport alias or stage credential is absent. */
  async fetch(request: Request, env: Preview): Promise<Response> {
    const url = new URL(request.url);
    const name = replayCase(
      request.method,
      url.pathname + url.search,
      request.headers.get("x-stage-key"),
      env.STAGE_KEY,
      env.STAGE_UNTIL,
      Date.now(),
    );
    // The proxy can give an empty POST a non-null stream. Never read it.
    if (
      name === undefined ||
      transport !== editAnswer ||
      Number(request.headers.get("content-length")) > 0
    )
      return new Response(null, { status: 404 });
    return replay(name, env.CATALOG);
  },
};
