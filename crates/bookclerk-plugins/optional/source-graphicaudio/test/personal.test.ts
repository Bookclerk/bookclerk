/**
 * The listening position, both ways, against a fake Access App API: reads
 * by product and by batch, writes, a sign-in without a device token, and
 * the outcomes the host gets.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import type {
  PersonalFields,
  PersonalStateChange,
  ReadPersonalStateParams,
  WritePersonalStateParams,
} from "@bookclerk/plugin-sdk/workerd";

import { ACCESS, installFake, type FakeStore, type Seen } from "./fake-ga.ts";

const personal = await import("../src/personal.ts");
const {
  entryFor,
  outcomeMessage,
  parseBookmark,
  readPersonalState,
  runtimeMs,
  writePersonalState,
} = personal;
const { BOOKMARK_PATH, PRODUCTS_PATH } = await import("../src/client.ts");
const { Storefront } = await import("../src/index.ts");

/** The fake of the running test. */
let fake: FakeStore | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** Settings pointing at the fake. */
const CONFIG = { base_url: ACCESS };

/** Every field. */
const ALL: PersonalFields = {
  position: true,
  finished: true,
  ratings: true,
  review: true,
  readingStatus: false,
  readingDates: false,
};

/** Only the position. */
const POSITION: PersonalFields = {
  position: true,
  finished: false,
  ratings: false,
  review: false,
  readingStatus: false,
  readingDates: false,
};

/**
 * A credential, as the host sends it.
 *
 * @param token - The device token (`""` for a web sign-in).
 * @returns The credential.
 */
function credential(token = "dev-tok"): {
  accountId: string;
  credentials: Uint8Array;
  refreshKeptElsewhere: boolean;
} {
  return {
    accountId: "a@ex.com",
    credentials: new TextEncoder().encode(
      JSON.stringify({ token, client_id: "c", email: "a@ex.com", marketplace: "us" }),
    ),
    refreshKeptElsewhere: false,
  };
}

/**
 * Read params.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function readParams(over: Partial<ReadPersonalStateParams> = {}): ReadPersonalStateParams {
  return {
    accountId: "a@ex.com",
    credential: credential(),
    productIds: [],
    syncToken: "",
    cursor: "",
    titles: [],
    fields: ALL,
    ...over,
  };
}

/**
 * Write params.
 *
 * @param changes - The changes.
 * @param token - The device token.
 * @returns The params.
 */
function writeParams(changes: PersonalStateChange[], token?: string): WritePersonalStateParams {
  return { accountId: "a@ex.com", credential: credential(token), changes };
}

/**
 * A position change.
 *
 * @param productId - The product.
 * @param positionMs - The position.
 * @returns The change.
 */
function moveTo(productId: string, positionMs: number): PersonalStateChange {
  return {
    entry: { productId, finished: "unknown", readingStatus: "none", positionMs },
    fields: POSITION,
  };
}

/** The owned products, a sample, and a product with no running time. */
const PRODUCTS = [
  { Id: 1, Type: "owned", ProductName: "Volume 1", "Running Time": "10 hrs 30 mins" },
  { Id: "2", Type: "owned", ProductName: "Volume 2" },
  { Id: "3", Type: "Sample", ProductName: "Free Sample", "Running Time": "1 hrs" },
];

/**
 * A fake that lists {@link PRODUCTS} and keeps bookmarks.
 *
 * @param marks - Bookmark answers by product id (`undefined` answers 404).
 * @returns The fake.
 */
function access(marks: Record<string, unknown>): FakeStore {
  return installFake((seen: Seen) => {
    if (seen.path.endsWith(PRODUCTS_PATH)) return PRODUCTS;
    if (seen.path.endsWith(BOOKMARK_PATH)) {
      const id = seen.query.get("product") ?? "";
      if (seen.method === "PUT") {
        return id in marks ? { bookmark: Number(seen.query.get("value")) } : undefined;
      }
      return marks[id];
    }
    return undefined;
  });
}

