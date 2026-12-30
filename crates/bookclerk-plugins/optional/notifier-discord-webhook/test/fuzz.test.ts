/**
 * Fuzzing for what the Discord notifier reads from outside, as the fuzzing
 * ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * - The pasted webhook link (`parseWebhookUrl`), corpus `fuzz/webhook_url/`.
 *   The oracle takes the WHATWG parser's parts and splits the path by hand.
 *   Whatever is accepted is posted to `discord.com` with the link's own id
 *   and token.
 * - A patron's address document (`parseAddress`), corpus `fuzz/address/`.
 *   The oracle is Node's JSON parser and the link oracle.
 * - Discord's answer (`readReply`), corpus `fuzz/reply/`. The oracle is a
 *   table of status codes and Node's JSON parser.
 * - The text of a message (`webhookBody`), corpus `fuzz/message/`. The
 *   oracle undoes the escapes and compares with the text's visible
 *   characters, and checks Discord's limits.
 *
 * Each seed is replayed, then seeded mutations are checked. `FUZZ_SEED` and
 * `FUZZ_ITERATIONS` pick another run; a failure prints the seed, iteration
 * and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import {
  DiscordFailure,
  MAX_DESCRIPTION_CHARS,
  MAX_EMBED_CHARS,
  MAX_FIELD_NAME_CHARS,
  MAX_FIELD_VALUE_CHARS,
  MAX_RETRY_AFTER_MS,
  MAX_TITLE_CHARS,
  MAX_URL_CHARS,
  parseAddress,
  parseWebhookUrl,
  readReply,
  webhookBody,
} from "../src/discord.ts";

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated inputs checked per corpus. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);

/**
 * Every seed of one corpus, by file name.
 *
 * @param dir - Corpus directory under `fuzz/`.
 * @returns File name and text, sorted by name.
 */
function corpus(dir: string): [string, string][] {
  const root = new URL(`../fuzz/${dir}/`, import.meta.url);
  return readdirSync(root)
    .sort()
    .map((name) => [name, readFileSync(new URL(name, root), "utf8")]);
}

/**
 * Seeds a small deterministic PRNG (mulberry32).
 *
 * @param seed - Any 32-bit integer.
 * @returns A generator of floats in [0, 1).
 */
function prng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Applies one random text edit: a splice of a fragment, a deletion, a
 * duplication or a character swap.
 *
 * @param text - The input.
 * @param fragments - Snippets worth splicing in.
 * @param rand - The PRNG.
 * @returns The edited text.
 */
function mutate(text: string, fragments: readonly string[], rand: () => number): string {
  const at = Math.floor(rand() * (text.length + 1));
  const span = Math.floor(rand() * 8);
  switch (Math.floor(rand() * 4)) {
    case 0:
      return (
        text.slice(0, at) +
        (fragments[Math.floor(rand() * fragments.length)] ?? "") +
        text.slice(at)
      );
    case 1:
      return text.slice(0, at) + text.slice(at + span);
    case 2:
      return text.slice(0, at) + text.slice(at, at + span).repeat(2) + text.slice(at + span);
    default:
      return (
        text.slice(0, at) + String.fromCharCode(Math.floor(rand() * 0x80)) + text.slice(at + 1)
      );
  }
}

/**
 * Whether text is a Discord id by the oracle's rules.
 *
 * @param text - The text.
 * @returns Whether it is 15 to 20 digits.
 */
function isId(text: string | undefined): text is string {
  return text !== undefined && text.length >= 15 && text.length <= 20 && !/[^0-9]/.test(text);
}

/**
 * The URL a link stands for by the oracle's rules.
 *
 * @param raw - The link as pasted.
 * @returns The URL to post to, or `null` when the link is refused.
 */
function oracleUrl(raw: string): string | null {
  const text = raw.trim();
  if (text.length > MAX_URL_CHARS || text.includes("#")) return null;
  const url = URL.parse(text);
  if (url === null) return null;
  const hosts = ["", "ptb.", "canary."].map((sub) => `https://${sub}discord.com`);
  if (![...hosts, "https://discordapp.com"].includes(url.origin)) return null;
  if (url.username || url.password) return null;
  const parts = url.pathname.split("/").slice(1);
  if (parts.at(-1) === "") parts.pop();
  if (parts.shift() !== "api") return null;
  if (/^v\d\d?$/.test(parts[0] ?? "")) parts.shift();
  const [hooks, id, token, ...rest] = parts;
  if (hooks !== "webhooks" || rest.length > 0 || !isId(id) || token === undefined) return null;
  if (token.length < 20 || token.length > 128 || /[^\w-]/.test(token)) return null;
  const query = [...url.searchParams];
  if (query.length > 1 || query.some(([key, value]) => key !== "thread_id" || !isId(value))) {
    return null;
  }
  const thread = query[0] === undefined ? "" : `&thread_id=${query[0][1]}`;
  return `https://discord.com/api/v10/webhooks/${id}/${token}?wait=true${thread}`;
}

