/**
 * The account holder's own state on a fake Chirp: reads by id and by
 * library page, and each kind of write with its outcome.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import type {
  PersonalFields,
  PersonalStateChange,
  PersonalStateEntry,
  ReadPersonalStateParams,
  WritePersonalStateParams,
} from "@bookclerk/plugin-sdk/workerd";

import { GRAPHQL_URL, installFake, json, type FakeChirp, type Seen } from "./fake-chirp.ts";

const P = await import("../src/personal.ts");
const main = await import("../src/index.ts");

/** The fake of the running test. */
let fake: FakeChirp | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** Every field. */
const ALL: PersonalFields = {
  position: true,
  finished: true,
  ratings: true,
  review: true,
  readingStatus: false,
  readingDates: false,
};

/** No field. */
const NONE: PersonalFields = {
  position: false,
  finished: false,
  ratings: false,
  review: false,
  readingStatus: false,
  readingDates: false,
};

/** The host's credential for account `9`. */
const CREDENTIAL = {
  accountId: "9",
  credentials: new TextEncoder().encode(
    JSON.stringify({ access_token: "tok", email: "a@ex.com", marketplace: "us" }),
  ),
  refreshKeptElsewhere: false,
};

/**
 * Read params.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function readParams(over: Partial<ReadPersonalStateParams> = {}): ReadPersonalStateParams {
  return {
    accountId: "9",
    credential: CREDENTIAL,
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
 * @returns The params.
 */
function writeParams(changes: PersonalStateChange[]): WritePersonalStateParams {
  return { accountId: "9", credential: CREDENTIAL, changes };
}

/** A `UserAudiobook` with every field set. */
const FULL_UA = {
  id: "ua-1",
  currentOverallOffsetMs: 125_000,
  currentOverallOffsetMsRecordedAt: "2026-12-01T10:00:00Z",
  finishedAt: null,
  userReview: { rating: 4, review: " Loved it.\u0000 ", createdAt: "2026-11-30T09:00:00Z" },
};

/**
 * Answers the personal-state query from a table of titles.
 *
 * @param titles - `UserAudiobook` by product id; a missing id answers `null`.
 * @param duration - The runtime every title reports.
 * @returns The handler's answer.
 */
function personalAnswer(
  titles: Record<string, unknown>,
  duration = 3_600_000,
): (seen: Seen) => unknown {
  return (seen) => {
    const data: Record<string, unknown> = {};
    for (const [key, id] of Object.entries(seen.variables)) {
      const ua = titles[String(id)];
      data[key.replace("id", "a")] =
        ua === undefined
          ? null
          : { id: String(id), durationMs: duration, currentUserUserAudiobook: ua };
    }
    return { data };
  };
}

test("a read by id maps position, finished, rating and review", async () => {
  fake = installFake(personalAnswer({ "100": FULL_UA, "200": null }));
  const result = await P.readPersonalState(
    GRAPHQL_URL,
    readParams({ productIds: ["100", "200", "300", "100"] }),
  );
  assert.deepEqual(result, {
    entries: [
      {
        productId: "100",
        positionMs: 125_000,
        positionChangedAtUnixMs: Date.parse("2026-12-01T10:00:00Z"),
        runtimeMs: 3_600_000,
        finished: "unfinished",
        readingStatus: "none",
        ratingSteps: 4,
        ratingsChangedAtUnixMs: Date.parse("2026-11-30T09:00:00Z"),
        reviewText: "Loved it.",
        reviewChangedAtUnixMs: Date.parse("2026-11-30T09:00:00Z"),
      },
    ],
    nextCursor: "",
    syncToken: "",
  });
  assert.deepEqual(fake.operations(), ["BookclerkPersonalState"]);
  assert.deepEqual(fake.seen[0]?.variables, { id0: "100", id1: "200", id2: "300" });
  assert.equal(fake.seen[0]?.headers["authorization"], "Bearer tok");
});