test("the readers take a bookmark in milliseconds and its time in seconds", () => {
  assert.equal(parseBookmark(undefined), undefined);
  assert.deepEqual(parseBookmark({ bookmark: 90_000, timestamp: 1_765_000_000 }), {
    positionMs: 90_000,
    atMs: 1_765_000_000_000,
  });
  assert.deepEqual(parseBookmark({ bookmark: 5, timestamp: "x" }), { positionMs: 5, atMs: 0 });
  assert.deepEqual(parseBookmark({ bookmark: 5, timestamp: 1e15 }), { positionMs: 5, atMs: 0 });
  assert.deepEqual(parseBookmark({ bookmark: "300000", timestamp: "1797477249" }), {
    positionMs: 300_000,
    atMs: 1_797_477_249_000,
  });
  assert.equal(parseBookmark({ bookmark: null, timestamp: null }), undefined);
  assert.equal(parseBookmark({ bookmark: "-5" }), undefined);
  assert.equal(parseBookmark({ bookmark: "1.5" }), undefined);
  assert.equal(parseBookmark({ bookmark: "99999999999999999" }), undefined);
  assert.equal(parseBookmark({ bookmark: -1 }), undefined);
  assert.equal(parseBookmark({ bookmark: 1.5 }), undefined);
  assert.equal(parseBookmark({ bookmark: 4e12 }), undefined);
  assert.equal(parseBookmark({}), undefined);
  assert.throws(() => parseBookmark([]), PluginError);
  assert.equal(runtimeMs(undefined), undefined);
  assert.equal(runtimeMs({ id: "1", runningTime: "0 mins" }), undefined);
  assert.equal(runtimeMs({ id: "1", runningTime: "2 hrs" }), 7_200_000);
  // Without its seconds, this one would be 2 percent off the recording.
  assert.equal(runtimeMs({ id: "1", runningTime: "0:45:59" }), 2_759_000);
  assert.deepEqual(entryFor("1", { positionMs: 0, atMs: 0 }, undefined, POSITION), {
    productId: "1",
    finished: "unknown",
    readingStatus: "none",
  });
  assert.deepEqual(entryFor("1", { positionMs: 0, atMs: 5 }, undefined, POSITION), {
    productId: "1",
    finished: "unknown",
    readingStatus: "none",
    positionMs: 0,
    positionChangedAtUnixMs: 5,
  });
  assert.deepEqual(
    entryFor("1", { positionMs: 9, atMs: 5 }, undefined, { ...POSITION, position: false }),
    {
      productId: "1",
      finished: "unknown",
      readingStatus: "none",
    },
  );
  assert.equal(outcomeMessage(" a\nb "), "a b");
  assert.equal(new TextEncoder().encode(outcomeMessage("é".repeat(600))).length, 1024);
});

test("a read by id maps owned products' bookmarks and runtimes", async () => {
  fake = access({
    "1": { bookmark: 90_000, timestamp: 1_765_000_000 },
    "2": { bookmark: 0, timestamp: 1_765_000_000 },
  });
  const out = await readPersonalState(
    CONFIG,
    readParams({ productIds: ["1", "2", "3", "9", "1"] }),
  );
  assert.deepEqual(out, {
    entries: [
      {
        productId: "1",
        finished: "unknown",
        readingStatus: "none",
        runtimeMs: 630 * 60_000,
        positionMs: 90_000,
        positionChangedAtUnixMs: 1_765_000_000_000,
      },
      {
        productId: "2",
        finished: "unknown",
        readingStatus: "none",
        positionMs: 0,
        positionChangedAtUnixMs: 1_765_000_000_000,
      },
    ],
    nextCursor: "",
    syncToken: "",
  });
  const auth = fake.seen.find((s) => s.path.endsWith(BOOKMARK_PATH))?.headers["authorization"];
  assert.equal(auth, "dev-tok");
});

test("a product whose bookmark does not read is left out", async () => {
  fake = access({ "1": { bookmark: "soon" }, "2": { bookmark: null } });
  const out = await readPersonalState(CONFIG, readParams({ productIds: ["1", "2"] }));
  assert.deepEqual(
    out.entries.map((e) => e.productId),
    ["2"],
  );
});

