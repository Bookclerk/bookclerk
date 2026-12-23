/**
 * Sign-in, library scans (with and without the `SCAN_STATE` database) and
 * streamed downloads against a fake Libro.fm, ported from the native
 * guest's wiremock tests.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { TEST_DATABASE_PROFILES, createTestDatabase } from "@bookclerk/plugin-sdk/testkit";
import type { FetchTitleParams, LoginParams, ScanParams } from "@bookclerk/plugin-sdk/workerd";

import { scanDeltaMigrationsFor } from "../node_modules/@bookclerk/plugin-sdk/dist/scan-delta.js";
import type { LibroAuth } from "../src/library.ts";
import { BASE, installFake, json, type FakeLibro, type Seen } from "./fake-libro.ts";

const { chaptersFromTracks, container, fetchTitle, libroDate, login, readAuth, scan, storePage } =
  await import("../src/library.ts");
const { DOWNLOAD_MANIFEST_PATH, LIBRARY_PATH, OAUTH_TOKEN_PATH, PACKAGED_M4B_PATH, isLibroHost } =
  await import("../src/client.ts");

/** The fake of the running test. */
let fake: FakeLibro | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** A stored Libro.fm account the way the host keeps it. */
const AUTH: LibroAuth = {
  access_token: "tok",
  token_type: "Bearer",
  email: "reader@example.com",
  marketplace: "us",
};

/**
 * Credential bytes.
 *
 * @param auth - The credentials.
 * @returns The JSON blob.
 */
function blob(auth: unknown = AUTH): Uint8Array {
  return new TextEncoder().encode(JSON.stringify(auth));
}

/**
 * A library row as the app API lists it.
 *
 * @param isbn - The ISBN.
 * @param title - The title.
 * @returns The row.
 */
function audiobook(isbn: string, title: string): Record<string, unknown> {
  return {
    isbn,
    title,
    authors: ["Ada Author"],
    subtitle: "A Tale",
    publisher: "Indie Press",
    publication_date: "2024-01-15",
    abridged: false,
    series: "Test Series",
    series_num: 1,
    cover_url: "https://cdn.example/cover.jpg",
    genres: [{ name: "Fiction" }, { name: " " }],
    audiobook_info: { narrators: ["Ned Narrator"], duration: 3661 },
    user_metadata: { added_at: "2024-06-01T12:00:00Z", hidden: false },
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
    extra: {},
    ...over,
  } as LoginParams;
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
    accountId: AUTH.email,
    pageSize: 0,
    importEpisodes: false,
    importPlusTitles: false,
    credential: { accountId: AUTH.email, credentials: blob(), refreshKeptElsewhere: false },
    cursor: "",
    syncToken: "",
    ...over,
  };
}