test("a read answers only the fields the host asked for", async () => {
  fake = installFake(personalAnswer({ "100": { ...FULL_UA, finishedAt: "2026-12-02T00:00:00Z" } }));
  const result = await P.readPersonalState(
    GRAPHQL_URL,
    readParams({ productIds: ["100"], fields: { ...NONE, finished: true } }),
  );
  assert.deepEqual(result.entries, [
    {
      productId: "100",
      finished: "finished",
      readingStatus: "none",
      finishedChangedAtUnixMs: Date.parse("2026-12-02T00:00:00Z"),
    },
  ]);
});

test("a read where Chirp knows none of the titles answers no entries", async () => {
  fake = installFake(() =>
    json({ errors: [{ message: "Audiobook not found" }], data: { a0: null } }),
  );
  const result = await P.readPersonalState(GRAPHQL_URL, readParams({ productIds: ["1"] }));
  assert.deepEqual(result.entries, []);
});

test("a refused token stops the read as unauthorized", async () => {
  fake = installFake(() => json({ errors: [{ code: "unauthorized" }] }));
  await assert.rejects(
    P.readPersonalState(GRAPHQL_URL, readParams({ productIds: ["1"] })),
    (err: unknown) => err instanceof PluginError && err.code === "unauthorized",
  );
});

test("a read for another account's credential is refused", async () => {
  await assert.rejects(
    P.readPersonalState(GRAPHQL_URL, readParams({ accountId: "8", productIds: ["1"] })),
    (err: unknown) => err instanceof PluginError && err.code === "unauthorized",
  );
});

test("a full read pages the library a batch at a time", async () => {
  const row = (id: string): unknown => ({ ...FULL_UA, audiobook: { id, durationMs: 1000 } });
  fake = installFake((seen) => {
    const page = Number(seen.variables["page"]);
    const rows =
      page === 1 ? Array.from({ length: 50 }, (_, i) => row(String(i + 1))) : [row("51")];
    return { data: { currentUserAudiobooks: rows } };
  });
  const first = await P.readPersonalState(GRAPHQL_URL, readParams());
  assert.equal(first.entries.length, 50);
  assert.equal(first.nextCursor, "2");
  assert.equal(fake.seen[0]?.variables["pageSize"], 50);
  const second = await P.readPersonalState(GRAPHQL_URL, readParams({ cursor: "2" }));
  assert.deepEqual(
    second.entries.map((e) => e.productId),
    ["51"],
  );
  assert.equal(second.nextCursor, "");
  await assert.rejects(
    P.readPersonalState(GRAPHQL_URL, readParams({ cursor: "1" })),
    (err: unknown) => err instanceof PluginError && err.code === "invalid_cursor",
  );
});

test("the readers skip what Chirp sent in another shape", () => {
  assert.equal(P.readUserAudiobook("1", 10, null), undefined);
  assert.equal(P.readUserAudiobook("1", 10, { id: "" }), undefined);
  assert.equal(P.readUserAudiobook("1", 10, { id: "u", currentOverallOffsetMs: -1 }), undefined);
  assert.equal(P.readUserAudiobook("1", 10, { id: "u", finishedAt: 5 }), undefined);
  assert.equal(P.readUserAudiobook("1", 10, { id: "u", userReview: [] }), undefined);
  assert.equal(P.readUserAudiobook("1", 10, { id: "u", userReview: { rating: 1.5 } }), undefined);
  assert.equal(P.readUserAudiobook("1", 10, { id: "u", userReview: { review: 3 } }), undefined);
  // A rating outside 1 to 5 is not one the host can hold.
  assert.deepEqual(
    P.readUserAudiobook("1", 10, { id: 7, userReview: { rating: 9, review: null } })?.entry,
    { productId: "1", finished: "unfinished", readingStatus: "none", runtimeMs: 10 },
  );
  // No rating at all is reported as seen unrated at the oldest time, so a
  // rating cleared on Chirp clears Bookclerk's; a rated title carries its own.
  for (const ua of [
    { id: "u" },
    { id: "u", userReview: null },
    { id: "u", userReview: { review: "x" } },
  ]) {
    const entry = P.readUserAudiobook("1", 10, ua)?.entry;
    assert.equal(entry?.ratingSteps, undefined);
    assert.equal(entry?.ratingsChangedAtUnixMs, 1);
  }
  // A position of 0 with no time is no report; with a time it is a restart.
  assert.equal(
    P.readUserAudiobook("1", 10, { id: "u", currentOverallOffsetMs: 0 })?.entry.positionMs,
    undefined,
  );
  assert.equal(
    P.readUserAudiobook("1", 10, {
      id: "u",
      currentOverallOffsetMs: 0,
      currentOverallOffsetMsRecordedAt: "2026-01-01T00:00:00Z",
    })?.entry.positionMs,
    0,
  );
  assert.throws(() => P.parsePersonalAnswer({ errors: [] }, ["1"]), PluginError);
  assert.throws(() => P.parseLibraryPersonalPage({ data: {} }), PluginError);
  assert.deepEqual(
    P.parseLibraryPersonalPage({
      data: {
        currentUserAudiobooks: [
          { ...FULL_UA, audiobook: { id: "1" } },
          { ...FULL_UA, audiobook: { id: "1" } },
          { ...FULL_UA, audiobook: { id: "" } },
          { ...FULL_UA, audiobook: null },
        ],
      },
    }).states.map((s) => s.entry.productId),
    ["1"],
  );
});

