// The `catalog` plugin's contributions against this Worker
// (docs/adr/global-catalog.md#fingerprint-intake).
//
// The plugin signs, offers and uploads with code of its own, so this test
// runs its hourly run against the Worker's real routes and database.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";

import {
  contribute,
  type RunResult,
  type StoredCopy,
  WALK_MS,
} from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/contribute.ts";
import * as plugin from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/intake.ts";
import { ORIGIN } from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
import {
  KEY_HEADER,
  REGISTRATION_WORK_BITS,
  registrationText,
  signedText,
  SIGNATURE_HEADER,
  TIME_HEADER,
} from "./contributor.ts";
import { MAX_OFFER_IDS, MAX_OFFERS } from "./fingerprint-offer.ts";
import { inboxKey } from "./intake.ts";
import { HASH_MICROS, MAX_PRINT_BODY, PRINT_ALGORITHM, printBytes } from "./prints.ts";
import { base64Url } from "./session.ts";
import { emptyIntake } from "./test-support/intake-db.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import { handle, KEYS_PATH, OFFER_PATH, PRINTS_PATH, type Deps, type Env } from "./worker.ts";

/** When the test starts, whole seconds. */
const NOW = 1_796_800_000;

/** The library's secret: the bytes 0 to 31. */
const SEED = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

/**
 * The nonce that proves SEED's key's work at NOW. Finding one takes a
 * minute, so it is written down.
 */
const NONCE = 9_715_418;

/** Objects of the bucket. */
let objects: Map<string, Uint8Array>;

/** The Worker's bindings. */
let env: Env;

/** The clock, milliseconds. */
let clock: number;

/**
 * Sends the plugin's request to the Worker.
 *
 * @param url - Its address.
 * @param init - The request.
 * @returns The Worker's answer.
 */
function send(url: string, init: RequestInit): Promise<Response> {
  const deps = {
    bucket: memoryBucket(objects),
    readBlock: () => assert.fail("no route here reads a block"),
    readRange: () => assert.fail("no route here reads a range"),
    now: () => Math.floor(clock / 1000),
  } satisfies Deps;
  return handle(new Request(url, init), env, deps);
}

/**
 * Waits without taking time.
 *
 * @param ms - How long.
 */
async function sleep(ms: number): Promise<void> {
  clock += ms;
}

/**
 * A fingerprint a library stores.
 *
 * @param seed - Which one.
 * @returns Its bytes and how the library lists it.
 */
async function print(
  seed: number,
): Promise<{ bytes: Uint8Array<ArrayBuffer>; file: StoredCopy["files"][number] }> {
  const hashes = Uint32Array.from({ length: 2000 }, (_, i) => Math.imul(seed + i, 0x9e3779b1));
  const bytes = printBytes(hashes);
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return {
    bytes,
    file: {
      algorithm: PRINT_ALGORITHM,
      digest: [...digest].map((byte) => byte.toString(16).padStart(2, "0")).join(""),
      hashes: hashes.length,
      durationMs: Math.round((hashes.length * HASH_MICROS) / 1000),
    },
  };
}

beforeEach(async () => {
  objects = new Map();
  clock = NOW * 1000;
  const limiter = { limit: () => Promise.resolve({ success: true }) };
  env = {
    TOKEN_SECRET: "c".repeat(40),
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
    B2_BUCKET: "unused",
    B2_KEY_ID: "unused",
    B2_APPLICATION_KEY: "unused",
    INTAKE: await emptyIntake(),
  };
});