/**
 * Fetch params for one title.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function fetchParams(over: Partial<FetchTitleParams> = {}): FetchTitleParams {
  return {
    pluginDataDir: "",
    accountId: AUTH.email,
    titleId: "9781234567890",
    credentials: blob(),
    sourceConfig: { schemaVersion: 1, mediaType: "application/json", payload: new Uint8Array() },
    fetch: { widevine: false, xheAac: false, downloadCover: true, downloadPdf: false },
    refreshKeptElsewhere: false,
    resume: [],
    ...over,
  } as FetchTitleParams;
}

test("sign-in posts the password grant and hands back credentials", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.method, "POST");
    assert.equal(seen.path, OAUTH_TOKEN_PATH);
    assert.equal(seen.headers["user-agent"], "okhttp/4.12.0");
    assert.equal(seen.headers["authorization"], undefined);
    assert.deepEqual(JSON.parse(seen.body), {
      grant_type: "password",
      username: "reader@example.com",
      password: "pw",
    });
    return { access_token: "tok", token_type: "Bearer", created_at: 1_700_000_000, expires_in: 60 };
  });
  const result = await login(
    BASE,
    loginParams({
      email: " reader@example.com ",
      password: "pw",
      marketplace: "US",
      label: "Mine",
    }),
  );
  assert.equal(result.account.accountId, "reader@example.com");
  assert.equal(result.account.marketplace, "us");
  assert.equal(result.account.label, "Mine");
  assert.equal(result.account.source, "libro");
  const auth = readAuth(result.credentials ?? new Uint8Array());
  assert.equal(auth.access_token, "tok");
  assert.equal(auth.expires_at, "2023-11-14T22:14:20Z");
  assert.equal(auth.label, "Mine");
});

test("sign-in refuses missing fields and refused or empty tokens", async () => {
  await assert.rejects(login(BASE, loginParams({ password: "pw" })), { code: "unauthorized" });
  await assert.rejects(login(BASE, loginParams({ email: "e" })), { code: "unauthorized" });
  fake = installFake(() => json({ error: "invalid_grant" }, 401));
  await assert.rejects(login(BASE, loginParams({ email: "e", password: "p" })), /401/);
  fake.restore();
  fake = installFake(() => ({ access_token: "" }));
  await assert.rejects(login(BASE, loginParams({ email: "e", password: "p" })), /empty/);
  fake.restore();
  fake = installFake(() => new Response("<html>", { status: 200 }));
  await assert.rejects(login(BASE, loginParams({ email: "e", password: "p" })), /not JSON/);
  fake.restore();
  fake = installFake(() => ({ access_token: "t", error: "locked" }));
  await assert.rejects(login(BASE, loginParams({ email: "e", password: "p" })), /locked/);
  fake.restore();
  fake = installFake(() => json({}, 429, { "retry-after": "7" }));
  await assert.rejects(login(BASE, loginParams({ email: "e", password: "p" })), (err) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "rate_limited");
    assert.deepEqual(err.details, { retryAfterMs: 7000 });
    return true;
  });
});

test("sign-in without a token lifetime stores no expiry", async () => {
  fake = installFake(() => ({ access_token: "tok" }));
  const result = await login(BASE, loginParams({ email: "e@x", password: "p" }));
  const auth = readAuth(result.credentials ?? new Uint8Array());
  assert.equal(auth.expires_at, undefined);
  assert.equal(auth.token_type, "Bearer");
  assert.equal(result.account.label, "e@x");
});

test("credentials from the native guest still read", () => {
  const auth = readAuth(
    blob({
      access_token: "t",
      expires_at: "2026-01-01T00:00:00Z",
      email: "e",
      user_id: "42",
      label: "L",
    }),
  );
  assert.deepEqual(auth, {
    access_token: "t",
    token_type: "Bearer",
    expires_at: "2026-01-01T00:00:00Z",
    email: "e",
    user_id: "42",
    marketplace: "us",
    label: "L",
  });
  assert.throws(() => readAuth(new Uint8Array([0xff])), { code: "unauthorized" });
  assert.throws(() => readAuth(blob({ email: "e" })), { code: "unauthorized" });
});

test("a library page becomes scan rows, hidden titles left out", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.path, LIBRARY_PATH);
    assert.equal(seen.query.get("page"), "1");
    assert.equal(seen.headers["authorization"], "Bearer tok");
    assert.equal(seen.headers["x-librofm-appver"], "7.37.4");
    return {
      page: 1,
      total_pages: 1,
      audiobooks: [
        audiobook("9781234567890", "Example Book"),
        { isbn: 9789999999999, title: "Numeric Isbn Book", authors: "Solo Author" },
        { ...audiobook("9780000000001", "Hidden"), user_metadata: { hidden: true } },
      ],
    };
  });
  const page = await scan(BASE, scanParams(), undefined);
  assert.equal(page.complete, true);
  assert.equal(page.nextCursor, "");
  assert.deepEqual(
    page.books.map((b) => b.productId),
    ["9781234567890", "9789999999999"],
  );
  const [row, numeric] = page.books;
  assert.ok(row && numeric);
  assert.equal(row.accountId, "reader@example.com");
  assert.deepEqual(row.identifiers, [{ scheme: "isbn", value: "9781234567890" }]);
  assert.deepEqual(
    row.credits.map((c) => [c.role, c.name]),
    [
      ["author", "Ada Author"],
      ["narrator", "Ned Narrator"],
    ],
  );
  assert.equal(row.lengthMinutes, 61n);
  assert.equal(row.publishedAt, "2024-01-15T00:00:00Z");
  assert.equal(row.purchasedAt, "2024-06-01T12:00:00Z");
  assert.equal(row.abridgement, "unabridged");
  assert.equal(row.seriesEntries[0]?.position, "1");
  assert.equal(row.publisher, "Indie Press");
  assert.equal(row.subtitle, "A Tale");
  assert.equal(row.coverUrl, "https://cdn.example/cover.jpg");
  // Flat genres as one-piece labels, blanks dropped.
  assert.deepEqual(row.genres, [{ path: [{ name: "Fiction" }] }]);
  assert.deepEqual(
    numeric.credits.map((c) => c.name),
    ["Solo Author"],
  );
});

test("a scan pages through the library and completes on the last page", async () => {
  fake = installFake((seen) => {
    const page = Number(seen.query.get("page"));
    return {
      total_pages: 2,
      audiobooks: [audiobook(`978000000000${page}`, `Book ${page}`)],
    };
  });
  const first = await scan(BASE, scanParams({ pageSize: 1 }), undefined);
  assert.deepEqual(
    first.books.map((b) => b.productId),
    ["9780000000001"],
  );
  assert.notEqual(first.nextCursor, "");
  const second = await scan(BASE, scanParams({ pageSize: 1, cursor: first.nextCursor }), undefined);
  assert.deepEqual(
    second.books.map((b) => b.productId),
    ["9780000000002"],
  );
  assert.equal(second.nextCursor, "");
  assert.equal(second.complete, true);
});

test("a scan stops on an empty page and refuses bad answers", async () => {
  fake = installFake(() => ({ total_pages: 5, audiobooks: [] }));
  const page = await scan(BASE, scanParams(), undefined);
  assert.equal(page.complete, true);
  fake.restore();
  fake = installFake(() => ({ error: "token expired" }));
  await assert.rejects(scan(BASE, scanParams(), undefined), /token expired/);
  fake.restore();
  fake = installFake(() => ({ audiobooks: [{ title: "no isbn" }] }));
  await assert.rejects(scan(BASE, scanParams(), undefined), { code: "unavailable" });
  fake.restore();
  fake = installFake(() => ({ audiobooks: {} }));
  await assert.rejects(scan(BASE, scanParams(), undefined), { code: "unavailable" });
  fake.restore();
  fake = installFake(() => []);
  await assert.rejects(scan(BASE, scanParams(), undefined), { code: "unavailable" });
  fake.restore();
  fake = installFake(() => json({}, 500));
  await assert.rejects(scan(BASE, scanParams(), undefined), /HTTP 500/);
});

test("a scan needs the account's credentials", async () => {
  await assert.rejects(scan(BASE, scanParams({ accountId: "" }), undefined), {
    code: "unauthorized",
  });
  await assert.rejects(
    scan(
      BASE,
      scanParams({
        credential: { accountId: "other", credentials: blob(), refreshKeptElsewhere: false },
      }),
      undefined,
    ),
    { code: "unauthorized" },
  );
});

test("store cursors are page numbers this plugin wrote", () => {
  assert.equal(storePage(""), 1);
  assert.equal(storePage("2"), 2);
  for (const bad of ["1", "0", "x", "02", "99999999999"]) {
    assert.throws(() => storePage(bad), { code: "invalid_cursor" }, bad);
  }
});

test("dates read as days or timestamps", () => {
  assert.equal(libroDate("2024-02-29"), "2024-02-29T00:00:00Z");
  assert.equal(libroDate("2023-02-30"), undefined);
  assert.equal(libroDate("2024-01-01T01:00:00+01:00"), "2024-01-01T00:00:00Z");
  assert.equal(libroDate("2024-01-01T00:00:00.5Z"), "2024-01-01T00:00:00.500Z");
  assert.equal(libroDate("Jan 1"), undefined);
});

test("a second scan sends only what changed, under every database profile", async () => {
  /**
   * A fake library listing `isbns`, one title per page.
   *
   * @param isbns - The titles.
   * @returns The fake.
   */
  const library = (isbns: string[]): FakeLibro =>
    installFake((seen) => {
      const page = Number(seen.query.get("page"));
      const isbn = isbns[page - 1];
      return {
        total_pages: isbns.length,
        audiobooks: isbn === undefined ? [] : [audiobook(isbn, `Book ${isbn}`)],
      };
    });
  for (const profile of TEST_DATABASE_PROFILES) {
    const db = await createTestDatabase({
      profile,
      migrations: scanDeltaMigrationsFor("SCAN_STATE"),
    });
    try {
      const ids = ["9780000000001", "9780000000002", "9780000000003"];
      fake = library(ids);
      const books: string[] = [];
      let params = scanParams({ pageSize: 1 });
      let page = await scan(BASE, params, db.binding);
      for (let guard = 0; guard < 10; guard++) {
        books.push(...page.books.map((b) => b.productId));
        if (page.nextCursor === "") break;
        params = { ...params, cursor: page.nextCursor };
        page = await scan(BASE, params, db.binding);
      }
      assert.deepEqual(books.sort(), ids, profile);
      assert.match(page.syncToken, /^hd1\./, profile);

      fake.restore();
      fake = library(["9780000000001", "9780000000003", "9780000000004"]);
      const delta: string[] = [];
      const removed: string[] = [];
      params = scanParams({ pageSize: 1, syncToken: page.syncToken });
      page = await scan(BASE, params, db.binding);
      for (let guard = 0; guard < 10; guard++) {
        delta.push(...page.books.map((b) => b.productId));
        removed.push(...page.removed);
        if (page.nextCursor === "") break;
        params = { ...params, cursor: page.nextCursor };
        page = await scan(BASE, params, db.binding);
      }
      assert.equal(page.complete, false, profile);
      assert.deepEqual(delta, ["9780000000004"], profile);
      assert.deepEqual(removed, ["9780000000002"], profile);
    } finally {
      fake?.restore();
      fake = undefined;
      await db.close();
    }
  }
});

