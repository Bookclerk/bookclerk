/**
 * Sign-in, library scans (with and without the `SCAN_STATE` database) and
 * streamed downloads against a fake Chirp, ported from the native guest's
 * wiremock tests.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { TEST_DATABASE_PROFILES, createTestDatabase } from "@bookclerk/plugin-sdk/testkit";
import type {
  FetchTitleParams,
  LoginParams,
  ScanBook,
  ScanParams,
} from "@bookclerk/plugin-sdk/workerd";

import { scanDeltaMigrationsFor } from "../node_modules/@bookclerk/plugin-sdk/dist/scan-delta.js";
import type { ChirpAuth } from "../src/library.ts";
import { GRAPHQL_URL, installFake, json, type FakeChirp } from "./fake-chirp.ts";

const { readAuth, fetchTitle, login, scan, storePage } = await import("../src/library.ts");
const { scanBook } = await import("../src/records.ts");

/** The fake of the running test. */
let fake: FakeChirp | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** A stored Chirp account the way the host keeps it. */
const AUTH: ChirpAuth = { access_token: "tok", email: "a@ex.com", user_id: "9", marketplace: "us" };

/**
 * Credential bytes for {@link AUTH}.
 *
 * @param auth - The credentials.
 * @returns The JSON blob.
 */
function blob(auth: ChirpAuth = AUTH): Uint8Array {
  return new TextEncoder().encode(JSON.stringify(auth));
}

/**
 * Scan params for one account.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function scanParams(over: Partial<ScanParams> = {}): ScanParams {
  return {
    pluginDataDir: "",
    accountId: "9",
    pageSize: 0,
    importEpisodes: false,
    importPlusTitles: false,
    credential: { accountId: "9", credentials: blob(), refreshKeptElsewhere: false },
    cursor: "",
    syncToken: "",
    ...over,
  };
}

/**
 * Sign-in params.
 *
 * @param over - Fields to set.
 * @returns The params.
 */
function loginParams(over: Partial<LoginParams> = {}): LoginParams {
  return {
    pluginDataDir: "",
    marketplace: "",
    force: false,
    external: false,
    showQr: false,
    signIn: { path: "" },
    extra: { schemaVersion: 1, mediaType: "application/json", payload: new Uint8Array() },
    ...over,
  };
}

/**
 * A library entry as Chirp sends it.
 *
 * @param id - The audiobook id.
 * @param archived - Whether the person archived it.
 * @returns The entry.
 */
function entry(id: string, archived = false): unknown {
  return {
    id: `ua-${id}`,
    archived,
    playable: true,
    audiobook: {
      id,
      displayTitle: `Book ${id}`,
      displayAuthors: "Author A",
      displayNarrators: "Narrator N",
      durationMs: 3_600_000,
      abridged: false,
      publisher: "Pub",
      releasedOn: "2024-01-01",
    },
  };
}

/**
 * A fake library: pages of `pageSize` from `ids`.
 *
 * @param ids - Audiobook ids, in library order.
 * @returns The fake.
 */
function library(ids: string[]): FakeChirp {
  return installFake((seen) => {
    assert.equal(seen.operation, "AndroidCurrentUserAudiobooks");
    assert.equal(seen.headers["authorization"], "Bearer tok");
    const page = Number(seen.variables["page"]);
    const size = Number(seen.variables["pageSize"]);
    const slice = ids.slice((page - 1) * size, page * size);
    return { data: { currentUserAudiobooks: slice.map((id) => entry(id)) } };
  });
}