test("a full read walks the owned products a batch at a time", async () => {
  const many = Array.from({ length: 60 }, (_, i) => ({ Id: String(i + 1), Type: "owned" }));
  fake = installFake((seen) => {
    if (seen.path.endsWith(PRODUCTS_PATH)) return many;
    return { bookmark: 1000, timestamp: 1 };
  });
  const first = await readPersonalState(CONFIG, readParams());
  assert.equal(first.entries.length, 50);
  assert.equal(first.nextCursor, "50");
  const second = await readPersonalState(CONFIG, readParams({ cursor: "50" }));
  assert.deepEqual(
    second.entries.map((e) => e.productId),
    ["51", "52", "53", "54", "55", "56", "57", "58", "59", "60"],
  );
  assert.equal(second.nextCursor, "");
  await assert.rejects(readPersonalState(CONFIG, readParams({ cursor: "x" })), {
    code: "invalid_cursor",
  });
});

test("without a device token or the position asked, a read finds nothing", async () => {
  fake = access({});
  assert.deepEqual(await readPersonalState(CONFIG, readParams({ credential: credential("") })), {
    entries: [],
    nextCursor: "",
    syncToken: "",
  });
  assert.deepEqual(
    (
      await readPersonalState(
        CONFIG,
        readParams({ fields: { ...POSITION, position: false, finished: true } }),
      )
    ).entries,
    [],
  );
  assert.equal(fake.seen.length, 0);
  await assert.rejects(readPersonalState(CONFIG, readParams({ accountId: "other" })), {
    code: "unauthorized",
  });
});

test("a refused token or a rate limit stops a read", async () => {
  fake = installFake((seen) =>
    seen.path.endsWith(PRODUCTS_PATH) ? PRODUCTS : new Response("no", { status: 401 }),
  );
  await assert.rejects(readPersonalState(CONFIG, readParams({ productIds: ["1"] })), {
    code: "unauthorized",
  });
  fake.restore();
  fake = installFake((seen) =>
    seen.path.endsWith(PRODUCTS_PATH) ? PRODUCTS : new Response("slow", { status: 429 }),
  );
  await assert.rejects(readPersonalState(CONFIG, readParams({ productIds: ["1"] })), {
    code: "rate_limited",
  });
});

test("a write puts the bookmark in milliseconds", async () => {
  fake = access({ "1": { bookmark: 0 }, "2": { bookmark: 0 } });
  const out = await writePersonalState(
    CONFIG,
    writeParams([
      moveTo("1", 120_000.7),
      {
        entry: { productId: "2", finished: "finished", readingStatus: "none" },
        fields: { ...POSITION, finished: true },
      },
      moveTo("1", 5),
    ]),
  );
  assert.deepEqual(out.outcomes, [
    { productId: "1", status: "applied" },
    { productId: "2", status: "applied" },
  ]);
  const puts = fake.seen.filter((s) => s.method === "PUT");
  assert.equal(puts.length, 1);
  assert.equal(puts[0]?.query.get("product"), "1");
  assert.equal(puts[0]?.query.get("value"), "120000");
  assert.equal(puts[0]?.headers["authorization"], "dev-tok");
});

test("a position past 1,000 hours is refused, not cut", async () => {
  fake = access({ "1": { bookmark: 0 } });
  const out = await writePersonalState(
    CONFIG,
    writeParams([moveTo("1", 1000 * 60 * 60 * 1000 + 1)], "dev-tok"),
  );
  assert.deepEqual(out.outcomes, [
    {
      productId: "1",
      status: "refused",
      code: "invalid_params",
      message: "the position is past what GraphicAudio can hold",
    },
  ]);
  assert.equal(fake.seen.filter((s) => s.method === "PUT").length, 0);
});

test("a restart, which arrives without a position, puts a bookmark of zero", async () => {
  fake = access({ "1": { bookmark: 90_000 } });
  const out = await writePersonalState(
    CONFIG,
    writeParams([
      {
        entry: {
          productId: "1",
          finished: "unknown",
          readingStatus: "none",
          positionChangedAtUnixMs: 5,
        },
        fields: POSITION,
      },
    ]),
  );
  assert.deepEqual(out.outcomes, [{ productId: "1", status: "applied" }]);
  const puts = fake.seen.filter((s) => s.method === "PUT");
  assert.equal(puts[0]?.query.get("value"), "0");
});

