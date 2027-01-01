/**
 * Replay and mutate bot messages (`fuzz/frame/`), registration replies
 * (`fuzz/registered/`) and private controls (`fuzz/selection/`).
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.
 *
 * The JSON readers are checked against field tables and regular expressions.
 * Selection tokens come from Node's crypto API, independently of the guest.
 */

import assert from "node:assert/strict";
import { createCipheriv, hkdfSync } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { parseRegistered } from "../src/connection.ts";
import { MAX_FRAME, parseFrame } from "../src/frames.ts";
import { selections } from "../src/selections.ts";
import type { Store } from "../src/store.ts";
import { HASH as FIXTURE_SECRET, ID as DISCORD, NOW } from "./support.ts";

/** PRNG seed. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 20261226);

/** Mutations per target. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 20_000);

/** Any text. */
const TEXT = /^[^]*$/;
/** A code's hash. */
const HASH = /^[\w-]{43}$/;
/** A Discord id. */
const SNOWFLAKE = /^\d{1,20}$/;
/** A nonce or a request id. */
const ID = /^[\w-]{1,32}$/;

/** The fields each question must have. */
const QUESTIONS: Readonly<Record<string, Readonly<Record<string, RegExp>>>> = {
  search: { query: TEXT },
  detail: { workId: /^[\w-]{44,91}$/ },
  wish: { wishlistId: /^[\w-]{44,91}$/ },
  recommend: {},
  tastes: {},
  suits: {},
  link: { code: HASH, name: TEXT },
  pair: { code: HASH, guild: SNOWFLAKE },
};

/** The fields each message must have, a question's apart. */
const FRAMES: Readonly<Record<string, Readonly<Record<string, RegExp>>>> = {
  ask: { nonce: ID, user: SNOWFLAKE },
  unlinked: { user: SNOWFLAKE },
  unpaired: { guild: SNOWFLAKE },
  done: { id: ID },
  refused: { id: ID, reason: /^(code|not_paired|forbidden|later)$/ },
  late: { nonce: ID },
  unreadable: {},
};

/**
 * Reads the fields a table asks for.
 *
 * @param table - Fields by kind.
 * @param tag - The field that names the kind.
 * @param value - Parsed JSON.
 * @returns The named fields and no others, or `undefined`.
 */
function fields(
  table: typeof FRAMES,
  tag: string,
  value: unknown,
): Record<string, unknown> | undefined {
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const from = value as Record<string, unknown>;
  const kind = from[tag];
  if (typeof kind !== "string" || !Object.hasOwn(table, kind)) return undefined;
  const read: Record<string, unknown> = { [tag]: kind };
  for (const [name, rule] of Object.entries(table[kind] ?? {})) {
    const field = from[name];
    if (typeof field !== "string" || !rule.test(field)) return undefined;
    read[name] = field;
  }
  return read;
}

/**
 * Parses JSON.
 *
 * @param text - Any text.
 * @returns The value, or `undefined`.
 */