test("sign-in hands the host the account and its credentials", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.operation, "signIn");
    assert.equal(seen.headers["user-agent"], "okhttp/4.12.0 Chirp/Bookclerk");
    assert.equal(seen.headers["authorization"], undefined);
    return {
      data: {
        signIn: {
          user: { id: "42", token: "jwt-access", webToken: "jwt-web", email: "reader@example.com" },
        },
      },
    };
  });
  const params = loginParams({
    marketplace: "US",
    label: "Chirp",
    email: " reader@example.com ",
    password: ["sec", "ret"].join(""),
    force: true,
  });
  const result = await login(GRAPHQL_URL, params);
  assert.equal(result.account.accountId, "42");
  assert.equal(result.account.label, "Chirp");
  assert.equal(result.account.marketplace, "us");
  assert.equal(result.account.scanEnabled, true);
  assert.ok(result.credentials !== undefined);
  const auth = readAuth(result.credentials);
  assert.deepEqual(auth, {
    access_token: "jwt-access",
    web_token: "jwt-web",
    email: "reader@example.com",
    user_id: "42",
    marketplace: "us",
    label: "Chirp",
  });
  assert.deepEqual(fake.seen[0]?.variables, { email: "reader@example.com", password: "secret" });
});

test("sign-in needs an email and a password", async () => {
  const base = loginParams();
  await assert.rejects(login(GRAPHQL_URL, { ...base, password: "x" }), { code: "unauthorized" });
  await assert.rejects(login(GRAPHQL_URL, { ...base, email: "a@b" }), { code: "unauthorized" });
});

test("credentials this plugin did not write are refused", () => {
  const bad = (text: string): void => {
    assert.throws(() => readAuth(new TextEncoder().encode(text)), { code: "unauthorized" });
  };
  bad("not json");
  bad("[]");
  bad(`{"email":"a@b"}`);
  bad(`{"access_token":"t"}`);
  assert.throws(() => readAuth(new Uint8Array([0xff])), { code: "unauthorized" });
  // The marketplace defaults to `us`, as the native guest wrote it.
  assert.equal(
    readAuth(new TextEncoder().encode(`{"access_token":"t","email":"e"}`)).marketplace,
    "us",
  );
});

test("an empty library is one complete page", async () => {
  fake = library([]);
  const page = await scan(GRAPHQL_URL, scanParams(), undefined);
  assert.deepEqual(page.books, []);
  assert.equal(page.complete, true);
  assert.equal(page.nextCursor, "");
});

test("a library scan returns scan rows and pages on", async () => {
  fake = library(["ab-100"]);
  const page = await scan(GRAPHQL_URL, scanParams(), undefined);
  assert.equal(page.complete, true);
  assert.equal(page.books.length, 1);
  assert.equal(page.books[0]?.productId, "ab-100");
  assert.equal(page.books[0]?.accountId, "9");
  assert.equal(fake.seen[0]?.variables["pageSize"], 20);

  // A full page names the next store page.
  const first = await scan(GRAPHQL_URL, scanParams({ pageSize: 1 }), undefined);
  assert.equal(first.nextCursor, "sp1.0.2");
  assert.equal(first.complete, false);
});

test("archived titles are left out of a scan", async () => {
  fake = installFake(() => ({
    data: {
      currentUserAudiobooks: [entry("1"), entry("2", true), { id: "ua-3", archived: false }],
    },
  }));
  const page = await scan(GRAPHQL_URL, scanParams(), undefined);
  assert.deepEqual(
    page.books.map((b) => b.productId),
    ["1"],
  );
});

test("a scan without the account's credentials is refused", async () => {
  fake = library(["1"]);
  await assert.rejects(scan(GRAPHQL_URL, scanParams({ accountId: "someone-else" }), undefined), {
    code: "unauthorized",
  });
  await assert.rejects(scan(GRAPHQL_URL, scanParams({ accountId: "" }), undefined), {
    code: "unauthorized",
  });
  assert.equal(fake.seen.length, 0);
});

test("store cursors are only pages this plugin wrote", () => {
  assert.equal(storePage(""), 1);
  assert.equal(storePage("2"), 2);
  assert.equal(storePage("4294967295"), 0xffff_ffff);
  for (const bad of ["1", "0", "02", "4294967296", "x", "-3", "2.0"]) {
    assert.throws(() => storePage(bad), { code: "invalid_cursor" }, bad);
  }
});

