// Everything the Worker reads from outside: seed corpus replay and seeded
// mutation fuzzing (untrusted-input fuzzing ADR, decision 6).
//
// Each parser is checked against an independent reading of the same input,
// written here without the parser's helpers. The oracle says what must be
// accepted and exactly what must come out; anything else must be refused.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseTally, readMembership, readOutcome } from "./discord.ts";
import {
  MAX_AUTHORS,
  MAX_BOOKS,
  MAX_FRAME,
  MAX_TEXT,
  parseFrame,
  COVER_HOSTS,
  MAX_COVER,
} from "./frames.ts";
import {
  MAX_BOOK_TEXT,
  MAX_DESCRIPTION,
  MAX_LIST,
  type CatalogBook,
  readBooks,
  readDetails,
  readFound,
} from "./catalog.ts";
import { CODE_LENGTH, normalizeCode, parseInteraction } from "./interactions.ts";
import { MAX_LIBRARY_NAME, parseCredential, parseRegistration } from "./library-key.ts";
import { addedMessage, booksMessage, MAX_CONTENT, plain } from "./render.ts";
import { isFromDiscord, MAX_SKEW_SECONDS } from "./signature.ts";
import { bannerState, parseApplication } from "./scripts/setup.ts";
import { PUBLIC_KEY, sign } from "./test-support/bot.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Mutated inputs per target. */
const ROUNDS = 20_000;

/** Base64url alphabet. */
const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/** A JSON value. */
type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

/**
 * Runs a check on every seed of a target, then on mutations of them.
 *
 * @param target - Corpus directory.
 * @param fragments - Text to splice in.
 * @param check - Throws when the parser and the oracle disagree; returns
 *   whether the input was accepted.
 */
function fuzz(target: string, fragments: string[], check: (text: string) => boolean): void {
  const corpus = seeds(target);
  for (const [, text] of corpus) check(text);
  const rand = rng(0x5eed);
  let accepted = 0;
  for (let i = 0; i < ROUNDS; i++) {
    const text = mutate(rand, corpus[i % corpus.length]?.[1] ?? "", fragments);
    try {
      if (check(text)) accepted += 1;
    } catch (error) {
      throw new Error(`${target}: ${JSON.stringify(text)}`, { cause: error });
    }
  }
  assert.ok(accepted > 0, "no mutation was accepted, so only refusals were tested");
}

/**
 * Parses JSON.
 *
 * @param text - Input.
 * @returns The value, or undefined.
 */
function read(text: string): Json | undefined {
  try {
    return JSON.parse(text) as Json;
  } catch {
    return undefined;
  }
}

/**
 * A member of a JSON object.
 *
 * @param value - Any JSON value.
 * @param key - Member name.
 * @returns The member, or undefined when value is no object or lacks it.
 */
function at(value: Json | undefined, key: string): Json | undefined {
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  return new Map(Object.entries(value as Record<string, Json>)).get(key);
}

/**
 * Whether a value is canonical base64url of some bytes, by counting bits.
 *
 * @param value - Candidate.
 * @param bytes - Length.
 * @returns True when canonical.
 */
function b64(value: Json | undefined, bytes: number): value is string {
  if (typeof value !== "string" || value.length !== Math.ceil((bytes * 8) / 6)) return false;
  for (const ch of value) if (!B64.includes(ch)) return false;
  const spare = value.length * 6 - bytes * 8;
  return B64.indexOf(value.slice(-1)) % 2 ** spare === 0;
}

/**
 * Whether a value is a Discord id: 15 to 20 digits, no leading zero.
 *
 * @param value - Candidate.
 * @returns True for one.
 */
function discordId(value: Json | undefined): value is string {
  if (typeof value !== "string" || value.length < 15 || value.length > 20) return false;
  return !value.startsWith("0") && [...value].every((ch) => ch >= "0" && ch <= "9");
}

/**
 * Whether a value is a library name.
 *
 * @param value - Candidate.
 * @returns True for one.
 */
function libraryName(value: Json | undefined): value is string {
  if (typeof value !== "string" || value.length === 0 || value.length > MAX_LIBRARY_NAME)
    return false;
  if (/^\s|\s$/.test(value)) return false;
  return [...value].every((ch) => !/^(?:\p{Cc}|\p{Cf}|\p{Cs}|\u2028|\u2029)$/u.test(ch));
}

/**
 * Whether text is 1 to 32 base64url characters.
 *
 * @param value - Candidate.
 * @returns True when it is.
 */
function requestId(value: Json | undefined): value is string {
  if (typeof value !== "string" || value.length < 1 || value.length > 32) return false;
  return [...value].every((ch) => B64.includes(ch));
}

/**
 * Whether a value is a work id of the global catalog.
 *
 * @param value - Candidate.
 * @returns True for one.
 */
function workId(value: Json | undefined): value is string {
  if (typeof value !== "string" || value.length !== 27 || !value.startsWith("W")) return false;
  return [...value.slice(1)].every((ch) => "0123456789ABCDEFGHJKMNPQRSTVWXYZ".includes(ch));
}

/** JSON-shaped fragments for every JSON target. */
const JSON_PARTS = ['"', ",", "{", "}", "[", "]", ":", "null", "0", "-1", "1.5", "[]", "{}", " "];

describe("registration", () => {
  it("accepts exactly a printable name and a 32-byte hash", () => {
    fuzz("registration", [...JSON_PARTS, "\\u0000", "\\u202e", '"extra":1,', "é"], (text) => {
      const parsed = parseRegistration(text);
      const json = read(text);
      const name = at(json, "name");
      const secretHash = at(json, "secretHash");
      const keys = new Set(Object.keys((json ?? {}) as object));
      const good = keys.size === 2 && libraryName(name) && b64(secretHash, 32);
      assert.equal(parsed.ok, good);
      if (parsed.ok) assert.deepEqual(parsed.value, { name, secretHash });
      return parsed.ok;
    });
  });
});

describe("credential", () => {
  it("accepts exactly Bearer, an id and a secret", () => {
    assert.equal(parseCredential(null), undefined);
    fuzz("credential", [".", "Bearer ", "=", "A", "AAAA", " "], (text) => {
      const parsed = parseCredential(text);
      const id = text.slice(7, 29);
      const secret = text.slice(30);
      const good =
        text.slice(0, 7) === "Bearer " && text.charAt(29) === "." && b64(id, 16) && b64(secret, 32);
      assert.deepEqual(parsed, good ? { id, secret } : undefined);
      return good;
    });
  });
});