test("review text is cleaned and cut to the host's bound", () => {
  assert.equal(P.cleanText("  a\u0007b\r\n\tc  "), "ab\r\n\tc");
  const long = "é".repeat(5000);
  const cut = P.cleanText(long);
  assert.ok(new TextEncoder().encode(cut).length <= 8192);
  assert.equal(cut, "é".repeat(4096));
  assert.equal(P.outcomeMessage("a\nb".repeat(2000)).length <= 1024, true);
  assert.equal(P.unixMs("nope"), 0);
  assert.equal(P.unixMs("1960-01-01T00:00:00Z"), 0);
  assert.equal(P.timeline(1.5), undefined);
});

/**
 * One change.
 *
 * @param fields - The fields to save.
 * @param entry - The values.
 * @returns The change.
 */
function change(
  fields: Partial<PersonalFields>,
  entry: Partial<PersonalStateEntry> = {},
): PersonalStateChange {
  return {
    fields: { ...NONE, ...fields },
    entry: { productId: "100", finished: "unknown", readingStatus: "none", ...entry },
  };
}

/**
 * A fake that answers the personal-state read from `titles` and every
 * mutation with `mutation`.
 *
 * @param titles - `UserAudiobook` by product id.
 * @param mutation - Answers each mutation.
 * @returns The fake.
 */
/** A saved answer for every mutation the guest sends. */
const SAVED = {
  data: {
    updateUserAudiobookPosition: { userAudiobook: { id: "ua-1" } },
    markAudiobookFinished: { userAudiobook: { id: "ua-1", finishedAt: "2026-12-01T00:00:00Z" } },
    markAudiobookUnfinished: { userAudiobook: { id: "ua-1", finishedAt: null } },
    postUserReview: { errors: [], userReview: { id: "r1", rating: 4, review: "" } },
    deleteUserReview: { errors: [] },
  },
};

function writeFake(
  titles: Record<string, unknown>,
  mutation: (seen: Seen) => unknown = () => SAVED,
): FakeChirp {
  const read = personalAnswer(titles);
  return installFake((seen) =>
    seen.operation === "BookclerkPersonalState" ? read(seen) : mutation(seen),
  );
}

test("a position write sends the overall offset and the change time in seconds", async () => {
  fake = writeFake({ "100": FULL_UA });
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([
      change(
        { position: true },
        { positionMs: 42_500, positionChangedAtUnixMs: 1_700_000_000_999 },
      ),
    ]),
  );
  assert.deepEqual(result, { outcomes: [{ productId: "100", status: "applied" }] });
  const sent = fake.seen.find((s) => s.operation === "BookclerkUpdatePosition");
  assert.deepEqual(sent?.variables, {
    audiobookId: "100",
    currentOverallOffsetMs: 42_500,
    recordedAt: "1700000000",
    reason: "Paused",
    allowUnmarkingBookAsFinished: false,
  });
});