function json(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

/**
 * What a message is, by the tables.
 *
 * @param text - The message.
 * @returns The message, or `undefined`.
 */
function expectedFrame(text: string): unknown {
  if (text.length > MAX_FRAME) return undefined;
  const value = json(text);
  const frame = fields(FRAMES, "type", value);
  if (frame?.["type"] !== "ask") return frame;
  const from = (value as { question?: Record<string, unknown> }).question;
  const question = fields(QUESTIONS, "kind", from);
  if (question === undefined || from === undefined) return undefined;
  if (question["kind"] === "search" && Object.is(from["withAccess"], true)) {
    return { ...frame, question: { ...question, withAccess: true } };
  }
  if (question["kind"] === "suits") {
    const book = expectedBook(from["book"]);
    return book === undefined ? undefined : { ...frame, question: { ...question, book } };
  }
  if (question["kind"] === "tastes") {
    const books = Array.isArray(from["books"]) ? from["books"].map(expectedBook) : [];
    return books.length < 1 || books.length > 48 || books.includes(undefined)
      ? undefined
      : { ...frame, question: { ...question, books } };
  }
  return { ...frame, question };
}

/**
 * What a book the bot asks about is: a title, and texts it may have.
 *
 * @param value - Parsed JSON.
 * @returns The book, or `undefined`.
 */
function expectedBook(value: unknown): object | undefined {
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const names = "title authors series genres description asin isbn format".split(" ");
  const has = Object.entries(value as object).filter(([name]) => names.includes(name));
  const good = has.every(([, text]) => typeof text === "string");
  const book = Object.fromEntries(has) as { title?: string; format?: string };
  if (book.format !== undefined && !["audio", "ebook", "print"].includes(book.format))
    return undefined;
  return good && (book.title ?? "").length > 0 ? book : undefined;
}

/**
 * What a registration's reply says, by one regular expression.
 *
 * @param text - The reply.
 * @returns The library's id, or `undefined`.
 */
function expectedId(text: string): string | undefined {
  if (text.length > 1024) return undefined;
  const value = json(text);
  const id = value === null || value === undefined ? undefined : (value as { id?: unknown }).id;
  return typeof id === "string" ? /^[\w-]{22}$/.exec(id)?.[0] : undefined;
}

/**
 * Deterministic PRNG (mulberry32).
 *
 * @param seed - 32-bit seed.
 * @returns Uniform values in [0, 1).
 */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Values put in place of a field. */
const VALUES: readonly unknown[] = [
  null,
  0,
  true,
  false,
  "true",
  "",
  "a",
  "1",
  "__proto__",
  "h".repeat(43),
  "h".repeat(44),
  "L".repeat(22),
  "9".repeat(20),
  "9".repeat(21),
  "n1\n",
  "\ud800",
  [],
  {},
  ["1"],
  [{ title: "T" }],
  [{ title: "T", asin: 1 }],
  Array.from({ length: 49 }, () => ({ title: "T" })),
  { title: "T", authors: "A", other: "x" },
  "code",
  "later",
  ...Object.keys(FRAMES),
  ...Object.keys(QUESTIONS),
];

/** Field names, known and not. */
const NAMES =
  "type nonce user guild id reason question kind query withAccess code name toString books book title isbn wishlistId".split(
    " ",
  );

/**
 * Changes one field somewhere in a JSON value.
 *
 * @param rand - PRNG.
 * @param value - The value.
 * @returns The changed value.
 */
function mutateTree(rand: () => number, value: unknown): unknown {
  const pick = <T>(from: readonly T[]): T => from[Math.floor(rand() * from.length)] as T;
  if (typeof value !== "object" || value === null || Array.isArray(value)) return pick(VALUES);
  const copy = { ...(value as Record<string, unknown>) };
  const inner = Object.keys(copy).filter((key) => typeof copy[key] === "object");
  const key = inner.length > 0 && rand() < 0.5 ? pick(inner) : pick(NAMES);
  if (inner.includes(key)) copy[key] = mutateTree(rand, copy[key]);
  else if (rand() < 0.2) Reflect.deleteProperty(copy, key);
  else copy[key] = pick(VALUES);
  return copy;
}

/**
 * Changes one place in a text.
 *
 * @param rand - PRNG.
 * @param text - The text.
 * @returns The changed text.
 */
function mutateText(rand: () => number, text: string): string {
  const at = Math.floor(rand() * (text.length + 1));
  const gone = Math.floor(rand() * 4);
  const added = rand() < 0.5 ? String.fromCharCode(Math.floor(rand() * 0x180)) : "";
  return text.slice(0, at) + added + text.slice(at + gone);
}

/** The readers, each with its corpus and its rules. */
const TARGETS: readonly [string, (text: string) => unknown, (text: string) => unknown][] = [
  ["frame", parseFrame, expectedFrame],
  ["registered", parseRegistered, expectedId],
];

for (const [target, read, expected] of TARGETS) {
  const folder = new URL(`../fuzz/${target}/`, import.meta.url);
  const seeds = readdirSync(folder).map((name) => readFileSync(new URL(name, folder), "utf8"));

  test(`${target}: every seed reads by the rules, and some are taken`, () => {
    for (const seed of seeds) assert.deepEqual(read(seed), expected(seed), seed);
    assert.ok(seeds.some((seed) => read(seed) !== undefined));
    assert.ok(seeds.some((seed) => read(seed) === undefined));
  });

  test(`${target}: mutated seeds read by the rules`, () => {
    const rand = rng(SEED);
    let taken = 0;
    for (let i = 0; i < ITERATIONS; i++) {
      let text = seeds[Math.floor(rand() * seeds.length)] ?? "";
      const tree = json(text);
      if (tree !== undefined && rand() < 0.7) text = JSON.stringify(mutateTree(rand, tree));
      if (rand() < 0.4) text = mutateText(rand, text);
      const got = read(text);
      assert.deepEqual(got, expected(text), `seed ${String(SEED)}, round ${String(i)}: ${text}`);
      if (got !== undefined) taken++;
    }
    assert.ok(taken > ITERATIONS / 100, `only ${String(taken)} were taken`);
  });
}

test("a message or a reply that is too long is not read", () => {
  const long = JSON.stringify({
    type: "unreadable",
    id: "L".repeat(22),
    pad: "x".repeat(MAX_FRAME),
  });
  assert.equal(parseFrame(long), undefined);
  assert.equal(parseRegistered(long), undefined);
});

/** The independent uses of private controls. */
type Purpose = "book" | "shelf" | "wish";

/** A recorded token and its payload, including intentionally invalid bytes. */
type SelectionSeed = {
  /** Which control issued this fixture. */
  purpose: Purpose;
  /** Its unpadded base64url wire value. */
  token: string;
} & (
  | {
      /** Expiry relative to the fixed clock, in seconds. */
      seconds: number;
      /** The requested work ID, shelf fingerprint or wishlist edition. */
      id: string;
    }
  | {
      /** An arbitrary payload, including the expiry header. */
      hex: string;
    }
);

/** A synthetic registration, also used when constructing the corpus. */
const REGISTRATION = { library: "L".repeat(22), secret: FIXTURE_SECRET };

/** Include the final millisecond of the clock's second in expiry checks. */
const CLOCK = NOW + 999;

/** Keys for the different purposes, independently derived with Node's HKDF. */
const selectionKeys = {
  book: fixtureKey("book"),
  shelf: fixtureKey("shelf"),
  wish: fixtureKey("wish"),
};

/**
 * Derives the fixture key from public test values.
 *
 * @param purpose - Which control is being tested.
 * @returns A 256-bit test key.
 */
function fixtureKey(purpose: Purpose): ArrayBuffer {
  const info = JSON.stringify([`bookclerk-discord-${purpose}-v1`, DISCORD.user, "7"]);
  return hkdfSync("sha256", REGISTRATION.secret, REGISTRATION.library, info, 32);
}

/**
 * Constructs a token independently of the guest's seal and encoding helpers.
 *
 * @param purpose - Which reader can open it.
 * @param iv - Unique 12-byte nonce for these synthetic fixtures.
 * @param plain - Expiry and ID bytes, including malformed test inputs.
 * @returns The token as it would arrive from a control.
 */
function tokenFor(purpose: Purpose, iv: Buffer, plain: Buffer): string {
  const cipher = createCipheriv("aes-256-gcm", selectionKeys[purpose], iv);
  return Buffer.concat([iv, cipher.update(plain), cipher.final(), cipher.getAuthTag()]).toString(
    "base64url",
  );
}

/**
 * Reads a fixture's plaintext independently of the guest.
 *
 * @param seed - A recorded case.
 * @returns Its payload bytes.
 */
function payload(seed: SelectionSeed): Buffer {
  if ("hex" in seed) return Buffer.from(seed.hex, "hex");
  const header = Buffer.alloc(4);
  header.writeUInt32BE(NOW / 1000 + seed.seconds);
  return Buffer.concat([header, Buffer.from(seed.id)]);
}

/**
 * Checks the plaintext contract for an intact token in the right context.
 *
 * @param plain - Authenticated bytes.
 * @returns The ASCII identifier while its expiry is in range.
 */
function expectedSelection(plain: Buffer): string | undefined {
  if (plain.length < 5 || plain.length > 40) return undefined;
  const remaining = plain.readUInt32BE() - NOW / 1000;
  if (remaining < 1 || remaining > 900) return undefined;
  const alphabet = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-_";
  const id = plain.subarray(4).toString("latin1");
  return [...id].every((c) => alphabet.includes(c)) ? id : undefined;
}

/** Corpus directory for private controls. */
const controls = new URL("../fuzz/selection/", import.meta.url);
/** Stable replay order keeps the mutation sequence independent of the filesystem. */
const selectionSeeds = readdirSync(controls)
  .sort()
  .map((name) => JSON.parse(readFileSync(new URL(name, controls), "utf8")) as SelectionSeed);

/**
 * Creates readers for the registered fixture and each separate identity.
 *
 * @param purpose - The expected purpose of these controls.
 * @returns The intended reader and readers differing in just one field.
 */
async function readers(purpose: Purpose) {
  const open = async (user: string, patron: string, use: Purpose, registration = REGISTRATION) => {
    const store = { signIn: () => Promise.resolve(registration) } as Store;
    const reader = await selections(store, CLOCK, user, patron, use);
    assert.ok(reader);
    return reader.open;
  };
  const intended = await open(DISCORD.user, "7", purpose);
  const others = [
    await open("100000000000000002", "7", purpose),
    await open(DISCORD.user, "8", purpose),
    ...(await Promise.all(
      (["book", "shelf", "wish"] as const)
        .filter((other) => other !== purpose)
        .map((other) => open(DISCORD.user, "7", other)),
    )),
    await open(DISCORD.user, "7", purpose, { ...REGISTRATION, library: "M".repeat(22) }),
    await open(DISCORD.user, "7", purpose, { ...REGISTRATION, secret: "q".repeat(42) + "g" }),
  ];
  return { intended, others };
}

test("selection: replay authentic, truncated, altered and out-of-scope controls", async () => {
  const scopes = {
    book: await readers("book"),
    shelf: await readers("shelf"),
    wish: await readers("wish"),
  };
  const accepted = new Set<Purpose>();
  for (const seed of selectionSeeds) {
    const { token, purpose } = seed;
    const { intended, others } = scopes[purpose];
    const bytes = Buffer.from(token, "base64url");
    const plain = payload(seed);
    assert.equal(tokenFor(purpose, bytes.subarray(0, 12), plain), token);
    const expected = expectedSelection(plain);
    assert.equal(await intended(token), expected, token);
    if (expected === undefined) continue;
    accepted.add(purpose);
    for (const other of others) assert.equal(await other(token), undefined);
    for (let i = 0; i < bytes.length; i++) {
      const changed = Buffer.from(bytes);
      changed[i] = changed.readUInt8(i) ^ 1;
      assert.equal(await intended(changed.toString("base64url")), undefined);
      assert.equal(await intended(bytes.subarray(0, i).toString("base64url")), undefined);
    }
    assert.equal(await intended(token + "="), undefined);
    assert.equal(await intended(token + "\n"), undefined);
  }
  assert.deepEqual(accepted, new Set(["book", "shelf", "wish"]));
});

test("selection: seeded payload and wire mutations obey scope and expiry", async () => {
  const scopes = {
    book: await readers("book"),
    shelf: await readers("shelf"),
    wish: await readers("wish"),
  };
  const rand = rng(SEED);
  const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)] as T;
  let taken = 0;
  for (let i = 0; i < ITERATIONS; i++) {
    const seed = pick(selectionSeeds);
    let plain = payload(seed);
    if (rand() < 0.5 && plain.length >= 4) {
      plain.writeUInt32BE(NOW / 1000 + pick([-1, 0, 1, 2, 899, 900, 901]));
    } else if (rand() < 0.5) {
      plain = plain.subarray(0, Math.floor(rand() * plain.length));
    } else {
      plain[Math.floor(rand() * plain.length)] = Math.floor(rand() * 256);
    }
    // A separate nonce range for mutations keeps all examples reproducible.
    const iv = Buffer.alloc(12, 0xff);
    iv.writeUInt32BE(i, 8);
    const token = tokenFor(seed.purpose, iv, plain);
    const value = rand() < 0.35 ? mutateText(rand, token) : token;
    const { intended, others } = scopes[seed.purpose];
    const read = rand() < 0.25 ? pick(others) : intended;
    const expected = read === intended && value === token ? expectedSelection(plain) : undefined;
    const got = await read(value);
    assert.equal(got, expected, `seed ${String(SEED)}, round ${String(i)}: ${value}`);
    if (got !== undefined) taken++;
  }
  assert.ok(taken > ITERATIONS / 100, `only ${String(taken)} were taken`);
});