/**
 * Checks `parseWebhookUrl` on one input against the oracle.
 *
 * @param input - A pasted link.
 */
function checkUrl(input: string): void {
  let got: string | null = null;
  try {
    got = parseWebhookUrl(input);
  } catch (err) {
    assert.ok(err instanceof DiscordFailure, `unexpected ${String(err)}`);
    assert.equal(err.code, "invalid_params");
    assert.ok(!err.message.includes("not-a-real"), "the error quotes the link");
  }
  assert.equal(got, oracleUrl(input));
}

/**
 * Checks `parseAddress` on one input against the oracle.
 *
 * @param input - An address document.
 */
function checkAddress(input: string): void {
  let link: unknown;
  try {
    const doc: unknown = JSON.parse(input);
    if (Object.prototype.toString.call(doc) === "[object Object]") {
      const entries = Object.entries(doc as object);
      if (entries.length === 1 && entries[0]?.[0] === "webhook_url") link = entries[0][1];
    }
  } catch {
    // Not JSON: refused.
  }
  const url = typeof link === "string" && input.length <= 4096 ? oracleUrl(link) : null;
  try {
    const got = parseAddress(input);
    assert.equal(got.url, url);
    // Storing it again changes nothing, and the label tells no token.
    assert.deepEqual(parseAddress(got.addressJson), got);
    assert.match(got.label, /^Discord webhook …[0-9]{4}$/);
  } catch (err) {
    if (!(err instanceof DiscordFailure)) throw err;
    assert.equal(url, null, "refused an address the oracle accepts");
    assert.equal(err.code, "invalid_params");
  }
}

/**
 * The error code the oracle expects for a status.
 *
 * @param status - HTTP status.
 * @returns The code, or `null` when the message was delivered.
 */
function oracleCode(status: number): string | null {
  if (Math.floor(status / 100) === 2) return null;
  if (Math.floor(status / 100) === 5) return "unavailable";
  const known: Record<number, string> = {
    401: "forbidden",
    403: "forbidden",
    404: "not_found",
    408: "unavailable",
    429: "rate_limited",
  };
  return known[status] ?? "invalid_params";
}

/**
 * Checks `readReply` on one input against the oracle.
 *
 * @param input - A reply document: status, header and body. Text that is
 *   not one becomes the body of a 429.
 */
function checkReply(input: string): void {
  let reply = { status: 429, retryAfter: null as string | null, body: input };
  try {
    const doc = JSON.parse(input) as Partial<typeof reply> | null;
    if (typeof doc?.status === "number" && typeof doc.body === "string") {
      const header = doc.retryAfter;
      reply = {
        status: doc.status,
        retryAfter: typeof header === "string" ? header : null,
        body: doc.body,
      };
    }
  } catch {
    // Kept as a body.
  }
  let body: { id?: unknown; channel_id?: unknown; retry_after?: unknown } = {};
  try {
    body = Object(JSON.parse(reply.body)) as typeof body;
  } catch {
    // No body to read.
  }
  const code = oracleCode(reply.status);
  try {
    const sent = readReply(reply);
    assert.equal(code, null);
    assert.equal(sent.state, "delivered");
    const known = (id: unknown) => typeof id === "string" && isId(id);
    assert.equal(sent.providerId, known(body.id) ? body.id : undefined);
    assert.equal(
      sent.place,
      known(body.channel_id) ? `discord:channel:${String(body.channel_id)}` : undefined,
    );
  } catch (err) {
    if (!(err instanceof DiscordFailure)) throw err;
    assert.equal(err.code, code);
    const waits: number[] = [];
    if (code === "rate_limited") {
      const header = (reply.retryAfter ?? "").trim();
      if (/^\d{1,10}(\.\d{1,6})?$/.test(header)) waits.push(Number.parseFloat(header));
      if (typeof body.retry_after === "number" && body.retry_after >= 0) {
        if (body.retry_after < Infinity) waits.push(body.retry_after);
      }
    }
    const longest = waits.sort((a, b) => b - a)[0];
    if (longest === undefined) {
      assert.equal(err.retryAfterMs, undefined);
    } else {
      assert.ok(err.retryAfterMs !== undefined);
      assert.ok(Number.isInteger(err.retryAfterMs));
      // Never sooner than asked, unless the cap cuts in.
      assert.ok(err.retryAfterMs >= Math.min(longest * 1000, MAX_RETRY_AFTER_MS));
      assert.ok(err.retryAfterMs <= Math.min(longest * 1000 + 1, MAX_RETRY_AFTER_MS));
    }
  }
}

