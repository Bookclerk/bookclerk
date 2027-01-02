// Ephemeral remote replay. No request supplies an interaction, query, account,
// destination or callback. A fresh key signs the built-in fixtures. Wrangler
// substitutes a local mailbox for all access to Discord, including webhook edits.

import { inTime, RESPONSE, type FirstAnswer } from "./answers.ts";
import {
  MAX_BOOKS,
  SUGGESTIONS,
  readBooks,
  readDetails,
  readFound,
  type FoundBook,
  type CatalogBooks,
} from "./catalog.ts";
import { editAnswer as transport } from "./discord.ts";
import { V2, wireMessage } from "./discovery-layout.ts";
import type { Env } from "./env.ts";
import { isWorkId } from "./interactions.ts";
import type { Asked } from "./library.ts";
import { isObject } from "./library-key.ts";
import { CASES, shelfProbe, type Observation, type ReplayCase } from "./preview-cases.ts";
import { editAnswer, listen } from "./preview-discord.ts";
import { booksMessage, CLUB_TEXT, EPHEMERAL, TEXT, type Message } from "./render.ts";
import { plain } from "./render-parts.ts";
import { shortlist, titleMatch, relatedBooks } from "./theme.ts";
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
/** A synthetic opaque library selection, never a public work identifier. */
const HANDLE = "x".repeat(44);

/** Public queries and a canary shared only by synthetic library cases. */
const INPUT: Readonly<Record<ReplayCase, string>> = {
  "podcast-search": "science friday",
  "episode-search": "making radiolab",
  "podcast-show": "show:555339",
  "feed-show": "show:738797",
  "podcast-episode": "episode:197123:6fefe6c6582bdb7d",
  title: "the hobbit",
  author: "Jane Austen",
  series: "Harry Potter",
  "series-book": "Golden Son",
  "series-name": "Red Rising",
  theme: "survival on Mars",
  recommend: "survival on Mars",
  related: "red rising",
  book: "the hobbit",
  cult: "cult classic sci-fi",
  opera: "space opera",
  martian: "martian space opera",
  snarky: "snarky space travel",
  funny: "funny sci-fi",
  autocomplete: "the hobbit",
  isbn: "9780261102217",
  asin: "B08G9PRS1K",
  "asin-known": "B009GG3Q82",
  explicit: "dune",
  "field-author": "author:herbert",
  "field-series": 'series:"The Wheel of Time"',
  // A title can be matched through an alternate edition that is absent
  // from the displayed title. Exercise both predicates on author credits.
  exclude: "author:herbert -author:frank",
  linked: PRIVATE,
  "private-field": `title:"${PRIVATE}" -author:reader`,
  "library-timeout": PRIVATE,
  offline: PRIVATE,
  pending: PRIVATE,
  library: PRIVATE,
  "routing-error": PRIVATE,
  "routing-timeout": PRIVATE,
  "limit-timeout": PRIVATE,
  "catalog-error": "dune",
  timeout: "dune",
  "suggest-timeout": "dune",
  "asin-control": "B08G9PRS1K",
  "isbn-control": "9780261102217",
  unsigned: PRIVATE,
};

/** Only these synthetic requests may use an expansion and a shortlist. */
function expanded(name: ReplayCase): boolean {
  return (
    name === "snarky" ||
    name === "funny" ||
    name === "cult" ||
    name === "opera" ||
    name === "martian"
  );
}

/** Exercise both a member title and a series named for its opening book. */
function seriesProbe(name: ReplayCase): boolean {
  return name === "series-book" || name === "series-name";
}

/** The recommendation command has a different result size and failure message. */
function recommendation(name: ReplayCase): boolean {
  return name === "recommend" || name === "related" || expanded(name);
}