describe("the catalog plugin's contributions", () => {
  it("share the Worker's constants and signed texts", () => {
    assert.deepEqual(plugin.INTAKE_PATHS, {
      keys: KEYS_PATH,
      offer: OFFER_PATH,
      prints: PRINTS_PATH,
    });
    assert.equal(plugin.REGISTRATION_WORK_BITS, REGISTRATION_WORK_BITS);
    assert.equal(plugin.MAX_OFFERS, MAX_OFFERS);
    assert.equal(plugin.MAX_OFFER_IDS, MAX_OFFER_IDS);
    assert.equal(plugin.MAX_PRINT_BYTES, MAX_PRINT_BODY);
    assert.deepEqual(
      [KEY_HEADER, TIME_HEADER, SIGNATURE_HEADER],
      ["x-catalog-key", "x-catalog-at", "x-catalog-signature"],
    );
    const digest = Uint8Array.from({ length: 32 }, (_, i) => i);
    assert.equal(
      plugin.registrationText("u", "k", 5, 7),
      registrationText("u", { key: "k", at: 5, nonce: 7 }),
    );
    assert.equal(
      plugin.signedText("u", "k", 5, digest),
      signedText("u", { key: "k", at: 5 }, digest),
    );
  });

  it("are registered, offered and uploaded once, then only counted", async () => {
    const signer = await plugin.signerOf(SEED);
    const stored = await Promise.all([print(1), print(2), print(3)]);
    const copies: StoredCopy[] = [
      {
        store: "libro",
        identifiers: [
          { scheme: "isbn", value: "9780593135204" },
          { scheme: "asin", value: "B08G9PRS1K" },
          { scheme: "openLibraryEdition", value: "OL32091245M" },
        ],
        files: stored.slice(0, 2).map(({ file }) => file),
      },
      {
        identifiers: [{ scheme: "isbn", value: "9781603935470" }],
        files: stored.slice(2).map(({ file }) => file),
      },
    ];
    const run = async (notes: Map<string, string>): Promise<RunResult> =>
      contribute({
        intake: new plugin.Intake({ fetch: send, signer, now: () => clock, sleep }),
        key: signer.key,
        prints: {
          list: async () => ({ copies }),
          get: async ({ digest, offset }) => {
            const whole = stored.find(({ file }) => file.digest === digest)?.bytes;
            assert.ok(whole !== undefined);
            return { bytes: whole.slice(offset, offset + 5000), size: whole.length };
          },
        },
        notes: {
          get: async (key) => notes.get(key) ?? null,
          put: async (key, value) => void notes.set(key, value),
        },
        now: () => clock,
        sleep,
        stopped: () => false,
      });

    const url = `${ORIGIN}${KEYS_PATH}`;
    const text = new TextEncoder().encode(plugin.registrationText(url, signer.key, NOW, NONCE));
    const register = async (nonce: number): Promise<Response> =>
      send(url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          v: 1,
          key: signer.key,
          at: NOW,
          nonce,
          sig: await signer.sign(text),
        }),
      });
    await assert.rejects(
      new plugin.Intake({ fetch: send, signer, now: () => clock, sleep }).offer([]),
      (err) => err instanceof plugin.IntakeFailure && err.reason === "unregistered",
    );
    assert.equal((await register(NONCE + 1)).status, 403);
    assert.equal((await register(NONCE)).status, 200);

    const notes = new Map<string, string>();
    assert.deepEqual(await run(notes), { end: "walked", offered: 2, uploaded: 2 });
    for (const { bytes } of stored.slice(0, 2)) {
      const digest = base64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
      assert.deepEqual(objects.get(inboxKey(digest)), bytes);
    }
    assert.equal(objects.size, 2, "the upload without a store stays home");

    clock += WALK_MS;
    assert.deepEqual(await run(notes), { end: "walked", offered: 0, uploaded: 0 });
    // A library that lost its notes offers again and is told `counted`.
    clock += WALK_MS;
    assert.deepEqual(await run(new Map()), { end: "walked", offered: 2, uploaded: 0 });
  });

  it("wait while the Worker takes none", async () => {
    env = { ...env, INTAKE: undefined } as unknown as Env;
    const intake = new plugin.Intake({
      fetch: send,
      signer: await plugin.signerOf(SEED),
      now: () => clock,
      sleep,
    });
    await assert.rejects(
      intake.offer([]),
      (err) => err instanceof plugin.IntakeFailure && err.reason === "closed",
    );
  });
});