test("a scan row splits display names into credits", () => {
  const row: ScanBook = scanBook(
    {
      id: "123",
      displayTitle: "The Lincoln Lawyer",
      displayAuthors: "Michael Connelly",
      displayNarrators: "Dick Hill, Peter Giles",
      durationMs: 600_000,
      abridged: false,
      releasedOn: "2005-10-03",
      coverUrl: " https://covers.example/lincoln.jpg ",
      tracks: [],
    },
    "acct",
    "us",
  );
  assert.equal(row.productId, "123");
  assert.equal(row.lengthMinutes, 10n);
  assert.equal(row.abridgement, "unabridged");
  assert.equal(row.publishedAt, "2005-10-03T00:00:00Z");
  assert.deepEqual(
    row.credits.filter((c) => c.role === "narrator").map((c) => c.name),
    ["Dick Hill", "Peter Giles"],
  );
  assert.equal(row.credits[0]?.role, "author");
  assert.equal(row.coverUrl, "https://covers.example/lincoln.jpg");
});

test("with the SCAN_STATE database a rescan sends only what changed", async () => {
  for (const profile of TEST_DATABASE_PROFILES) {
    const db = await createTestDatabase({
      profile,
      migrations: scanDeltaMigrationsFor("SCAN_STATE"),
    });
    try {
      const ids = ["1", "2", "3"];
      fake = library(ids);
      // A full pass over two store pages.
      const books: string[] = [];
      let params = scanParams({ pageSize: 2 });
      let page = await scan(GRAPHQL_URL, params, db.binding);
      for (let guard = 0; guard < 10; guard++) {
        books.push(...page.books.map((b) => b.productId));
        if (page.nextCursor === "") break;
        params = { ...params, cursor: page.nextCursor };
        page = await scan(GRAPHQL_URL, params, db.binding);
      }
      assert.deepEqual(books.sort(), ids, profile);
      assert.match(page.syncToken, /^hd1\./, profile);

      // The next pass from that token: one title gone, one new.
      fake.restore();
      fake = library(["1", "3", "4"]);
      const delta: string[] = [];
      const removed: string[] = [];
      params = scanParams({ pageSize: 2, syncToken: page.syncToken });
      page = await scan(GRAPHQL_URL, params, db.binding);
      for (let guard = 0; guard < 10; guard++) {
        delta.push(...page.books.map((b) => b.productId));
        removed.push(...page.removed);
        if (page.nextCursor === "") break;
        params = { ...params, cursor: page.nextCursor };
        page = await scan(GRAPHQL_URL, params, db.binding);
      }
      // A delta pass is not a complete listing; its last page names no next one.
      assert.equal(page.complete, false, profile);
      assert.deepEqual(delta, ["4"], profile);
      assert.deepEqual(removed, ["2"], profile);
    } finally {
      fake?.restore();
      fake = undefined;
      await db.close();
    }
  }
});

/**
 * Fetch params for one title.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function fetchParams(over: Partial<FetchTitleParams> = {}): FetchTitleParams {
  return {
    pluginDataDir: "",
    accountId: "9",
    titleId: "ab-1",
    credentials: blob(),
    sourceConfig: { schemaVersion: 1, mediaType: "application/json", payload: new Uint8Array() },
    fetch: {
      widevine: false,
      xheAac: false,
      downloadCover: true,
      downloadPdf: false,
    } as FetchTitleParams["fetch"],
    refreshKeptElsewhere: false,
    resume: [],
    ...over,
  };
}

/**
 * Reads a streamed file's body.
 *
 * @param body - The file's lazy body.
 * @returns Its text.
 */
async function read(body: unknown): Promise<string> {
  const value = await (body as () => Promise<Response>)();
  return value.text();
}