/**
 * Opens a streamed file's body.
 *
 * @param body - The file's lazy body.
 * @returns The response it makes.
 */
async function open(body: unknown): Promise<Response> {
  return (await (body as () => Promise<Response>)()) as Response;
}

/** Manifest tracks for the download tests. */
const TRACKS = [
  { number: 1, length_msec: 1000, chapter_title: "Opening" },
  { number: 2, length_sec: 2 },
  { length_msec: 500 },
];

test("an M4B from the format=m4b manifest streams as the whole title", async () => {
  fake = installFake((seen) => {
    if (seen.path === DOWNLOAD_MANIFEST_PATH) {
      assert.equal(seen.query.get("format"), "m4b");
      assert.equal(seen.query.get("isbn"), "9781234567890");
      assert.equal(seen.query.get("client_version"), "7.37.4");
      return {
        parts: [{ url: "https://dl.libro.fm/book.M4B?sig=1", size_bytes: 9 }],
        tracks: TRACKS,
      };
    }
    if (seen.url.startsWith("https://dl.libro.fm/book.M4B")) {
      // Libro.fm hosts get the account's token.
      assert.equal(seen.headers["authorization"], "Bearer tok");
      return new Response("m4b-bytes");
    }
    return undefined;
  });
  const reply = await fetchTitle(BASE, fetchParams(), "m4b");
  assert.equal(reply.chapterKind, "tracks");
  assert.deepEqual(reply.chapters, [
    { title: "Opening", startMs: 0 },
    { title: "Chapter 2", startMs: 1000 },
    { title: "Chapter 3", startMs: 3000 },
  ]);
  assert.equal(reply.files.length, 1);
  const [whole] = reply.files;
  assert.equal(whole?.key, "whole");
  assert.equal(whole?.role, "whole");
  assert.equal(await (await open(whole?.body)).text(), "m4b-bytes");
});