/**
 * Checks one piece of an embed: its length, that every mark is escaped, and
 * that it says what the source says.
 *
 * @param got - The text in the embed.
 * @param source - The text it was made from.
 * @param max - Its limit.
 */
function checkText(got: string, source: string, max: number): void {
  assert.ok(got.length <= max, `${got.length} characters`);
  assert.doesNotMatch(got, /\p{Cs}/u, "a character was split");
  let shown = "";
  for (let i = 0; i < got.length; i++) {
    const char = got.charAt(i);
    if (char === "\\") {
      i += 1;
      assert.match(got.charAt(i), /^[\x21-\x7e]$/);
      shown += got.charAt(i);
    } else {
      assert.match(char, /[A-Za-z0-9\s]|[^\0-\x7f]/, "an unescaped mark");
      shown += char;
    }
  }
  assert.doesNotMatch(shown, /[\p{Cf}\u2028\u2029]|(?!\n)\p{Cc}/u);
  // Spacing aside, the text is the source's visible characters in order.
  const visible = (text: string) => text.replaceAll(/[\s\p{Cc}\p{Cf}\p{Cs}]/gu, "");
  const [a, b] = [visible(shown), visible(source)];
  if (a !== b) {
    assert.ok(a.endsWith("…") && b.startsWith(a.slice(0, -1)), "the text changed");
    // A cut only happens near the limit: one escaped pair and the ellipsis.
    assert.ok(source.length > max / 2, "cut without need");
  }
}

/**
 * Checks `webhookBody` with one text in every place a message has.
 *
 * @param input - Outside text.
 */
function checkMessage(input: string): void {
  const { embeds, allowed_mentions: mentions } = webhookBody({
    notificationId: "n",
    notificationType: "test",
    severity: "warning",
    title: input,
    text: input,
    fields: Array.from({ length: 30 }, () => ({ name: input, value: input })),
    alertAction: "none",
    sensitive: false,
  });
  assert.deepEqual(mentions, { parse: [] });
  const [embed] = embeds;
  assert.ok(embed.title !== "" && embed.description !== "");
  if (embed.title !== "Bookclerk") checkText(embed.title, input, MAX_TITLE_CHARS);
  checkText(embed.description ?? "", input, MAX_DESCRIPTION_CHARS);
  assert.ok(embed.fields.length <= 25);
  let total = embed.title.length + (embed.description ?? "").length;
  for (const { name, value } of embed.fields) {
    assert.ok(name !== "" && value !== "");
    checkText(name, input, MAX_FIELD_NAME_CHARS);
    checkText(value, input, MAX_FIELD_VALUE_CHARS);
    total += name.length + value.length;
  }
  assert.ok(total <= MAX_EMBED_CHARS, `${total} characters in all`);
}

/**
 * Replays a corpus, then checks seeded mutations of it.
 *
 * @param name - Corpus directory.
 * @param fragments - Snippets the mutator splices in.
 * @param check - The oracle check.
 */
function fuzz(name: string, fragments: readonly string[], check: (input: string) => void): void {
  const seeds = corpus(name);
  assert.ok(seeds.length > 0, `fuzz/${name}/ is empty`);
  for (const [file, text] of seeds) {
    try {
      check(text);
    } catch (err) {
      throw new Error(`fuzz/${name}/${file}: ${String(err)}`, { cause: err });
    }
  }
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    let input = seeds[Math.floor(rand() * seeds.length)]?.[1] ?? "";
    const edits = 1 + Math.floor(rand() * 3);
    for (let e = 0; e < edits; e++) input = mutate(input, fragments, rand);
    try {
      check(input);
    } catch (err) {
      throw new Error(
        `${name}: FUZZ_SEED=${SEED} iteration ${i} input ${JSON.stringify(input)}: ${String(err)}`,
        { cause: err },
      );
    }
  }
}

test("webhook links match the oracle", () => {
  fuzz(
    "webhook_url",
    ["/", "?", "&", "#", "@", ":", "..", "%2f", "v9/", "thread_id=", "0", "ptb.", "\\", " "],
    checkUrl,
  );
});

test("address documents match the oracle", () => {
  fuzz(
    "address",
    ['"', ",", "{", "}", "[", ":", "/", "?", "\\u0000", '"x":1', '"webhook_url":"",', " "],
    checkAddress,
  );
});

test("Discord's answers match the oracle", () => {
  fuzz(
    "reply",
    ['"', "{", "}", "0", "9", ".", "-", "e9", "null", "429", "404", "200", '\\"retry_after\\":3'],
    checkReply,
  );
});

test("messages keep their text and Discord's limits", () => {
  fuzz(
    "message",
    ["@everyone", "](https://", "\\", "`", "_", "\n", "\u202e", "\ud83d", "𝒳", "x".repeat(250)],
    checkMessage,
  );
});