describe("interaction", () => {
  /** Commands that take no option. */
  const BARE = [...["libraries", "unpair", "forget", "addbot", "help"], ...["pick", "clearclub"]];

  /**
   * The first option with a name.
   *
   * @param data - The interaction's data.
   * @param name - Option name.
   * @returns The option, or undefined.
   */
  function entryOracle(data: Json | undefined, name: string): Json | undefined {
    const options = at(data, "options");
    return Array.isArray(options) ? options.find((entry) => at(entry, "name") === name) : undefined;
  }

  /**
   * The trimmed value of the first option with a name.
   *
   * @param data - The interaction's data.
   * @param name - Option name.
   * @returns The text, or undefined.
   */
  function optionOracle(data: Json | undefined, name: string): string | undefined {
    const value = at(entryOracle(data, name), "value");
    return typeof value === "string" && value.trim() !== "" ? value.trim() : undefined;
  }

  /**
   * The nominations chosen in a menu.
   *
   * @param data - The interaction's data.
   * @returns Their numbers, or undefined.
   */
  function chosenOracle(data: Json | undefined): number[] | undefined {
    const values = at(data, "values");
    if (!Array.isArray(values) || values.length < 1 || values.length > 10) return undefined;
    const numbers = values.map(Number);
    const good = values.every(
      (value, i) =>
        typeof value === "string" &&
        String(numbers[i]) === value &&
        Number(value) > 0 &&
        Number(value) < 1e15 &&
        Number(value) % 1 === 0 &&
        values.indexOf(value) === i,
    );
    return good ? numbers : undefined;
  }

  /**
   * Check the modal's input, optional explicit scope and nomination select.
   *
   * @param data - Modal submission.
   * @returns The same command a slash interaction would have produced.
   */
  function modalOracle(data: Json | undefined): object | undefined {
    const rows = at(data, "components");
    if (
      !Array.isArray(rows) ||
      ![1, 2].includes(rows.length) ||
      rows.some((row) => at(row, "type") !== 18)
    )
      return undefined;
    const input = rows.map((row) => at(row, "component"));
    const selected = (n: number, id: string) => {
      const box = input[n];
      const values = at(box, "values");
      if (
        at(box, "type") !== 3 ||
        at(box, "custom_id") !== id ||
        !Array.isArray(values) ||
        values.length !== 1
      )
        return undefined;
      return values[0];
    };
    const prompt = at(data, "custom_id");
    if (prompt === "confirm:nominate" && rows.length === 1) {
      const book = selected(0, "work");
      return workId(book) ? { command: { name: "nominate", book, author: undefined } } : undefined;
    }
    const box = input[0];
    if (at(box, "custom_id") !== "query" || at(box, "type") !== 4) return undefined;
    const raw = at(box, "value");
    const max = prompt === "prompt:book" || prompt === "prompt:recommend" ? 500 : 100;
    if (typeof raw !== "string" || raw.length > max || !raw.trim()) return undefined;
    const query = raw.trim();
    const kind = selected(1, "kind");
    if (rows.length === 2 && typeof kind !== "string") return undefined;
    if (
      (prompt === "prompt:book" || prompt === "prompt:series" || prompt === "prompt:recommend") &&
      ((!kind && rows.length === 1) ||
        (prompt === "prompt:book" && kind === "default") ||
        kind === "global" ||
        kind === "library")
    )
      return {
        command: {
          name: prompt.slice(7),
          query,
          ...(kind === "global" || kind === "library" ? { scope: kind } : {}),
        },
      };
    if (
      prompt === "prompt:podcasts" &&
      (rows.length === 1 || kind === "show" || kind === "episode")
    )
      return { command: { name: "podcasts", kind: kind ?? "show", query } };
    return undefined;
  }

  /**
   * A podcast menu selects a show or episode. Buttons return to a show or continue one page.
   *
   * @param id - Component id.
   * @param chosen - The sole menu value, when present.
   * @returns The selection only for a canonical decimal show number and complete episode key.
   */
  function podcastOracle(id: string, chosen: string): object | undefined {
    const menu = id === "podcast";
    const raw = menu ? chosen : id;
    const match = /^(show|episodes?):([0-9]{1,15})(?::([0-9a-f]{16}|a-[0-9]{1,15}))?$/.exec(raw);
    if (!match) return undefined;
    const [, action, digits, key] = match;
    const show = Number(digits);
    if (show <= 0 || String(show) !== digits) return undefined;
    if (key?.startsWith("a-") && (!menu || action !== "episode" || key[2] === "0"))
      return undefined;
    if (action === "show" && !key) return { button: { name: "podcast", show } };
    if (action === "episode" && key) return { button: { name: "podcast", show, episode: key } };
    if (!menu && action === "episodes" && key)
      return { button: { name: "podcast", show, after: key } };
    return undefined;
  }

  /**
   * What the Worker should make of the `data` of an interaction.
   *
   * @param kind - The interaction's type.
   * @param data - Its data.
   * @returns The command or button, or undefined.
   */
  function dataOracle(kind: Json | undefined, data: Json | undefined): object | undefined {
    if (kind === 5) return modalOracle(data);
    if (kind === 3) {
      const id = at(data, "custom_id");
      if (id === "cancel" || id === "clearclub" || id === "personal")
        return { button: { name: id } };
      if (typeof id !== "string" || id.length > 100) return undefined;
      const values = at(data, "values");
      const chosen =
        Array.isArray(values) && values.length === 1 && typeof values[0] === "string"
          ? values[0]
          : "";
      if (id === "propose") return { button: { name: "propose" } };
      for (const offset of [0, 5, 10, 15, 20]) {
        if (id === "volumes:" + offset) return { button: { name: "volumes", offset } };
      }
      if (id === "help")
        return ["books", "podcasts", "account", "club", "server"].includes(chosen)
          ? { button: { name: "help", topic: chosen } }
          : undefined;
      const form = ["book", "series", "podcasts", "recommend"].find(
        (name) => id === "form:" + name,
      );
      if (form) return { button: { name: "form", form } };
      if (id.startsWith("wish:")) {
        const wishlistId = id.substring(5);
        return at(data, "component_type") === 2 &&
          values === undefined &&
          wishlistId.length >= 44 &&
          wishlistId.length <= 91 &&
          [...wishlistId].every((c) => B64.includes(c))
          ? { button: { name: "wish", wishlistId } }
          : undefined;
      }
      if (id === "ld" || id.startsWith("ld:")) {
        const handle = id === "ld" ? chosen : id.substring(3);
        return handle.length >= 44 &&
          handle.length <= 91 &&
          [...handle].every((c) => B64.includes(c))
          ? { button: { name: "detail", workId: handle } }
          : undefined;
      }
      const check = id.startsWith("check:");
      if (check) {
        const work = id.substring(6);
        if (workId(id.substring(6))) return { button: { name: "check", work } };
        if (work.length >= 44 && work.length <= 91 && [...work].every((c) => B64.includes(c)))
          return { button: { name: "detail", workId: work, pricing: true } };
      }
      if (check || id === "price" || id.startsWith("price:")) {
        const key = id === "price" ? chosen : id.substring(6);
        return key.length >= 18 &&
          key.length <= 94 &&
          key[16] === ":" &&
          [...key.substring(0, 16)].every((c) => B64.includes(c)) &&
          !/[^\p{L}\p{M}\p{N} ]/u.test(key.substring(17))
          ? check
            ? { button: { name: "check", work: { key } } }
            : { button: { name: "price", key } }
          : undefined;
      }
      if (id === "suits" || id.startsWith("details:")) {
        const work = id === "suits" ? chosen : id.substring(8);
        return workId(work) ? { button: { name: "suits", work } } : undefined;
      }
      const podcast = podcastOracle(id, chosen);
      if (podcast) return podcast;
      if (id.startsWith("nominate:")) {
        const work = id.slice(9);
        return workId(work) ? { button: { name: "nominate", work } } : undefined;
      }
      const books = chosenOracle(data);
      if (id === "pick")
        return books?.length === 1 ? { button: { name: id, book: books[0] } } : undefined;
      const days = Array.from({ length: 32 }, (_, i) => i + 1).find(
        (one) => id === `vote:${String(one)}`,
      );
      if (days !== undefined)
        return books === undefined ? undefined : { button: { name: "vote", days, books } };
      const name = id.slice(0, 4);
      const codeHash = id.slice(5);
      if ((name !== "link" && name !== "pair") || id.charAt(4) !== ":") return undefined;
      return b64(codeHash, 32) ? { button: { name, codeHash } } : undefined;
    }
    const name = at(data, "name");
    const typing = entryOracle(data, "book");
    if (kind === 4) {
      const typed = at(typing, "value");
      if (name !== "nominate" && name !== "withdraw") return undefined;
      if (at(typing, "focused") !== true || typeof typed !== "string") return undefined;
      return { suggest: { name, text: typed.trim().substring(0, 100) } };
    }
    if (kind !== 2 || typeof name !== "string") return undefined;
    if (name === "vote") {
      const days = at(entryOracle(data, "days"), "value") ?? 3;
      const good = typeof days === "number" && days > 0 && days < 33 && days % 1 === 0;
      return good ? { command: { name, days } } : undefined;
    }
    const book = optionOracle(data, "book")?.substring(0, 100);
    if (name === "withdraw") return book === undefined ? undefined : { command: { name, book } };
    if (name === "nominate") {
      const author = optionOracle(data, "author")?.substring(0, 100);
      return book === undefined ? undefined : { command: { name, book, author } };
    }
    if (name === "taste") {
      const clubs = optionOracle(data, "clubs");
      return ["on", "off"].includes(clubs ?? "")
        ? { command: { name, clubs: clubs === "on" } }
        : undefined;
    }
    if (BARE.includes(name)) return { command: { name } };
    if (name === "link" || name === "pair") {
      const typed = optionOracle(data, "code");
      return { command: { name, code: typed === undefined ? undefined : normalizeCode(typed) } };
    }
    if (name === "unlink" || name === "default")
      return { command: { name, library: optionOracle(data, "library")?.substring(0, 100) } };
    const onlyList = name === "nominations" || name === "picks";
    if (!onlyList && !["book", "series", "podcasts", "recommend"].includes(name)) return undefined;
    const list = at(data, "options");
    const options = list === undefined ? [] : list;
    if (!Array.isArray(options)) return undefined;
    const allowed = ["private", ...(onlyList ? [] : ["query"])];
    if (["book", "recommend", "series"].includes(name)) allowed.push("scope");
    if (name === "podcasts") allowed.push("kind");
    const keys = options.map((o) => at(o, "name"));
    if (
      new Set(keys).size !== keys.length ||
      keys.some((k) => typeof k !== "string" || !allowed.includes(k))
    )
      return undefined;
    const hidden = entryOracle(data, "private");
    const flag = at(hidden, "value");
    if (hidden !== undefined && (at(hidden, "type") !== 5 || typeof flag !== "boolean"))
      return undefined;
    const command = { name, ...(flag ? { private: true } : {}) };
    if (onlyList) return { command };
    const max = name === "book" || name === "recommend" ? 500 : 100;
    const query = optionOracle(data, "query")?.substring(0, max);
    if (!query && (name !== "recommend" || keys.includes("query"))) return undefined;
    const scope = at(entryOracle(data, "scope"), "value");
    const collection = at(entryOracle(data, "kind"), "value");
    if (
      keys.includes("scope") &&
      (at(entryOracle(data, "scope"), "type") !== 3 || (scope !== "global" && scope !== "library"))
    )
      return undefined;
    if (keys.includes("kind") && collection !== "show" && collection !== "episode")
      return undefined;
    return {
      command: {
        ...command,
        ...(query ? { query } : {}),
        ...(scope ? { scope } : {}),
        ...(name === "podcasts" ? { kind: collection ?? "show" } : {}),
      },
    };
  }

  /** Validate only public IDs and plain menu labels from a message sent by this app. */
  function sourceOracle(json: Json | undefined) {
    const source = at(json, "message");
    const flags = at(source, "flags");
    const rows = at(source, "components");
    if (
      at(source, "application_id") !== at(json, "application_id") ||
      typeof flags !== "number" ||
      !Number.isInteger(flags) ||
      flags < 0 ||
      flags >= 2 ** 32 ||
      !Array.isArray(rows) ||
      rows.length > 40
    )
      return undefined;
    const children = rows
      .filter((row) => at(row, "type") === 1)
      .flatMap((row) => {
        const items = at(row, "components");
        return Array.isArray(items) && items.length <= 5 ? [items] : [];
      });
    const club = children
      .flat()
      .some((item) => at(item, "type") === 2 && at(item, "custom_id") === "propose");
    const result = {
      layout: Math.floor(flags / 32768) % 2 === 1,
      ephemeral: Math.floor(flags / 64) % 2 === 1,
      club,
    };
    const trim = (v: string) => v.replaceAll(/[\p{Cc}\p{Cf}\p{Cs}\p{Z}]+/gu, " ").trim();
    for (const items of children) {
      const item = items[0];
      const raw = at(item, "options");
      if (
        items.length !== 1 ||
        at(item, "custom_id") !== "suits" ||
        at(item, "type") !== 3 ||
        !Array.isArray(raw) ||
        raw.length < 1 ||
        raw.length > 25
      )
        continue;
      const values = raw.map((x) => at(x, "value"));
      if (!values.every(workId) || new Set(values).size !== raw.length) continue;
      const options = raw.flatMap((x, i) => {
        const label = at(x, "label");
        if (typeof label !== "string" || label.length > 100 || trim(label) === "") return [];
        const info = at(x, "description");
        let description = typeof info === "string" ? trim(info) : "";
        if (description.length > 100)
          description =
            description
              .slice(0, 99)
              .replace(/[\uD800-\uDBFF]$/u, "")
              .trimEnd() + "…";
        return [{ label: trim(label), value: values[i], ...(description ? { description } : {}) }];
      });
      if (options.length === raw.length)
        return {
          ...result,
          menu: {
            type: 3,
            custom_id: "suits",
            options,
            min_values: 1,
            max_values: 1,
            placeholder: "View another book",
          },
        };
    }
    return result;
  }

  /**
   * Who sent an interaction and from where.
   *
   * @param json - The interaction.
   * @returns The origin, or undefined.
   */
  function originOracle(json: Json): object | undefined {
    const application = at(json, "application_id");
    const token = at(json, "token");
    const guild = at(json, "guild_id") ?? undefined;
    const user = at(guild === undefined ? json : at(json, "member"), "user");
    const names = [at(user, "global_name"), at(user, "username")];
    const name = names.find((one) => typeof one === "string" && one.length > 0) as
      string | undefined;
    const id = at(user, "id");
    if (!discordId(application) || !discordId(id) || name === undefined) return undefined;
    if (typeof token !== "string" || token.length === 0 || token.length > 1024) return undefined;
    if (![...token].every((ch) => `${B64}.=`.includes(ch))) return undefined;
    const from = { application, token, user: { id, name: name.substring(0, 64) } };
    if (guild === undefined) return { ...from, direct: at(json, "context") === 1 };
    const channel = at(json, "channel_id");
    if (!discordId(guild) || !discordId(channel)) return undefined;
    const own = at(json, "app_permissions");
    let canPost = false;
    let canPoll = false;
    if (typeof own === "string" && own.length >= 1 && own.length <= 30 && !/[^0-9]/.test(own)) {
      const has = (bit: bigint): boolean => (BigInt(own) / bit) % 2n === 1n;
      canPost = has(8n) || (has(1024n) && has(2048n) && has(16384n));
      canPoll = has(8n) || has(2n ** 49n);
    }
    const installed = at(at(json, "authorizing_integration_owners"), "0") === guild;
    return {
      ...from,
      direct: false,
      server: { guild, channel, canPost, canPoll, installed },
    };
  }

  it("reads exactly who did what and where", () => {
    const parts = [
      ...JSON_PARTS,
      '"type":3,',
      '"type":4,',
      '"type":5,',
      '"type":18,',
      '"name":"podcasts",',
      '{"name":"kind","value":"episode"},',
      '"custom_id":"help",',
      '"custom_id":"prompt:search",',
      '"custom_id":"query",',
      "personal",
      "form:",
      "ld:",
      "wish:",
      "format:audio:",
      "check:",
      "details:",
      "volumes:",
      '"custom_id":"volumes:20",',
      "episode:",
      "episodes:",
      "a-1000809998543",
      "show:",
      '"context":1,',
      '"focused":true,',
      '"name":"nominate",',
      '"name":"vote",',
      '"value":32,',
      '"custom_id":"pick",',
      '"custom_id":"suits",',
      '"name":"taste",',
      '"W0123456789ABCDEFGHJKMNPQRS"',
      "vote:",
      "nominate:",
      '"authorizing_integration_owners":{"0":"300000000000000001"},',
      '"name":"recommend",',
      '"7",',
      '"app_permissions":"562949953421312",',
      '"guild_id":null,',
      '"global_name":"",',
      '"permissions":"8",',
      '"app_permissions":"8",',
      '"app_permissions":"3072",',
      '"name":"search",',
      '{"name":"scope","type":3,"value":"global"},',
      '{"name":"scope","type":3,"value":"library"},',
      "cancel",
      "pair:",
      "0",
      "7",
    ];
    fuzz("interaction", parts, (text) => {
      const parsed = parseInteraction(text);
      const json = read(text);
      if (at(json, "type") === 1) {
        assert.deepEqual(parsed, { kind: "ping" });
        return true;
      }
      const origin = json === undefined ? undefined : originOracle(json);
      const what = dataOracle(at(json, "type"), at(json, "data"));
      if (origin === undefined || what === undefined) {
        assert.equal(parsed, undefined);
        return false;
      }
      const kind = Object.keys(what)[0];
      const source = kind === "button" && at(json, "type") === 3 ? sourceOracle(json) : undefined;
      assert.deepEqual(parsed, { kind, origin, ...what, ...(source ? { source } : {}) });
      return true;
    });
  });

  it("normalizes a code to the same characters however it is typed", () => {
    assert.equal(normalizeCode(" abcd-2345 "), "ABCD2345");
    assert.equal(normalizeCode("oOiI lL00"), "00111100");
    assert.equal(normalizeCode("ABCDU345"), undefined);
    assert.equal(normalizeCode("A".repeat(65)), undefined);
    const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    const rand = rng(7);
    for (let i = 0; i < ROUNDS; i++) {
      const code = normalizeCode(mutate(rand, "ABCD-2345", ["o", "l", "u", "-", " ", "z", "9"]));
      if (code === undefined) continue;
      assert.equal(code.length, CODE_LENGTH);
      assert.ok([...code].every((ch) => alphabet.includes(ch)));
      assert.equal(normalizeCode(code), code);
    }
  });
});