test("ZIP parts reach the host as archives, other parts as audio", async () => {
  const cdn = "https://cdn.example";
  fake = installFake((seen) => {
    if (seen.path === DOWNLOAD_MANIFEST_PATH) {
      // The server ignored format=m4b and answered with ZIPs.
      return {
        parts: [{ url: `${cdn}/part1.zip?sig=a`, size_bytes: 3 }, { url: `${cdn}/part2.mp3` }],
        tracks: TRACKS,
      };
    }
    if (new URL(seen.url).origin === cdn) {
      // Another CDN never sees the token.
      assert.equal(seen.headers["authorization"], undefined);
      return new Response(seen.path);
    }
    return undefined;
  });
  const reply = await fetchTitle(BASE, fetchParams(), "m4b");
  assert.deepEqual(
    reply.files.map((f) => [f.key, f.role, f.size]),
    [
      ["part-0001", "archive", 3],
      ["part-0002", "part", undefined],
    ],
  );
  assert.equal(await (await open(reply.files[0]?.body)).text(), "/part1.zip");
  assert.equal(fake.paths().filter((p) => p === DOWNLOAD_MANIFEST_PATH).length, 1);
});

test("the packaged M4B stands in when the manifest has neither", async () => {
  const packaged = PACKAGED_M4B_PATH.replace("{isbn}", "9781234567890");
  fake = installFake((seen) => {
    if (seen.path === DOWNLOAD_MANIFEST_PATH) {
      return seen.query.get("format") === "m4b"
        ? { parts: [{ url: "https://dl.libro.fm/a.mp3" }] }
        : { parts: [{ url: "https://dl.libro.fm/p.zip" }], tracks: TRACKS };
    }
    if (seen.path === packaged) return { m4b_url: "https://dl.libro.fm/packaged.m4b" };
    return undefined;
  });
  const reply = await fetchTitle(BASE, fetchParams(), "m4b");
  assert.deepEqual(
    reply.files.map((f) => f.key),
    ["whole"],
  );
  assert.equal(reply.chapters.length, 3);
});