test("a restart, which arrives without a position, sends Chirp's smallest offset", async () => {
  fake = writeFake({ "100": FULL_UA });
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ position: true }, { positionChangedAtUnixMs: 1_700_000_000_000 })]),
  );
  assert.deepEqual(result, { outcomes: [{ productId: "100", status: "applied" }] });
  const sent = fake.seen.find((s) => s.operation === "BookclerkUpdatePosition");
  // Chirp keeps the old offset when sent zero.
  assert.equal(sent?.variables.currentOverallOffsetMs, 1);
});

test("pushedPosition reads a missing position as a restart only when it changed", () => {
  assert.equal(P.pushedPosition(change({}, { positionMs: 5 }).entry), 5);
  assert.equal(P.pushedPosition(change({}, { positionChangedAtUnixMs: 9 }).entry), 0);
  assert.equal(P.pushedPosition(change({}).entry), undefined);
});

test("a finished write marks by the UserAudiobook id, only when it differs", async () => {
  fake = writeFake({
    "100": FULL_UA,
    "200": { ...FULL_UA, id: "ua-2", finishedAt: "2026-01-01T00:00:00Z" },
  });
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([
      change({ finished: true }, { finished: "finished", readingStatus: "none" }),
      change(
        { finished: true },
        { productId: "200", finished: "unfinished", readingStatus: "none" },
      ),
    ]),
  );
  assert.equal(
    result.outcomes.every((o) => o.status === "applied"),
    true,
  );
  assert.deepEqual(
    fake.seen
      .filter((s) => s.operation?.startsWith("BookclerkMark"))
      .map((s) => [s.operation, s.variables]),
    [
      ["BookclerkMarkFinished", { id: "ua-1" }],
      ["BookclerkMarkUnfinished", { id: "ua-2" }],
    ],
  );
  fake.restore();
  fake = writeFake({ "100": FULL_UA });
  await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ finished: true }, { finished: "unfinished", readingStatus: "none" })]),
  );
  assert.deepEqual(fake.operations(), ["BookclerkPersonalState"]);
});

test("a rating write keeps the stored review, and a review write keeps the rating", async () => {
  fake = writeFake({ "100": FULL_UA });
  await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ ratings: true }, { ratingSteps: 2 })]),
  );
  const post = (): Seen | undefined =>
    fake?.seen.find((s) => s.operation === "BookclerkPostReview");
  // The stored review goes back exactly as Chirp holds it.
  assert.deepEqual(post()?.variables, {
    audiobookId: "100",
    rating: 2,
    review: " Loved it.\u0000 ",
  });
  fake.restore();
  fake = writeFake({ "100": FULL_UA });
  await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ review: true }, { reviewTitle: "Wow", reviewText: "Great narration." })]),
  );
  assert.deepEqual(post()?.variables, {
    audiobookId: "100",
    rating: 4,
    review: "Wow\n\nGreat narration.",
  });
});

test("clearing the rating and review deletes them; an unchanged review sends nothing", async () => {
  fake = writeFake({ "100": FULL_UA });
  await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ ratings: true, review: true }, { ratingSteps: 0, reviewText: "" })]),
  );
  assert.deepEqual(fake.seen.find((s) => s.operation === "BookclerkDeleteReview")?.variables, {
    audiobookId: "100",
  });
  fake.restore();
  fake = writeFake({ "100": FULL_UA });
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([
      change({ ratings: true, review: true }, { ratingSteps: 4, reviewText: "Loved it." }),
    ]),
  );
  assert.deepEqual(result.outcomes, [{ productId: "100", status: "applied" }]);
  assert.deepEqual(fake.operations(), ["BookclerkPersonalState"]);
});

test("a review posted with a headline reads back as one text and posts nothing again", async () => {
  const titled = {
    ...FULL_UA,
    userReview: { ...FULL_UA.userReview, review: "Wow\n\nGreat narration.\n\nTruly." },
  };
  fake = installFake(personalAnswer({ "100": titled }));
  const read = await P.readPersonalState(GRAPHQL_URL, readParams({ productIds: ["100"] }));
  // Chirp keeps no headline: the text reads back whole, and the host
  // matches it against the review it sent.
  assert.equal(read.entries[0]?.reviewTitle, undefined);
  assert.equal(read.entries[0]?.reviewText, "Wow\n\nGreat narration.\n\nTruly.");
  fake.restore();
  // The same review from Bookclerk is unchanged, so nothing is posted.
  fake = writeFake({ "100": titled });
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([
      change({ review: true }, { reviewTitle: "Wow", reviewText: "Great narration.\n\nTruly." }),
    ]),
  );
  assert.deepEqual(result.outcomes, [{ productId: "100", status: "applied" }]);
  assert.deepEqual(fake.operations(), ["BookclerkPersonalState"]);
});