test("a title streams each track as a part, then the cover", async () => {
  const mediaBase = "https://media.chirp.test";
  fake = installFake(
    (seen) => {
      assert.equal(seen.operation, "AndroidSingleAudiobook");
      assert.equal(seen.headers["authorization"], "Bearer tok");
      assert.deepEqual(seen.variables, { id: "ab-1" });
      return {
        data: {
          audiobook: {
            id: "ab-1",
            displayTitle: "T",
            coverUrl: `${mediaBase}/cover.jpg`,
            tracks: [
              {
                id: "tr-1",
                mediaUrl: `${mediaBase}/t1.mp3`,
                chapterNumber: 1,
                durationMs: 1000,
                offsetFromBookStartMs: 0,
                displayName: "Opening",
              },
              {
                id: "tr-2",
                mediaUrl: `${mediaBase}/t2.mp3`,
                chapterNumber: 2,
                durationMs: 2000,
                offsetFromBookStartMs: 1000,
              },
              { id: "tr-3", mediaUrl: `${mediaBase}/t3.mp3`, offsetFromBookStartMs: 3000 },
            ],
          },
        },
      };
    },
    (seen) => {
      if (new URL(seen.url).origin !== mediaBase) return undefined;
      assert.equal(seen.headers["user-agent"], "okhttp/4.12.0 Chirp/Bookclerk");
      return new Response(
        `bytes of ${seen.url.slice(mediaBase.length)} from ${seen.headers["range"] ?? "0"}`,
      );
    },
  );
  const fetched = await fetchTitle(
    GRAPHQL_URL,
    fetchParams({ resume: [{ key: "part-0002", offset: 5 }] }),
  );
  assert.equal(fetched.mediaKind, "audio");
  assert.equal(fetched.chapterKind, "tracks");
  assert.deepEqual(
    fetched.files.map((f) => [f.key, f.role, f.title, f.durationMs, f.startOffset]),
    [
      ["part-0001", "part", "Opening", 1000, 0],
      ["part-0002", "part", "Chapter 2", 2000, 5],
      ["part-0003", "part", undefined, undefined, 0],
      ["cover", "cover", undefined, undefined, 0],
    ],
  );
  assert.deepEqual(fetched.chapters, [
    { title: "Opening", startMs: 0 },
    { title: "Chapter 2", startMs: 1000 },
    { title: "Track 3", startMs: 3000 },
  ]);
  // Nothing downloads until the host reads a body.
  assert.equal(fake.seen.length, 1);
  assert.equal(await read(fetched.files[0]?.body), "bytes of /t1.mp3 from 0");
  assert.equal(await read(fetched.files[1]?.body), "bytes of /t2.mp3 from bytes=5-");
  assert.equal(await read(fetched.files[3]?.body), "bytes of /cover.jpg from 0");
});

test("a fetch needs credentials, tracks and audio links", async () => {
  await assert.rejects(fetchTitle(GRAPHQL_URL, fetchParams({ credentials: undefined } as never)), {
    code: "unauthorized",
  });
  let tracks: unknown[] = [];
  fake = installFake(() => ({ data: { audiobook: { id: "ab-1", tracks } } }));
  await assert.rejects(fetchTitle(GRAPHQL_URL, fetchParams()), { code: "not_found" });
  tracks = [{ id: "t" }];
  await assert.rejects(fetchTitle(GRAPHQL_URL, fetchParams()), { code: "not_found" });
});

test("an unknown title is not found", async () => {
  fake = installFake(() => ({ data: { audiobook: null } }));
  await assert.rejects(fetchTitle(GRAPHQL_URL, fetchParams()), (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "not_found");
    return true;
  });
});

test("an expired token reaches the host as unauthorized", async () => {
  fake = installFake(() => json({ errors: [{ message: "unauthorized" }] }, 401));
  await assert.rejects(scan(GRAPHQL_URL, scanParams(), undefined), (err: unknown) => {
    assert.ok(err instanceof PluginError);
    return true;
  });
});