test("a failed m4b manifest falls back to the packaged M4B without chapters", async () => {
  const packaged = PACKAGED_M4B_PATH.replace("{isbn}", "9781234567890");
  fake = installFake((seen) => {
    if (seen.path === DOWNLOAD_MANIFEST_PATH) return json({}, 500);
    if (seen.path === packaged) return { m4b_url: "https://dl.libro.fm/packaged.m4b" };
    return undefined;
  });
  const reply = await fetchTitle(BASE, fetchParams(), "m4b");
  assert.deepEqual(
    reply.files.map((f) => f.role),
    ["whole"],
  );
  assert.deepEqual(reply.chapters, []);
});

test("without any M4B the ZIP manifest's parts are fetched", async () => {
  for (const missing of [json({}, 404), json({}), new Response(" "), { m4b_url: "" }]) {
    fake = installFake((seen) => {
      if (seen.path === DOWNLOAD_MANIFEST_PATH) {
        return seen.query.get("format") === "m4b"
          ? { parts: [] }
          : { parts: [{ url: "https://dl.libro.fm/p.zip" }] };
      }
      return missing instanceof Response ? missing.clone() : missing;
    });
    const reply = await fetchTitle(BASE, fetchParams(), "m4b");
    assert.deepEqual(
      reply.files.map((f) => f.role),
      ["archive"],
    );
    fake.restore();
    fake = undefined;
  }
});