test("an unrated title keeps its seen-unrated time through a public read", async () => {
  fake = installFake(personalAnswer({ "100": { ...FULL_UA, userReview: null } }));
  const result = await P.readPersonalState(GRAPHQL_URL, readParams({ productIds: ["100"] }));
  assert.equal(result.entries[0]?.ratingSteps, undefined);
  assert.equal(result.entries[0]?.ratingsChangedAtUnixMs, 1);
});

test("a rating-only change posts the stored review back exactly as Chirp holds it", async () => {
  const stored = `  ${"r".repeat(9000)}  `;
  fake = writeFake({ "100": { ...FULL_UA, userReview: { rating: 2, review: stored } } });
  const out = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ ratings: true }, { ratingSteps: 5 })]),
  );
  assert.deepEqual(out.outcomes, [{ productId: "100", status: "applied" }]);
  assert.deepEqual(fake.seen.find((s) => s.operation === "BookclerkPostReview")?.variables, {
    audiobookId: "100",
    rating: 5,
    review: stored,
  });
});

test("a rating without a review is posted with no text", async () => {
  fake = writeFake({ "100": { ...FULL_UA, userReview: null } });
  await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ ratings: true }, { ratingSteps: 5 })]),
  );
  assert.deepEqual(fake.seen.find((s) => s.operation === "BookclerkPostReview")?.variables, {
    audiobookId: "100",
    rating: 5,
    review: null,
  });
});

test("write outcomes: unknown titles and payload errors are refused, failures fail", async () => {
  fake = writeFake({ "100": FULL_UA, "200": FULL_UA }, (seen) =>
    seen.variables["audiobookId"] === "100"
      ? { data: { postUserReview: { errors: ["Review too short"], userReview: null } } }
      : new Response("boom", { status: 500 }),
  );
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([
      change({ ratings: true }, { ratingSteps: 1 }),
      change({ ratings: true }, { productId: "200", ratingSteps: 1 }),
      change({ ratings: true }, { productId: "300", ratingSteps: 1 }),
      change({ ratings: true }, { ratingSteps: 3 }),
    ]),
  );
  assert.deepEqual(result.outcomes, [
    { productId: "100", status: "refused", code: "forbidden", message: "Chirp: Review too short" },
    {
      productId: "200",
      status: "failed",
      code: "unavailable",
      message: "Chirp GraphQL HTTP 500: boom",
    },
    {
      productId: "300",
      status: "refused",
      code: "not_found",
      message: "the account has no such title on Chirp",
    },
  ]);
});

test("an answer with no result for the mutation fails the change, to be retried", async () => {
  fake = writeFake({ "100": FULL_UA }, () => ({ data: { updateUserAudiobookPosition: null } }));
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ position: true }, { positionMs: 1_000 })]),
  );
  assert.deepEqual(result.outcomes, [
    {
      productId: "100",
      status: "failed",
      code: "unavailable",
      message: "Chirp answered BookclerkUpdatePosition with no updateUserAudiobookPosition result",
    },
  ]);
  fake.restore();
  fake = writeFake({ "100": FULL_UA }, () => ({ data: {} }));
  const marked = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ finished: true }, { finished: "finished", readingStatus: "none" })]),
  );
  assert.equal(marked.outcomes[0]?.status, "failed");
});

test("readMutationReply: errors refuse, a missing result is missing, an object is saved", () => {
  assert.deepEqual(P.readMutationReply({ data: { f: { errors: ["no"] } } }, "f"), {
    kind: "refused",
    message: "no",
  });
  assert.deepEqual(P.readMutationReply({ data: { f: { errors: [] } } }, "f"), { kind: "saved" });
  for (const answer of [{}, { data: null }, { data: { f: null } }, { data: { f: [] } }, "x"]) {
    assert.deepEqual(P.readMutationReply(answer, "f"), { kind: "missing" });
  }
});