/** Only these cases should read from the selected library. */
const ASK_LIBRARY: readonly ReplayCase[] = [
  "linked",
  "private-field",
  "offline",
  "library-timeout",
];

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
  const scope =
    name === "explicit"
      ? "global"
      : name === "library" || name === "private-field"
        ? "library"
        : undefined;
  const selected = name === "feed-show" || name === "podcast-episode" || name === "podcast-show";
  const podcast = name === "podcast-search" || name === "episode-search";
  const command = seriesProbe(name)
    ? "series"
    : podcast
      ? "podcasts"
      : suggest
        ? "nominate"
        : recommendation(name)
          ? "recommend"
          : "book";
  const data = selected
    ? { custom_id: "podcast", component_type: 3, values: [INPUT[name]] }
    : {
        name: command,
        options: [
          {
            name: suggest ? "book" : "query",
            value: INPUT[name],
            type: 3,
            ...(suggest ? { focused: true } : {}),
          },
          ...(name === "episode-search" ? [{ name: "kind", value: "episode", type: 3 }] : []),
          ...(scope ? [{ name: "scope", value: scope, type: 3 }] : []),
          // Exercise the public default once. All other book probes explicitly request privacy.
          ...(command === "book" && name !== "book"
            ? [{ name: "private", value: true, type: 5 }]
            : []),
        ],
      };
  const body = JSON.stringify({
    type: selected ? 3 : suggest ? 4 : 2,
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
          if (scenario === "routing-timeout") return new Promise<never>(() => {});
          if (ASK_LIBRARY.includes(scenario) || scenario === "explicit" || scenario === "pending")
            return {
              id: "selected",
              name: PRIVATE,
              waits_until: scenario === "pending" ? 1 : 0,
              agreement: "fixture-agreement",
            };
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
  /** The search reported that it used a query vector. */
  meaning = false;
  /** Field evidence in the safe, parsed book list satisfied the query. */
  fieldsMatch = false;
  /** Start of an outstanding catalog call, including one interrupted by a deadline. */
  active: number | undefined;
  /** Catalog result count, or -1 when the response did not validate. */
  found = -1;
  /** Only these exact public work ids can be sent in a single optional follow-up. */
  works: readonly string[] = [];
  /** Title of the strongest hit before optional enrichment. */
  title: string | undefined;
  /** Sizes of the last verified detail response, absent on a timeout. */
  batch?: { details: number; covers: number };
  /** Evidence from the final visible cards, absent when the menu or actions were rejected. */
  cards?: { complete: number; relevant: number };
  /** Completed service calls in order for fixed public shelf fixtures, in ms. */
  steps: number[] = [];
  /** First public result set for a two-step search. */
  seed: readonly FoundBook[] = [];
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
      if (name === "podcast-search" || name === "episode-search") return "searchPodcasts";
      if (name === "feed-show" || name === "podcast-episode" || name === "podcast-show")
        return "podcast";
      if (name === "autocomplete" || name === "suggest-timeout") return "suggest";
      if (["asin", "asin-known", "isbn", "asin-control", "isbn-control"].includes(name))
        return "find";
      return "search";
    }
    if (seriesProbe(name) && this.works.length) {
      if (this.calls === 3) return "search";
      if (this.calls === 2) return "find";
      if (this.calls === 4) return "books";
      return undefined;
    }
    if (name === "related" && this.seed.length) {
      if (this.calls === 2) return "search";
      if (this.calls === 3 && this.works.length) return "books";
      return undefined;
    }
    if (this.calls === 2 && this.unloaded && !recommendation(name)) return "suggest";
    if (
      this.calls !== (this.unloaded ? 3 : 2) ||
      name === "autocomplete" ||
      this.works.length === 0
    )
      return undefined;
    return "books";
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
      if (
        INPUT[name].includes(PRIVATE) ||
        query !==
          (name === "related" && this.calls === 2
            ? "novels similar to red rising by pierce brown"
            : seriesProbe(name) && this.calls === 3
              ? 'series:"red rising"'
              : INPUT[name]) ||
        method !== this.expected(name)
      ) {
        this.blocked = true;
        throw new Error("blocked catalog call");
      }
      if (name === "catalog-error") throw new Error("unavailable");
      const at = Date.now();
      this.active = at;
      if (name === "timeout" || name === "suggest-timeout") return new Promise<never>(() => {});
      try {
        const reply = name.endsWith("-control")
          ? {
              ok: true,
              value: [{ id: "W" + "0".repeat(26), title: "Fixture", authors: ["Reader"] }],
            }
          : await invoke();
        if (method === "search") {
          this.unloaded =
            isObject(reply) && reply["ok"] === false && reply["reason"] === "not_loaded";
          const value = isObject(reply) ? reply["value"] : undefined;
          const books = readFound(reply);
          if (
            books &&
            isObject(value) &&
            typeof value["meaning"] === "boolean" &&
            Array.isArray(value["books"]) &&
            books.length === value["books"].length
          ) {
            this.meaning = value["meaning"];
            this.found = books.length;
            if (seriesProbe(name)) {
              if (this.calls === 1) {
                this.seed = books.slice(0, 1);
                this.works = this.seed.map((book) => book.work);
              } else {
                const anchor = this.seed[0]!.work;
                this.works = [
                  anchor,
                  ...books.map((book) => book.work).filter((work) => work !== anchor),
                ].slice(0, MAX_BOOKS);
              }
            } else if (name === "related") {
              if (this.calls === 1) this.seed = books;
              else {
                const match = titleMatch(INPUT.related, this.seed);
                if (match)
                  this.works = relatedBooks(match, [...this.seed, ...books], []).map((b) => b.work);
              }
            } else if (recommendation(name))
              this.works = (expanded(name) ? shortlist(books, []) : books).map((b) => b.work);
            else {
              this.title = books[0]?.title;
              this.works = books.slice(0, 1).map((b) => b.work);
            }
            this.fieldsMatch =
              books.length > 0 &&
              books.every((b) => /herbert/i.test(b.authors)) &&
              // Also check credits beyond the display limit. An incidental
              // mention of Frank in a title or synopsis is not an author.
              (name !== "exclude" ||
                value["books"].every(
                  (b: unknown) =>
                    isObject(b) &&
                    Array.isArray(b["authors"]) &&
                    b["authors"].every(
                      (a: unknown) => typeof a === "string" && !/\bfrank\b/i.test(a),
                    ),
                ));
          }
        } else if (method === "searchPodcasts" || method === "podcast") {
          const value = isObject(reply) && reply["ok"] === true ? reply["value"] : undefined;
          if (isObject(value)) {
            const hits = value[name === "episode-search" ? "episodes" : "podcasts"];
            if (
              method === "searchPodcasts" &&
              Array.isArray(hits) &&
              typeof value["meaning"] === "boolean"
            ) {
              this.found = hits.length;
              this.meaning = value["meaning"];
            }
            if (
              method === "podcast" &&
              !/\b(?:feed|guid|transcripts|enclosure|tags|artwork)":/iu.test(JSON.stringify(value))
            )
              this.found = 1;
          }
        } else if (method === "books" && shelfProbe(name)) {
          const data = readDetails(reply);
          if (data)
            this.batch = {
              details: data.size,
              covers: [...data.values()].filter((book) => book.cover).length,
            };
        } else if (method !== "books" && !seriesProbe(name)) {
          const books = readBooks(reply);
          if (
            books &&
            isObject(reply) &&
            Array.isArray(reply["value"]) &&
            books.length === reply["value"].length
          ) {
            this.found = books.length;
            this.title = books[0]?.title;
            this.works = books.slice(0, 1).map((b) => b.work);
          }
        }
        return reply;
      } finally {
        const elapsed = Date.now() - at;
        this.catalogMs += elapsed;
        if (shelfProbe(name)) this.steps.push(elapsed);
        this.active = undefined;
      }
    };
    return {
      searchPodcasts: (query, kind, n) =>
        call(
          "searchPodcasts",
          n === 10 && kind === (name === "episode-search" ? "episode" : "show") ? query : "",
          async () => real.searchPodcasts?.(query, kind, n),
        ),
      podcast: (show, id, after) =>
        call(
          "podcast",
          after !== undefined
            ? ""
            : id === undefined
              ? "show:" + String(show)
              : "episode:" + String(show) + ":" + id,
          async () => real.podcast?.(show, id, after),
        ),
      search: (query, n, options) => {
        const recommend = recommendation(name);
        const field = seriesProbe(name) && this.calls === 2;
        const expansion = name === "related" && this.calls === 1;
        const allowed =
          n === (recommend || field ? MAX_BOOKS : SUGGESTIONS) &&
          (expansion
            ? options && "related" in options && options.related === true
            : recommend
              ? options && "recommend" in options && options.recommend === true
              : field
                ? options && "siblings" in options && options.siblings === true
                : options === undefined);
        return call("search", allowed ? query : "", () =>
          expansion
            ? real.search(query, n, { related: true })
            : recommend
              ? real.search(query, n, { recommend: true })
              : field
                ? real.search(query, n, { siblings: true })
                : real.search(query, n),
        );
      },
      suggest: (query, n) =>
        call("suggest", n === SUGGESTIONS ? query : "", () => real.suggest(query, n)),
      find: (query, purpose, budgetMs) => {
        if (!seriesProbe(name))
          return call("find", purpose === undefined && budgetMs === undefined ? query : "", () =>
            real.find(query),
          );
        const permitted =
          purpose === "series" &&
          budgetMs !== undefined &&
          Number.isSafeInteger(budgetMs) &&
          budgetMs > 0 &&
          budgetMs <= 4000 &&
          this.calls === 1 &&
          isWorkId(query) &&
          query === this.seed[0]?.work;
        return call("find", permitted ? INPUT[name] : "", () =>
          real.find(query, "series", budgetMs),
        );
      },
      books: (ids, list, purpose, budgetMs) => {
        const permitted =
          list === true &&
          (purpose === undefined
            ? budgetMs === undefined
            : budgetMs !== undefined &&
              Number.isSafeInteger(budgetMs) &&
              budgetMs > 0 &&
              budgetMs <= 10_000) &&
          (purpose === undefined ||
            (purpose === "recommend" && recommendation(name)) ||
            (purpose === "series" && seriesProbe(name))) &&
          ids.length === this.works.length &&
          ids.length <= MAX_BOOKS &&
          this.works.every((work, i) => isWorkId(work) && work === ids[i]);
        return call("books", permitted ? INPUT[name] : "", () =>
          purpose ? real.books(this.works, list, purpose, budgetMs) : real.books(this.works, list),
        );
      },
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
        exchange: async () => {
          // Explicit global private requests may only check the synthetic patron.
          if (name !== "explicit" || id !== "selected") this.blocked = true;
          return "offline";
        },
        ask: async ({ application, token, user, question, agreement, shared }: Asked) => {
          this.asked++;
          if (
            id !== "selected" ||
            application !== APPLICATION ||
            user !== USER ||
            shared === true ||
            agreement !== "fixture-agreement" ||
            question.kind !== "search" ||
            question.withAccess !== true ||
            question.query !== INPUT[name] ||
            !ASK_LIBRARY.includes(name)
          ) {
            this.blocked = true;
            throw new Error("unexpected library request");
          }
          if (name === "offline") return "offline";
          if (name === "library-timeout") return new Promise<never>(() => {});
          await editAnswer(
            application,
            token,
            booksMessage("search", PRIVATE, {
              books: [{ title: "Private fixture", authors: [], workId: HANDLE }],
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
 * Inspect the same native layout used for delivery, without fetching the
 * cover files. These title and byline controls only apply to the fixed
 * science fiction replays. They are never part of recommendation ranking.
 */
function matchesIdeas(reply: Message, trace: Trace, kind: ReplayCase): boolean {
  const works = seriesProbe(kind)
    ? [...trace.works, ...trace.seed.map((book) => book.work)]
    : trace.works;
  const wire = wireMessage(reply);
  const panels = wire.components.filter((c) => c.type === 17);
  const last = wire.components.at(-1);
  const menu = last?.type === 1 ? last.components[0] : undefined;
  if (
    wire.flags !== V2 ||
    "content" in wire ||
    panels.length !== 5 ||
    menu?.type !== 3 ||
    menu.custom_id !== "suits" ||
    (seriesProbe(kind) ? menu.options.length < 5 : menu.options.length !== 5) ||
    new Set(menu.options.map((o) => o.value)).size !== menu.options.length ||
    menu.options.some((o) => !works.includes(o.value))
  )
    return false;
  const choices = menu.options.map((o) => o.label + " " + (o.description ?? ""));
  if (seriesProbe(kind)) {
    if (
      !/red rising/i.test(reply.content) ||
      (kind === "series-name" &&
        (!/^(?:Book 6 · )?Light Bringer$/i.test(menu.options[5]?.label ?? "") ||
          menu.options.slice(0, 6).some((option) => option.description !== "Pierce Brown"))) ||
      ["Red Rising", "Golden Son", "Morning Star", "Iron Gold", "Dark Age"].some(
        (title, i) => menu.options[i]?.label !== "Book " + String(i + 1) + " · " + title,
      )
    )
      return false;
  } else if (kind === "cult") {
    const labels = choices.join("\n");
    if (
      ["Solaris", "Neuromancer", "Fahrenheit 451"].filter((title) => labels.includes(title))
        .length < 2 ||
      /filmbook|sci[- ]?fi movies|movie guide/i.test(labels)
    )
      return false;
  } else if (kind === "opera" || kind === "martian") {
    if (
      menu.options.some((choice) => !choice.description?.trim()) ||
      new Set(menu.options.map((choice) => choice.value)).size !== 5
    )
      return false;
  } else if (kind === "related") {
    if (
      ["Red Rising", "Golden Son", "Morning Star", "Iron Gold", "Dark Age"].some(
        (title, i) => !choices[i]?.startsWith(String(i + 1) + ". " + title + " Pierce Brown"),
      )
    )
      return false;
  } else if (
    !/Hitchhiker|Yrnameer|Galaxy|Adams|Croshaw/i.test(choices.slice(0, 3).join("\n")) ||
    /\b(?:notebooks?|graph paper|(?:blank|lined|ruled) journals?|snarky (?:cow|crochet)|office bollocks|inappropriate thoughts|snarky cyclist|john w\.? mason|space travell?ing|guilt trip travel)\b/i.test(
      choices.join("\n"),
    )
  )
    return false;
  // Check all five visible books in order and require at least one full
  // cover, format and synopsis. A missing cover cannot remove an action.
  let complete = 0;
  let relevant = 0;
  for (const [i, panel] of panels.entries()) {
    let coverAndFormat = false;
    let evidence = "";
    let action = false;
    for (const part of panel.components) {
      if (part.type !== 9 && part.type !== 1) continue;
      const accessory = part.type === 9 ? part.accessory : part.components[0];
      const text = part.type === 9 ? (part.components[0]?.content ?? "") : "";
      evidence += " " + text;
      if (accessory?.type === 11) {
        coverAndFormat =
          accessory.media.url.startsWith("attachment://cover-") &&
          /-# (?:Audiobook|Ebook|Print)\b/.test(text);
      } else {
        if (
          action ||
          !accessory ||
          !("custom_id" in accessory) ||
          accessory.custom_id !== "details:" + menu.options[i]?.value
        )
          return false;
        action = true;
        if (coverAndFormat && text.length >= 30) complete++;
      }
    }
    if (!action) return false;
    const setting =
      kind === "martian"
        ? /\b(?:mars|martians?|red planet)\b/i
        : /\b(?:science fiction|space opera|space|galax\w+|starship\w*|interstellar|galactic|planets?|aliens?|empire)\b/i;
    if (setting.test(evidence)) relevant++;
  }
  trace.cards = { complete, relevant };
  if (kind === "opera" || kind === "martian") return complete === 5 && relevant >= 3;
  return complete > 0;
}

/** Single work, with a pricing action only when the initial lookup did not include prices. */
function singleBook(reply: Message, title: string, callback?: string): boolean {
  if (reply.embeds?.length !== 1 || reply.embeds[0]!.title !== plain(title, 120)) return false;
  if (!callback)
    return reply.components
      .flatMap((row) => row.components)
      .every(
        (button) =>
          "url" in button ||
          (button.type === 2 && "custom_id" in button && button.custom_id === "form:book"),
      );
  const first = reply.components[0]?.components[0];
  const rest = reply.components.flatMap((row) => row.components).slice(1);
  return (
    first?.type === 2 &&
    "custom_id" in first &&
    first.custom_id === callback &&
    first.label === "Check pricing" &&
    rest.every((c) => "url" in c)
  );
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
  if (trace.blocked || trace.asked !== Number(ASK_LIBRARY.includes(name))) return false;
  if (INPUT[name].includes(PRIVATE) && trace.calls !== 0) return false;
  if (name === "limit-timeout")
    return (
      first.type === RESPONSE.message &&
      !!first.data &&
      "content" in first.data &&
      first.data.content === TEXT.commandUnavailable &&
      (first.data.flags & EPHEMERAL) !== 0 &&
      messages.length === 0
    );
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
      ? trace.found > 0 &&
          data.choices.some(({ name, value }) => /hobbit/i.test(name) && isWorkId(value))
      : data.choices.length === 0;
  }
  const [reply] = messages;
  if (name === "feed-show" || name === "podcast-episode" || name === "podcast-show") {
    if (
      first.type !== RESPONSE.deferred ||
      !first.data ||
      !("flags" in first.data) ||
      first.data.flags !== EPHEMERAL ||
      messages.length !== 1 ||
      !reply ||
      trace.calls !== 1 ||
      trace.found !== 1 ||
      reply.embeds?.length !== 1 ||
      JSON.stringify(reply).toLowerCase().includes(PRIVATE) ||
      JSON.stringify(reply).includes(HANDLE)
    )
      return false;
    const card = reply.embeds[0];
    const controls = reply.components.flatMap((row) => row.components);
    const payload = wireMessage(reply);
    if (
      payload.flags !== V2 ||
      "embeds" in payload ||
      "content" in payload ||
      !payload.components.some((row) => row.type === 17)
    )
      return false;
    if (name === "feed-show") {
      const select = controls.find((entry) => entry.type === 3 && entry.custom_id === "podcast");
      return (
        card?.title === plain("Security Now (Audio)", 120) &&
        !!card.thumbnail?.url &&
        select?.type === 3 &&
        select.options.length > 0 &&
        select.options.every((option) => /^episode:738797:[a-f0-9]{16}$/.test(option.value))
      );
    }
    if (name === "podcast-episode")
      return (
        card?.title === "Making Radiolab" &&
        !!card.description?.includes("Radiolab") &&
        controls.some(
          (entry) => entry.type === 2 && "custom_id" in entry && entry.custom_id === "show:197123",
        )
      );
    return (
      card?.title === "Science Friday" &&
      !!card.description?.includes("942 indexed") &&
      controls.some(
        (entry) =>
          entry.type === 3 &&
          entry.custom_id === "podcast" &&
          entry.options.length === 10 &&
          entry.options.every((o) => /^episode:555339:[a-f0-9]{16}$/.test(o.value)),
      ) &&
      controls.some(
        (entry) =>
          entry.type === 2 &&
          "url" in entry &&
          entry.url === "https://podcasts.apple.com/podcast/id73329284",
      )
    );
  }
  if (
    first.type !== RESPONSE.deferred ||
    !first.data ||
    !("flags" in first.data) ||
    first.data.flags !==
      (recommendation(name) ||
      name === "book" ||
      seriesProbe(name) ||
      name === "podcast-search" ||
      name === "episode-search"
        ? 0
        : EPHEMERAL) ||
    reply === undefined ||
    messages.length !== 1
  )
    return false;
  const text = reply.content;
  if (
    name !== "linked" &&
    name !== "private-field" &&
    (JSON.stringify(reply).toLowerCase().includes(PRIVATE) ||
      JSON.stringify(reply).includes(HANDLE))
  )
    return false;
  switch (name) {
    case "podcast-search":
    case "episode-search": {
      const menu = reply.components[0]?.components[0];
      const show = name === "podcast-search";
      const payload = wireMessage(reply);
      return (
        payload.flags === V2 &&
        !("embeds" in payload) &&
        payload.components.some((row) => row.type === 17) &&
        trace.calls === 1 &&
        trace.found > 0 &&
        reply.embeds?.length === Math.min(3, trace.found) &&
        reply.embeds.some((card) =>
          card.title.includes(show ? "Science Friday" : "Making Radiolab"),
        ) &&
        menu?.type === 3 &&
        menu.custom_id === "podcast" &&
        menu.options.some((o) => o.value === INPUT[show ? "podcast-show" : "podcast-episode"])
      );
    }
    case "linked":
    case "private-field":
      return text.includes(PRIVATE) && singleBook(reply, "Private fixture", "check:" + HANDLE);
    case "offline":
    case "library-timeout":
      return text === TEXT.offline;
    case "pending":
      return text === TEXT.linkPending;
    case "library":
      return text === TEXT.noLink;
    case "routing-error":
    case "routing-timeout":
      return text === TEXT.searchUnavailable;
    case "catalog-error":
    case "timeout":
      return trace.calls === 1 && text === TEXT.searchUnavailable;
    case "series-name":
    case "series-book":
      return trace.calls === 4 && matchesIdeas(reply, trace, name);
    case "related":
      return trace.calls === 3 && matchesIdeas(reply, trace, name);
    case "opera":
    case "martian":
    case "cult":
    case "snarky":
    case "funny":
      return (
        trace.meaning && trace.calls === 2 && trace.found >= 5 && matchesIdeas(reply, trace, name)
      );
    case "recommend":
      return (
        trace.meaning && trace.calls === 2 && trace.found > 0 && (reply.embeds?.length ?? 0) > 0
      );
    default: {
      if (trace.found < 0) return false;
      if (trace.found === 0)
        return trace.calls === 1 && text.startsWith("Nothing in") && name === "asin";
      if (
        trace.calls > (trace.unloaded ? 3 : 2) ||
        (name === "book" && !trace.unloaded && trace.calls !== 2) ||
        !trace.title ||
        trace.works.length !== 1 ||
        !singleBook(reply, trace.title, name === "book" ? "check:" + trace.works[0] : undefined)
      )
        return false;
      if (trace.unloaded) return /titles only/i.test(text);
      const card = reply.embeds![0]!;
      const visible = [card.title, card.description].join("\n");
      if (name === "field-author" || name === "exclude")
        return trace.fieldsMatch && /herbert/i.test(visible);
      if (name === "theme") return trace.meaning;
      // Edition-specific series text is optional on the highest-ranked work.
      if (name === "field-series") return true;
      const expected = {
        book: "hobbit",
        title: "hobbit",
        author: "austen",
        series: "potter",
        explicit: "dune",
        isbn: "hobbit",
        asin: "hail mary",
        "asin-known": "fourth house",
        "asin-control": "fixture",
        "isbn-control": "fixture",
      };
      return visible.toLowerCase().includes(expected[name]);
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
    PUBLIC_STORE_PRICES: "off",
    DISCORD_BOT_ID: APPLICATION,
    DISCORD_BOT_KEY: key,
    ROUTING: database(name),
    LIBRARIES: trace.libraries(name),
    CATALOG: trace.catalog(name, catalog),
    LIMIT_COMMANDS: name === "limit-timeout" ? { limit: () => new Promise<never>(() => {}) } : open,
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
          : text === (recommendation(name) ? CLUB_TEXT.noTheme : TEXT.searchUnavailable)
            ? "unavailable"
            : trace.found > 0 && valid
              ? "titles"
              : "unexpected";
        line({
          ok: valid && !trace.unloaded,
          miss: ["asin", "asin-known", "isbn"].includes(name) && trace.found === 0,
          unloaded,
          blocked: trace.blocked,
          meaning: trace.meaning,
          calls: trace.calls,
          ...(shelfProbe(name) ? { steps: trace.steps, ...trace.batch, ...trace.cards } : {}),
          catalogMs: trace.catalogMs + (trace.active === undefined ? 0 : Date.now() - trace.active),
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