describe("frame", () => {
  /**
   * Whether a value is text the bot may show.
   *
   * @param value - Candidate.
   * @returns True when it is.
   */
  function shown(value: Json | undefined): value is string {
    return typeof value === "string" && value.length <= MAX_TEXT && plain(value, MAX_TEXT) !== "";
  }

  /** A library link needs a holding, a public origin and exactly one work id. */
  function libraryPage(book: Json | undefined): object {
    const libraryUrl = at(book, "libraryUrl");
    if (at(book, "held") !== true || !linkOracle(libraryUrl)) return {};
    const url = new URL(libraryUrl);
    const [root, books, id, extra] = url.pathname.split("/");
    if (root || books !== "books" || extra !== undefined || url.hostname.endsWith(".example"))
      return {};
    return id && id.length <= 128 && [...id].every((c) => B64.includes(c)) ? { libraryUrl } : {};
  }

  /** A Discover page names a store and its product on a public library host. */
  function discoverPage(book: Json | undefined): object {
    const discoverUrl = at(book, "discoverUrl");
    if (at(book, "held") !== false || !linkOracle(discoverUrl)) return {};
    const url = new URL(discoverUrl);
    const [root, books, ...parts] = url.pathname.split("/");
    if (root || books !== "books" || parts.length !== 2 || url.hostname.endsWith(".example"))
      return {};
    return parts.every(
      (part) => part && part.length <= 128 && [...part].every((c) => B64.includes(c)),
    )
      ? { discoverUrl }
      : {};
  }

  /** Personal fields never survive in a shared announcement. */
  function privateFields(book: Json): object {
    const workId = at(book, "workId");
    const description = at(book, "description");
    const seriesPosition = at(book, "seriesPosition");
    const held = at(book, "held");
    const match = suitsOracle(at(book, "access"));
    const access =
      held !== true
        ? match
        : match && "held" in match && match.held === true && "percent" in match
          ? {
              held: true,
              percent: match.percent,
              ...("radar" in match ? { radar: match.radar } : {}),
            }
          : undefined;
    const raw = at(book, "formats");
    const formats: string[] = [];
    if (Array.isArray(raw) && raw.length <= 3) {
      for (const item of raw) {
        if (
          typeof item === "string" &&
          ["audio", "ebook", "print"].includes(item) &&
          !formats.includes(item)
        )
          formats.push(item);
      }
    }
    const validHandle =
      typeof workId === "string" &&
      workId.length >= 44 &&
      workId.length <= 91 &&
      [...workId].every((c) => B64.includes(c));
    const synopsis =
      typeof description === "string" &&
      description.length <= 3000 &&
      plain(description, 3000) !== "";
    return {
      ...(validHandle ? { workId } : {}),
      ...(synopsis ? { description } : {}),
      ...(shown(at(book, "series")) && shown(seriesPosition) ? { seriesPosition } : {}),
      ...(formats.length ? { formats } : {}),
      ...(typeof held === "boolean" ? { held } : {}),
      ...(access ? { access } : {}),
      ...libraryPage(book),
    };
  }

  /**
   * The books of a message, with nothing but what the bot uses.
   *
   * @param json - The object that holds them.
   * @param personal - True only in private answers to a patron.
   * @returns The list, or undefined.
   */
  function booksOracle(
    json: Json | undefined,
    personal: boolean,
  ): { books: object[]; more: number } | undefined {
    const books = at(json, "books");
    const more = at(json, "more");
    if (!Array.isArray(books) || books.length > MAX_BOOKS) return undefined;
    if (typeof more !== "number" || more < 0 || more > 2 ** 53 - 1 || more % 1 !== 0)
      return undefined;
    const out: object[] = [];
    for (const book of books) {
      const title = at(book, "title");
      const authors = at(book, "authors");
      if (!shown(title) || !Array.isArray(authors) || authors.length > MAX_AUTHORS)
        return undefined;
      if (authors.some((author) => !shown(author))) return undefined;
      const narrators = at(book, "narrators");
      const series = at(book, "series");
      const minutes = at(book, "minutes");
      const cover = at(book, "cover");
      const readers = Array.isArray(narrators) && narrators.length > 0 && narrators.length <= 5;
      out.push({
        title,
        authors,
        ...(personal ? privateFields(book) : {}),
        ...(readers && narrators.every(shown) ? { narrators } : {}),
        ...(shown(series) ? { series } : {}),
        ...(typeof minutes === "number" &&
        /^[1-9][0-9]{0,5}$/.test(String(minutes)) &&
        minutes <= 100000
          ? { minutes }
          : {}),
        ...(coverOracle(cover) ? { cover } : {}),
      });
    }
    return { books: out, more };
  }

  /**
   * Whether a value is a cover the bot may show, read without `URL`.
   *
   * @param value - Candidate.
   * @returns True when it is.
   */
  function coverOracle(value: Json | undefined): value is string {
    if (typeof value !== "string" || value.length > MAX_COVER || /[?#]/.test(value)) return false;
    const host = COVER_HOSTS.find((one) => value.startsWith(`https://${one}/`));
    if (host === undefined) return false;
    // Characters a browser would write another way, and dot segments.
    const rest = value.slice(`https://${host}`.length);
    if (/[^!-~]|["<>]/.test(rest)) return false;
    if (/[\\^`{}]/.test(rest)) return false;
    return !rest.split("/").some((part) => /^(\.|%2e){1,2}$/i.test(part));
  }

  /**
   * Whether a value is a link the bot may show, by what `URL` would change.
   *
   * @param value - Candidate.
   * @returns True when it is.
   */
  function linkOracle(value: Json | undefined): value is string {
    if (typeof value !== "string" || value.length > MAX_COVER) return false;
    const host = /^https:[/]{2}([^/?#]+)[/]/.exec(value)?.[1];
    if (host === undefined || host.includes("@") || /[?#]/.test(value)) return false;
    try {
      const url = new URL(value);
      const labels = url.hostname.split(".");
      return (
        url.toString() === value &&
        labels.length > 1 &&
        labels.every((part) => /^[a-z0-9-]+$/.test(part)) &&
        /^[a-z]{2,63}$/.test(labels.at(-1) ?? "") &&
        ![
          "internal",
          "invalid",
          "local",
          "localhost",
          "lan",
          "home",
          "arpa",
          "intranet",
          "corp",
          "test",
          "onion",
          "localdomain",
        ].includes(labels.at(-1) ?? "")
      );
    } catch {
      return false;
    }
  }

  /** The monetary part shared by legacy prices and explicit quotes. */
  function priceOracle(price: Json | undefined): object | undefined {
    const amount = at(price, "amount");
    const currency = at(price, "currency");
    const url = at(price, "url");
    if (
      typeof amount !== "number" ||
      amount % 1 !== 0 ||
      amount < 0 ||
      amount > 1e8 ||
      typeof currency !== "string" ||
      currency.length !== 3 ||
      ![...currency].every((ch) => ch >= "A" && ch <= "Z")
    )
      return undefined;
    return { amount, currency, ...(linkOracle(url) ? { url } : {}) };
  }

  /** Only quotes for the selected edition with an explicit audience. */
  function quotesOracle(raw: Json | undefined): object[] {
    const out: object[] = [];
    if (!Array.isArray(raw) || raw.length > 6) return out;
    for (const row of raw) {
      const price = priceOracle(row);
      const store = at(row, "store");
      const audience = at(row, "audience");
      if (!price || !shown(store) || (audience !== "public" && audience !== "member")) continue;
      const credits = at(row, "credits");
      const observedAt = at(row, "observedAt");
      const member =
        audience === "member" &&
        typeof credits === "number" &&
        credits % 1 === 0 &&
        credits >= 1 &&
        credits <= 100;
      const dated =
        typeof observedAt === "string" &&
        /^[0-9]{4}(-[0-9]{2}){2}T[0-9]{2}(:[0-9]{2}){2}([.][0-9]{1,9})?(Z|[+-][0-9]{2}:[0-9]{2})$/.test(
          observedAt,
        ) &&
        !Number.isNaN(new Date(observedAt).getTime());
      out.push({
        ...price,
        store,
        audience,
        ...(member ? { credits } : {}),
        ...(dated ? { observedAt } : {}),
      });
    }
    return out;
  }

  /** Read bounded taste spokes by scalar, separately from the Worker parser. */
  function radarOracle(source: Json | undefined): object {
    if (!Array.isArray(source) || !source.length || source.length > 6) return {};
    const radar = [];
    for (const part of source) {
      const name = at(part, "name");
      const share = at(part, "share"),
        bookShare = at(part, "bookShare");
      if (
        typeof name !== "string" ||
        !name.trim() ||
        new TextEncoder().encode(name).byteLength > 64 ||
        Array.from(name).some((c) => /[\p{Cc}\p{Cs}\p{Cf}\p{Zl}\p{Zp}]/u.test(c)) ||
        [share, bookShare].some((n) => typeof n !== "number" || n % 1 || n < 0 || n > 1000)
      )
        return {};
      radar.push({ name: name.trim(), share, bookShare });
    }
    return { radar };
  }

  /**
   * How one book goes with a patron.
   *
   * @param json - The answer.
   * @returns What it says, or undefined.
   */
  function suitsOracle(json: Json | undefined): object | undefined {
    const [percent, held, price, sample] = ["percent", "held", "price", "sample"].map((key) =>
      at(json, key),
    );
    if (held !== true && held !== false) return undefined;
    const wishlistId = at(json, "wishlistId");
    const paid = held ? undefined : priceOracle(price);
    const offers = held ? [] : quotesOracle(at(json, "offers"));
    return {
      ...(typeof percent === "number" && percent % 1 === 0 && percent >= 0 && percent <= 100
        ? { percent, ...radarOracle(at(json, "radar")) }
        : {}),
      held,
      ...libraryPage(json),
      ...discoverPage(json),
      ...(!held &&
      typeof wishlistId === "string" &&
      wishlistId.length >= 44 &&
      wishlistId.length <= 91 &&
      [...wishlistId].every((c) => B64.includes(c))
        ? { wishlistId }
        : {}),
      ...(paid ? { price: paid } : {}),
      ...(offers.length ? { offers } : {}),
      ...(linkOracle(sample) ? { sample } : {}),
    };
  }

  /**
   * What the Worker should make of a message.
   *
   * @param text - The message.
   * @returns The message, or undefined.
   */
  function frameOracle(text: string): object | undefined {
    const json = text.length > MAX_FRAME ? undefined : read(text);
    const type = at(json, "type");
    const name = at(json, "name");
    if (type === "hello") return libraryName(name) ? { type, name } : undefined;
    if (type === "answer") {
      const nonce = at(json, "nonce");
      const answer = at(json, "answer");
      const kind = at(answer, "kind");
      const reason = at(answer, "reason");
      if (!requestId(nonce)) return undefined;
      if (kind === "done") return { type, nonce, answer: { kind } };
      if (kind === "refused" && /^(not_linked|not_allowed|expired|failed)$/.test(String(reason)))
        return typeof reason === "string" ? { type, nonce, answer: { kind, reason } } : undefined;
      if (kind === "tastes") {
        const books = at(answer, "books");
        const said = /^(likely|neutral|unlikely|unknown)$/;
        const good =
          Array.isArray(books) &&
          books.length < 49 &&
          books.every((one) => typeof one === "string" && said.test(one));
        return good ? { type, nonce, answer: { kind, books } } : undefined;
      }
      if (kind === "suits") {
        const suits = suitsOracle(answer);
        return suits === undefined ? undefined : { type, nonce, answer: { kind, ...suits } };
      }
      const list = kind === "books" ? booksOracle(answer, true) : undefined;
      return list === undefined ? undefined : { type, nonce, answer: { kind, ...list } };
    }
    const id = at(json, "id");
    const guild = at(json, "guild");
    const user = at(json, "user");
    const hash = at(json, "hash");
    const kind = at(json, "kind");
    if (!requestId(id)) return undefined;
    if (type === "code" && (kind === "patron" || kind === "server") && b64(hash, 32))
      return { type, id, kind, hash };
    if (type === "unlink" && discordId(user)) return { type, id, user };
    if (type === "unpair" && discordId(guild)) return { type, id, guild };
    const list = type === "added" ? booksOracle(json, false) : undefined;
    if (list === undefined || list.books.length === 0 || !discordId(guild)) return undefined;
    return { type, id, guild, ...list };
  }

  it("accepts exactly the messages of the protocol, and keeps nothing else of them", () => {
    assert.equal(parseFrame(" ".repeat(MAX_FRAME) + "{}"), undefined);
    const parts = [
      ...JSON_PARTS,
      '"type":"added",',
      '"kind":"server",',
      '"extra":"x",',
      '{"title":"T","authors":[]},',
      "1e400",
      "9007199254740993",
      " ".repeat(MAX_TEXT),
      "x".repeat(MAX_TEXT),
      '{"title":"\\u200b \\u202e","authors":[]},',
      '"narrators":["N"],',
      '"minutes":60,',
      '"likely",',
      '"maybe",',
      '"percent":101,',
      '"amount":-1,',
      '"currency":"usd",',
      '"held":1,',
      '"audience":"member",',
      '"credits":1,',
      '"formats":["audio","print","print"],',
      '"libraryUrl":"https://node.local/books/1",',
      '"discoverUrl":"https://books.example.org/books/audible/B000000001",',
      "https://a:b@shop.example/x",
      "https://shop.example",
      "100001",
      "https://m.media-amazon.com/images/I/a.jpg",
      "https://m.media-amazon.com@evil.example/a.jpg",
      "https://covers.libro.fm:8443/a.jpg",
      "/../",
      "%2e%2e/",
      "#",
      "?a=b",
      "M.",
    ];
    fuzz("frame", parts, (text) => {
      const expected = frameOracle(text);
      assert.deepEqual(parseFrame(text), expected);
      return expected !== undefined;
    });
  });
});

describe("shown text", () => {
  /**
   * Checks that Discord reads text as plain: a scan that skips escaped
   * characters finds no punctuation left, and there is one line.
   *
   * @param text - Rendered text.
   */
  function assertPlain(text: string): void {
    for (let i = 0; i < text.length; i++) {
      const ch = text.charAt(i);
      if (ch === "\\") {
        i += 1;
        assert.match(text.charAt(i), /^[^A-Za-z0-9\s]$/);
        continue;
      }
      const code = ch.charCodeAt(0);
      const alphanumeric = /^[A-Za-z0-9 ]$/.test(ch);
      assert.ok(alphanumeric || code > 0xa0, `unescaped ${JSON.stringify(ch)}`);
    }
    assert.ok(!/[\u200b-\u200f\u2028-\u202e\u2066-\u2069\ufeff]/.test(text));
    assert.ok(!/\p{Cs}/u.test(text));
  }

  it("never leaves a link, a mention, formatting or a second line in outside text", () => {
    const parts = ["@", "<@1>", "https://", "](", "\\", "\n", "`", "||", "\ud800", "\u202e", "*"];
    fuzz("text", parts, (text) => {
      const out = plain(text, 60);
      assertPlain(out);
      assert.ok([...out.replaceAll(/\\(.)/g, "$1")].length <= 60);
      return true;
    });
  });

  it("keeps the words", () => {
    assert.equal(plain("Dune  Messiah\n", 60), "Dune Messiah");
    assert.equal(plain("abcdef", 4), "abc…");
    assert.equal(plain("📚📚", 2), "📚📚");
  });

  it("fits any list in one message, and counts what it left out", () => {
    const long = { title: "*".repeat(MAX_TEXT), authors: ["_".repeat(MAX_TEXT)] };
    const list = { books: Array.from({ length: MAX_BOOKS }, () => long), more: 2 ** 53 - 1 - 10 };
    const name = "[".repeat(MAX_LIBRARY_NAME);
    const single = booksMessage("search", name, list);
    assert.equal(single.embeds?.length, 1);
    assert.ok(single.content.length <= MAX_CONTENT);
    for (const { content } of [booksMessage("recommend", name, list)]) {
      assert.ok(content.length <= MAX_CONTENT, String(content.length));
      const shown = content.split("\n").filter((line) => line.startsWith("- ")).length;
      assert.ok(shown > 0 && shown < MAX_BOOKS);
      assert.ok(content.endsWith(`and ${String(list.more + MAX_BOOKS - shown)} more`));
    }
  });
});

describe("a post of new books", () => {
  it("fits its cards in one message however long the words are", () => {
    const text = "*".repeat(MAX_TEXT);
    const cover = `https://covers.libro.fm/${"a".repeat(400)}`;
    const long = {
      title: text,
      authors: [text],
      narrators: [text],
      series: text,
      minutes: 99_999,
      cover,
    };
    const list = { books: Array.from({ length: MAX_BOOKS }, () => long), more: 2 ** 53 - 1 };
    const post = addedMessage("[".repeat(MAX_LIBRARY_NAME), list);
    const cards = post.embeds ?? [];
    assert.equal(cards.length, MAX_BOOKS);
    const size = cards.reduce(
      (sum, card) => sum + card.title.length + (card.description ?? "").length,
      0,
    );
    // Discord's limits: 6,000 characters over all cards, 256 for a title.
    assert.ok(size <= 6000, String(size));
    assert.ok(cards.every((card) => card.title.length <= 256));
    assert.ok(post.content.length <= MAX_CONTENT);
    assert.equal(post.flags, 0);
  });

  it("says only what is known about a book", () => {
    const [bare, short, full] =
      addedMessage("L", {
        books: [
          { title: "A", authors: [] },
          { title: "B", authors: ["X"], minutes: 45 },
          { title: "C", authors: ["X", "Y"], narrators: ["Z"], series: "S 2", minutes: 120 },
        ],
        more: 0,
      }).embeds ?? [];
    assert.equal(bare !== undefined && "description" in bare, false);
    assert.equal(short?.description, "by X\n45 min");
    assert.equal(full?.description, "by X\\, Y · read by Z\nS 2 · 2 h");
  });
});

describe("Discord's replies", () => {
  it("calls a place gone only when Discord names it so", () => {
    fuzz("reply", [...JSON_PARTS, "10004", "10003", "50001", '"code":10004,'], (text) => {
      const code = at(read(text), "code");
      const gone = code === 10003 || code === 10004;
      assert.equal(readOutcome(404, text), gone ? "gone" : "missing");
      const left = code === 10004 || code === 50001 ? false : undefined;
      assert.equal(readMembership(404, text), left);
      assert.equal(readMembership(403, text), left);
      assert.equal(readMembership(200, text), true);
      assert.equal(readMembership(401, text), undefined);
      assert.equal(readMembership(500, text), undefined);
      assert.equal(readOutcome(200, text), "ok");
      assert.equal(readOutcome(204, text), "ok");
      assert.equal(readOutcome(403, text), "forbidden");
      assert.equal(readOutcome(429, text), "later");
      assert.equal(readOutcome(502, text), "later");
      assert.equal(readOutcome(400, text), "failed");
      return gone;
    });
  });
});

describe("a poll's votes", () => {
  it("counts only a poll with exactly the answers that were posted", () => {
    const answers = ["Dune by Frank Herbert", "Emma"];
    const parts = [...JSON_PARTS, "1", "2", '"count":3,', '"id":1,', "Emma", "true"];
    fuzz("tally", parts, (text) => {
      const json = read(text);
      const poll = at(json, "poll");
      const listed = at(poll, "answers");
      const results = at(poll, "results");
      const counts = at(results, "answer_counts");
      let expected: object | undefined;
      if (Array.isArray(listed) && Array.isArray(counts)) {
        const texts = listed.map((one) => at(at(one, "poll_media"), "text"));
        const votes = listed.map((one) => {
          const row = counts.find(
            (count) => at(count, "id") === at(one, "answer_id") && at(count, "id") !== null,
          );
          return row === undefined ? 0 : at(row, "count");
        });
        const good = votes.every(
          (count) =>
            typeof count === "number" && count >= 0 && count % 1 === 0 && count <= 2 ** 53 - 1,
        );
        if (JSON.stringify(texts) === JSON.stringify(answers) && good)
          expected = { final: at(results, "is_finalized") === true, votes };
      }
      assert.deepEqual(parseTally(json, answers), expected);
      return expected !== undefined;
    });
  });
});

/** Check catalog names independently before and after the display byline is joined. */
function checkCredits(book: CatalogBook, source: Json | undefined) {
  const line = (raw: Json) => {
    if (typeof raw !== "string") return "";
    const clean = raw.replaceAll(/[\p{Cc}\p{Cf}\p{Cs}\p{Z}]+/gu, " ").trim();
    if (clean.length <= MAX_BOOK_TEXT) return clean;
    return (
      clean
        .slice(0, MAX_BOOK_TEXT - 1)
        .replace(/[\uD800-\uDBFF]$/u, "")
        .trimEnd() + "…"
    );
  };
  const raw = at(source, "authors");
  const names = Array.isArray(raw) ? raw.slice(0, MAX_LIST).map(line).filter(Boolean) : [];
  assert.deepEqual(book.authorNames, names);
  assert.equal(book.authors, line(names.slice(0, 3).join(", ")));
}

describe("the catalog's books", () => {
  it("keeps only books with a work id and a title, in one line each", () => {
    const parts = [...JSON_PARTS, '"ok":false,', "W0", "X", "\\n", "\\u202e", "a".repeat(250)];
    fuzz("catalog", parts, (text) => {
      const json = read(text);
      const value = at(json, "value");
      const books = readBooks(json);
      if (at(json, "ok") !== true || !Array.isArray(value)) {
        assert.equal(books, undefined);
        return false;
      }
      const known = value.slice(0, 25).filter((one) => {
        const title = at(one, "title");
        return workId(at(one, "id")) && typeof title === "string" && plain(title, 200) !== "";
      });
      assert.deepEqual(
        books?.map((book) => book.work),
        known.map((one) => at(one, "id")),
      );
      for (const [i, book] of (books ?? []).entries()) {
        checkCredits(book, known[i]);
        for (const shown of [book.title, book.authors]) {
          assert.ok(shown.length <= 200);
          assert.equal(shown, shown.trim());
          assert.doesNotMatch(shown, /[\p{Cc}\p{Cf}\p{Cs}\u2028\u2029]/u);
        }
      }
      return known.length > 0;
    });
  });
});

describe("the catalog's themes", () => {
  it("keeps only found books with a score from 0 to 1, in the catalog's order", () => {
    const parts = [
      ...JSON_PARTS,
      '"score":0.5,',
      '"score":2,',
      "W0",
      "\\u202e",
      "1e400",
      '"Smith, Bob",',
      "a".repeat(250),
    ];
    fuzz("found", parts, (text) => {
      const json = read(text);
      const books = at(at(json, "value"), "books");
      const found = readFound(json);
      if (at(json, "ok") !== true || !Array.isArray(books)) {
        assert.equal(found, undefined);
        return false;
      }
      const usable = books.slice(0, 25).filter((one) => {
        const title = at(one, "title");
        const score = at(one, "score");
        return (
          workId(at(one, "id")) &&
          typeof title === "string" &&
          plain(title, 200) !== "" &&
          typeof score === "number" &&
          Math.min(Math.max(score, 0), 1) === score
        );
      });
      const ids = usable.map((one) => at(one, "id"));
      const known = usable.filter((_, i) => ids.indexOf(ids[i]) === i);
      assert.deepEqual(
        found?.map((book) => [book.work, book.score]),
        known.map((one) => [at(one, "id"), at(one, "score")]),
      );
      for (const [i, book] of (found ?? []).entries()) checkCredits(book, known[i]);
      return known.length > 0;
    });
  });

  it("keeps bounded lines of what is known about a book", () => {
    const parts = [...JSON_PARTS, "\\n", "\\u202e", "x".repeat(300), '"a",'.repeat(70), "true"];
    fuzz("details", parts, (text) => {
      const json = read(text);
      const value = at(json, "value");
      const details = readDetails(json);
      if (at(json, "ok") !== true || !Array.isArray(value)) {
        assert.equal(details, undefined);
        return false;
      }
      const last = new Map(
        value
          .slice(0, 25)
          .filter((one) => workId(at(one, "id")))
          .map((one) => [at(one, "id"), one]),
      );
      assert.deepEqual([...(details?.keys() ?? [])].toSorted(), [...last.keys()].toSorted());
      for (const [id, one] of details ?? []) {
        const from = last.get(id);
        assert.equal(one.audio, at(from, "audio") === true);
        for (const [scheme, size] of [
          ["asin", 10],
          ["isbn", 13],
        ] as const) {
          const value = String(at(from, scheme));
          const told = value.length === size && typeof at(from, scheme) === "string";
          const odd = scheme === "asin" ? /[^0-9A-Z]/ : /[^0-9]/;
          assert.equal(one[scheme], told && !odd.test(value) ? value : undefined);
        }
        const cover = at(from, "coverId");
        assert.equal(
          one.cover,
          typeof cover === "number" && Number.isInteger(cover) && cover >= 1 && cover < 2 ** 31
            ? "attachment://cover-" + cover + ".jpg"
            : undefined,
        );
        const duration = at(from, "minutes");
        assert.equal(
          one.minutes,
          typeof duration === "number" &&
            Number.isInteger(duration) &&
            duration > 0 &&
            duration <= 999999
            ? duration
            : undefined,
        );
        const media = at(from, "editions");
        const seen = new Map<string, object>();
        if (Array.isArray(media)) {
          for (const row of media.slice(0, 3)) {
            const format = at(row, "format");
            if (
              typeof format !== "string" ||
              !["print", "audio", "ebook"].includes(format) ||
              seen.has(format)
            )
              continue;
            const asin = at(row, "asin");
            const isbn = at(row, "isbn");
            seen.set(format, {
              format,
              ...(typeof asin === "string" && asin.length === 10 && !/[^A-Z0-9]/.test(asin)
                ? { asin }
                : {}),
              ...(typeof isbn === "string" && isbn.length === 13 && !/[^0-9]/.test(isbn)
                ? { isbn }
                : {}),
            });
          }
        }
        assert.deepEqual(
          (one.editions ?? []).map(({ imprint, ...stable }) => {
            assert.ok(
              !imprint || (imprint.length <= 160 && !/[\p{Cc}\p{Cf}\p{Cs}]/u.test(imprint)),
            );
            return stable;
          }),
          [...seen.values()],
        );
        const formats = [...seen.keys()];
        if (one.audio && !seen.has("audio")) formats.unshift("audio");
        assert.deepEqual(one.formats ?? [], formats);
        for (const [kind, max] of [
          ["print", 6],
          ["audio", 3],
          ["ebook", 3],
        ] as const) {
          const list = at(from, kind + "Isbns");
          const valid =
            Array.isArray(list) && formats.includes(kind)
              ? list.slice(0, max).filter((code: unknown) => {
                  if (
                    typeof code !== "string" ||
                    code.length !== 13 ||
                    /[^0-9]/.test(code) ||
                    !["978", "979"].includes(code.slice(0, 3))
                  )
                    return false;
                  let sum = 0;
                  for (let i = 0; i < 12; i += 2) sum += Number(code[i]) + 3 * Number(code[i + 1]);
                  return (10 - (sum % 10)) % 10 === Number(code[12]);
                })
              : [];
          assert.deepEqual(one[`${kind}Isbns`] ?? [], [...new Set(valid)]);
        }
        const reference = at(at(from, "unspecified"), "isbn");
        assert.equal(
          one.unspecified?.isbn,
          !formats.length &&
            typeof reference === "string" &&
            reference.length === 13 &&
            ["978", "979"].includes(reference.slice(0, 3)) &&
            !/[^0-9]/.test(reference)
            ? reference
            : undefined,
        );
        if (one.unspecified)
          assert.ok(
            one.unspecified.imprint.length <= 160 &&
              !/[\p{Cc}\p{Cf}\p{Cs}]/u.test(one.unspecified.imprint),
          );
        assert.ok((one.narrators?.length ?? 0) <= 4);
        assert.ok(one.description.length <= MAX_DESCRIPTION && one.genres.length <= MAX_LIST);
        for (const parts of [one.seriesParts, one.display?.seriesParts]) {
          assert.ok((parts?.length ?? 0) <= MAX_LIST);
          for (const part of parts ?? []) {
            assert.ok(part.name.length >= 1 && part.name.length <= MAX_BOOK_TEXT);
            assert.ok((part.place?.length ?? 0) <= 32);
            assert.doesNotMatch(
              part.name + (part.place ?? ""),
              /[\p{Cc}\p{Cf}\p{Cs}\u2028\u2029]/u,
            );
          }
        }
        const display = at(from, "display");
        assert.equal(
          one.display !== undefined,
          Array.isArray(at(display, "series")) && Array.isArray(at(display, "genres")),
        );
        assert.ok((one.display?.genres.length ?? 0) <= MAX_LIST);
        for (const line of [
          one.description,
          one.series,
          ...one.genres,
          one.display?.series ?? "",
          ...(one.display?.genres ?? []),
          ...(one.narrators ?? []),
          one.published ?? "",
        ]) {
          assert.ok(line.length <= (line === one.description ? MAX_DESCRIPTION : 220));
          assert.doesNotMatch(line, /[\p{Cc}\p{Cf}\p{Cs}\u2028\u2029]/u);
        }
      }
      return last.size > 0;
    });
  });
});

describe("Discord's signature", () => {
  /** The clock, which the corpus was signed for. */
  const NOW = 1_798_300_000;

  /** Mutated requests; each one is signed and checked. */
  const SIGNED_ROUNDS = 4_000;

  /**
   * The verdict of the code under test.
   *
   * @param key - Public key.
   * @param timestamp - The timestamp header.
   * @param signature - The signature header.
   * @param body - The body.
   * @returns Whether it was accepted.
   */
  function verdict(
    key: string,
    timestamp: string,
    signature: string,
    body: string,
  ): Promise<boolean> {
    const bytes = new TextEncoder().encode(body);
    return isFromDiscord(key, { signature, timestamp }, bytes, NOW * 1000);
  }

  /**
   * What the verdict must be. An Ed25519 signature is a function of the key
   * and the message, so signing again tells the one that is right without
   * verifying any.
   *
   * @param timestamp - The timestamp header.
   * @param signature - The signature header.
   * @param body - The body.
   * @returns Whether to accept it.
   */
  async function oracle(timestamp: string, signature: string, body: string): Promise<boolean> {
    if (timestamp.length < 1 || timestamp.length > 12) return false;
    let seconds = 0;
    for (const ch of timestamp) {
      const digit = "0123456789".indexOf(ch);
      if (digit < 0) return false;
      seconds = seconds * 10 + digit;
    }
    if (seconds < NOW - MAX_SKEW_SECONDS || seconds > NOW + MAX_SKEW_SECONDS) return false;
    const right = (await sign(body, timestamp))["X-Signature-Ed25519"] ?? "";
    // ASCII only: other characters also become a hex digit in lower case.
    const digits = signature.replaceAll(/[A-F]/g, (ch) => ch.toLowerCase());
    return digits === right;
  }

  it("judges every seed as its name says", async () => {
    for (const [name, text] of seeds("signature")) {
      const { key, timestamp, signature, body } = JSON.parse(text) as Record<string, string>;
      const accepted = await verdict(key ?? "", timestamp ?? "", signature ?? "", body ?? "");
      assert.equal(accepted, name.startsWith("accept_"), name);
    }
  });

  it("accepts exactly a recent timestamp with the one right signature", async () => {
    const corpus = seeds("signature").map(
      ([, text]) => JSON.parse(text) as Record<"timestamp" | "body", string>,
    );
    const rand = rng(0x516e);
    const parts = ["0", "1", "9", "a", "F", "+", "-", ".", " ", "e3", "00"];
    const seen = { accepted: 0, late: 0, forged: 0 };
    for (let i = 0; i < SIGNED_ROUNDS; i++) {
      let { timestamp, body } = choose(rand, corpus);
      // Signed after these changes, so only the timestamp can be wrong.
      if (rand() < 0.5) timestamp = String(NOW + Math.floor((rand() - 0.5) * 3 * MAX_SKEW_SECONDS));
      if (rand() < 0.2) timestamp = mutate(rand, timestamp, parts);
      if (rand() < 0.5) body = mutate(rand, body, parts);
      let signature = (await sign(body, timestamp))["X-Signature-Ed25519"] ?? "";
      const honest = signature;
      // Changed after it was signed.
      const change = rand();
      if (change < 0.15) signature = mutate(rand, signature, parts);
      else if (change < 0.3) timestamp = mutate(rand, timestamp, parts);
      else if (change < 0.45) body = mutate(rand, body, parts);
      else if (change < 0.55) signature = signature.toUpperCase();
      // A digit moved between the timestamp and the body signs the same.
      else if (change < 0.6)
        [timestamp, body] = [timestamp.slice(0, -1), timestamp.slice(-1) + body];
      const expected = await oracle(timestamp, signature, body);
      const input = JSON.stringify({ timestamp, signature, body });
      assert.equal(await verdict(PUBLIC_KEY, timestamp, signature, body), expected, input);
      if (expected) seen.accepted += 1;
      else if (signature === honest) seen.late += 1;
      else seen.forged += 1;
    }
    assert.ok(seen.accepted > 0 && seen.late > 0 && seen.forged > 0, JSON.stringify(seen));
  });
});

describe("the application's own record", () => {
  it("is read only when it holds an id and a public key", () => {
    /** Whether every character is in an alphabet. */
    const only = (text: string, alphabet: string): boolean =>
      [...text].every((ch) => alphabet.includes(ch));
    const key = "0123456789abcdef".repeat(4);
    fuzz("application", ['"id":', '"verify_key":', `"${key}"`, "null", "A", "00"], (text) => {
      let expected: { id: string; key: string } | undefined;
      try {
        const json = JSON.parse(text) as Json;
        if (json !== null && typeof json === "object" && !Array.isArray(json)) {
          const id = Object.hasOwn(json, "id") ? json["id"] : undefined;
          const found = Object.hasOwn(json, "verify_key") ? json["verify_key"] : undefined;
          if (
            typeof id === "string" &&
            id.length > 16 &&
            id.length < 21 &&
            only(id, "0123456789") &&
            typeof found === "string" &&
            found.length === 64 &&
            only(found, "0123456789abcdef")
          )
            expected = { id, key: found };
        }
      } catch {
        expected = undefined;
      }
      assert.deepEqual(parseApplication(text), expected, text);
      return expected !== undefined;
    });
  });
});

describe("the bot's profile", () => {
  it("requires a matching bot identity and explicit empty slot or valid banner hash", () => {
    const own = "123456789012345678";
    fuzz("bot_profile", ['"banner":', '"id":', '"bot":', "true", "null", "false", "a_"], (text) => {
      let expected: "empty" | "present" | undefined;
      try {
        const json = JSON.parse(text) as Json;
        if (at(json, "id") === own && at(json, "bot") === true) {
          const hash = at(json, "banner");
          if (hash === null) expected = "empty";
          if (typeof hash === "string") {
            const digits = hash.startsWith("a_") ? hash.slice(2) : hash;
            if (digits.length === 32 && [...digits].every((c) => "0123456789abcdef".includes(c)))
              expected = "present";
          }
        }
      } catch {
        expected = undefined;
      }
      assert.equal(bannerState(text, own), expected, text);
      return expected !== undefined;
    });
  });
});