test("a rate limit or a refused token during a write stops the call", async () => {
  fake = writeFake(
    { "100": FULL_UA },
    () => new Response("", { status: 429, headers: { "retry-after": "5" } }),
  );
  await assert.rejects(
    P.writePersonalState(GRAPHQL_URL, writeParams([change({ ratings: true }, { ratingSteps: 1 })])),
    (err: unknown) => err instanceof PluginError && err.code === "rate_limited",
  );
  fake.restore();
  fake = writeFake({ "100": FULL_UA }, () => ({ errors: [{ code: "unauthorized" }] }));
  await assert.rejects(
    P.writePersonalState(
      GRAPHQL_URL,
      writeParams([change({ finished: true }, { finished: "finished", readingStatus: "none" })]),
    ),
    (err: unknown) => err instanceof PluginError && err.code === "unauthorized",
  );
});

test("a rate limit after a saved change keeps the saved outcome and says why it stopped", async () => {
  let calls = 0;
  fake = writeFake({ "100": FULL_UA, "200": FULL_UA, "300": FULL_UA }, () => {
    calls += 1;
    return calls === 1 ? SAVED : new Response("", { status: 429, headers: { "retry-after": "5" } });
  });
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([
      change({ position: true }, { productId: "100", positionMs: 1_000 }),
      change({ position: true }, { productId: "200", positionMs: 2_000 }),
      change({ position: true }, { productId: "300", positionMs: 3_000 }),
    ]),
  );
  assert.deepEqual(
    result.outcomes.map((o) => [o.productId, o.status, o.code]),
    [["100", "applied", undefined]],
  );
  assert.equal(result.stopCode, "rate_limited");
  assert.equal(result.stopRetryAfterMs, 5_000);
  assert.ok(result.stopMessage);
  assert.equal(calls, 2, "nothing is sent after the rate limit");
});

test("a position past Chirp's integer range is refused, not cut", async () => {
  fake = writeFake({ "100": FULL_UA });
  const result = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([change({ position: true }, { positionMs: 2 ** 31 })]),
  );
  assert.equal(result.outcomes[0]?.status, "refused");
  assert.equal(result.outcomes[0]?.code, "invalid_params");
  assert.equal(
    fake.seen.some((s) => s.operation === "BookclerkUpdatePosition"),
    false,
  );
});

test("a review with a headline keeps the whole text", () => {
  const text = "a".repeat(8192);
  assert.equal(
    P.reviewToPost({
      productId: "1",
      finished: "unknown",
      readingStatus: "none",
      reviewTitle: "H",
      reviewText: text,
    }),
    `H\n\n${text}`,
  );
});

test("a headline and review joined past the bound are refused, not cut", async () => {
  fake = writeFake({ "100": FULL_UA, "200": FULL_UA });
  const out = await P.writePersonalState(
    GRAPHQL_URL,
    writeParams([
      change({ review: true }, { reviewTitle: "H", reviewText: "a".repeat(8192) }),
      change(
        { review: true },
        { productId: "200", reviewTitle: "H", reviewText: "a".repeat(8189) },
      ),
    ]),
  );
  assert.deepEqual(
    out.outcomes.map((o) => [o.status, o.code]),
    [
      ["refused", "invalid_params"],
      ["applied", undefined],
    ],
  );
  assert.equal(fake.seen.filter((s) => s.operation === "BookclerkPostReview").length, 1);
});

test("the storefront hands personal-state calls to the configured endpoint", async () => {
  fake = writeFake({ "100": FULL_UA });
  const sf = new main.Storefront({} as never, { CONFIG: { graphql_url: GRAPHQL_URL } } as never);
  const read = await sf.readPersonalState(readParams({ productIds: ["100"] }));
  assert.equal(read.entries.length, 1);
  const write = await sf.writePersonalState(
    writeParams([change({ position: true }, { positionMs: 1 })]),
  );
  assert.equal(write.outcomes[0]?.status, "applied");
  assert.ok(fake.seen.every((s) => s.url === GRAPHQL_URL));
});