test("write outcomes: no device token, unowned and missing products, failures", async () => {
  fake = access({});
  const web = await writePersonalState(CONFIG, writeParams([moveTo("1", 5)], ""));
  assert.deepEqual(
    web.outcomes.map((o) => [o.productId, o.status, o.code]),
    [["1", "refused", "unsupported"]],
  );
  assert.equal(fake.seen.length, 0);

  const out = await writePersonalState(
    CONFIG,
    writeParams([moveTo("1", 5), moveTo("3", 5), moveTo("9", 5)]),
  );
  assert.deepEqual(
    out.outcomes.map((o) => [o.productId, o.status, o.code]),
    [
      ["1", "refused", "not_found"],
      ["3", "refused", "not_found"],
      ["9", "refused", "not_found"],
    ],
  );

  fake.restore();
  fake = installFake((seen) =>
    seen.path.endsWith(PRODUCTS_PATH) ? PRODUCTS : new Response("down", { status: 503 }),
  );
  const failed = await writePersonalState(CONFIG, writeParams([moveTo("1", 5)]));
  assert.deepEqual(
    failed.outcomes.map((o) => [o.productId, o.status, o.code]),
    [["1", "failed", "unavailable"]],
  );
  assert.ok((failed.outcomes[0]?.message ?? "").includes("503"));

  fake.restore();
  fake = installFake((seen) =>
    seen.path.endsWith(PRODUCTS_PATH) ? PRODUCTS : new Response("", { status: 200 }),
  );
  const empty = await writePersonalState(CONFIG, writeParams([moveTo("1", 5)]));
  assert.deepEqual(empty.outcomes, [{ productId: "1", status: "applied" }]);
});

test("a rate limit or refused token during a write stops the call", async () => {
  fake = installFake((seen) =>
    seen.path.endsWith(PRODUCTS_PATH) ? PRODUCTS : new Response("slow", { status: 429 }),
  );
  await assert.rejects(writePersonalState(CONFIG, writeParams([moveTo("1", 5)])), {
    code: "rate_limited",
  });
  fake.restore();
  fake = installFake((seen) =>
    seen.path.endsWith(PRODUCTS_PATH) ? PRODUCTS : new Response("no", { status: 401 }),
  );
  await assert.rejects(writePersonalState(CONFIG, writeParams([moveTo("1", 5)])), {
    code: "unauthorized",
  });
});

test("a stop after a saved change keeps the saved outcome and says why it stopped", async () => {
  for (const [status, code] of [
    [429, "rate_limited"],
    [401, "unauthorized"],
  ] as const) {
    fake = installFake((seen) => {
      if (seen.path.endsWith(PRODUCTS_PATH)) return PRODUCTS;
      if (seen.method !== "PUT") return { bookmark: 0 };
      return seen.query.get("product") === "1" ? { bookmark: 5 } : new Response("stop", { status });
    });
    const out = await writePersonalState(CONFIG, writeParams([moveTo("1", 5), moveTo("2", 5)]));
    assert.deepEqual(
      out.outcomes.map((o) => [o.productId, o.status, o.code]),
      [["1", "applied", undefined]],
    );
    assert.equal(out.stopCode, code);
    assert.equal(out.stopRetryAfterMs, undefined, "no Retry-After was sent");
    fake.restore();
  }
});

test("the storefront hands personal-state calls to the configured API", async () => {
  fake = access({ "1": { bookmark: 7, timestamp: 2 } });
  const store = new Storefront({} as never, { CONFIG } as never);
  const read = await store.readPersonalState(readParams({ productIds: ["1"] }));
  assert.equal(read.entries[0]?.positionMs, 7);
  const write = await store.writePersonalState(writeParams([moveTo("1", 9)]));
  assert.deepEqual(write.outcomes, [{ productId: "1", status: "applied" }]);
  assert.ok(fake.seen.every((s) => s.url.startsWith(ACCESS)));
});