test("the zip container skips the M4B entirely", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.path, DOWNLOAD_MANIFEST_PATH);
    assert.equal(seen.query.get("format"), null);
    return { parts: [{ url: "https://dl.libro.fm/p.zip" }] };
  });
  const config = new TextEncoder().encode(JSON.stringify({ container: "zip" }));
  const reply = await fetchTitle(BASE, fetchParams(), container({ container: " MP3 " }));
  assert.equal(reply.files[0]?.role, "archive");
  assert.equal(container({}), "m4b");
  assert.equal(container({ container: "parts" }), "zip");
  assert.equal(container({ container: 4 }), "m4b");
  assert.ok(config.length > 0);
});

test("fetch failures name what went wrong", async () => {
  const signedOut: Partial<FetchTitleParams> = fetchParams();
  delete signedOut.credentials;
  await assert.rejects(fetchTitle(BASE, signedOut as FetchTitleParams, "m4b"), {
    code: "unauthorized",
  });
  fake = installFake(() => ({ parts: [] }));
  await assert.rejects(fetchTitle(BASE, fetchParams(), "zip"), { code: "not_found" });
  fake.restore();
  fake = installFake(() => ({ parts: [{ size_bytes: 1 }] }));
  await assert.rejects(fetchTitle(BASE, fetchParams(), "zip"), { code: "unavailable" });
  fake.restore();
  fake = installFake(() => ({ parts: {} }));
  await assert.rejects(fetchTitle(BASE, fetchParams(), "zip"), { code: "unavailable" });
  fake.restore();
  fake = installFake(() => "manifest");
  await assert.rejects(fetchTitle(BASE, fetchParams(), "zip"), { code: "unavailable" });
  fake.restore();
  fake = installFake((seen) =>
    seen.path === DOWNLOAD_MANIFEST_PATH ? { parts: [] } : json({}, 503),
  );
  await assert.rejects(fetchTitle(BASE, fetchParams(), "m4b"), /packaged_m4b failed \(503\)/);
  fake.restore();
  // A rate limit anywhere reaches the host.
  fake = installFake(() => json({}, 429));
  await assert.rejects(fetchTitle(BASE, fetchParams(), "m4b"), { code: "rate_limited" });
  fake.restore();
  const packaged = PACKAGED_M4B_PATH.replace("{isbn}", "9781234567890");
  fake = installFake((seen: Seen) => {
    if (seen.path === packaged) return { m4b_url: "https://dl.libro.fm/x.m4b" };
    return seen.query.get("format") === "m4b" ? { parts: [] } : json({}, 429);
  });
  await assert.rejects(fetchTitle(BASE, fetchParams(), "m4b"), { code: "rate_limited" });
});

test("a resumed part asks for the bytes it lacks", async () => {
  fake = installFake((seen) => {
    if (seen.path === DOWNLOAD_MANIFEST_PATH)
      return { parts: [{ url: "https://dl.libro.fm/p.zip" }] };
    assert.equal(seen.headers["range"], "bytes=5-");
    return new Response("rest", { status: 206 });
  });
  const reply = await fetchTitle(
    BASE,
    fetchParams({ resume: [{ key: "part-0001", offset: 5 }] } as Partial<FetchTitleParams>),
    "zip",
  );
  assert.equal(reply.files[0]?.startOffset, 5);
  assert.equal((await open(reply.files[0]?.body)).status, 206);
});

test("chapter markers add up track lengths", () => {
  assert.deepEqual(chaptersFromTracks([]), []);
  assert.deepEqual(chaptersFromTracks([{ durationMs: 5, chapterTitle: "" }, { durationMs: 1 }]), [
    { title: "Chapter 1", startMs: 0 },
    { title: "Chapter 2", startMs: 5 },
  ]);
});

test("only Libro.fm hosts carry the token", () => {
  assert.ok(isLibroHost("https://libro.fm/x"));
  assert.ok(isLibroHost("https://dl.LIBRO.fm/x"));
  assert.ok(!isLibroHost("https://evil-libro.fm/x"));
  assert.ok(!isLibroHost("https://libro.fm.evil.test/x"));
  assert.ok(!isLibroHost("ftp://libro.fm/x"));
  assert.ok(!isLibroHost("not a url"));
});
