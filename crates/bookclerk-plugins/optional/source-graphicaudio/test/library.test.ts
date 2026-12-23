/**
 * Sign-in, library scans (with and without the `SCAN_STATE` database) and
 * streamed downloads over each access path against a fake store, ported
 * from the native guest's wiremock tests.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { TEST_DATABASE_PROFILES, createTestDatabase } from "@bookclerk/plugin-sdk/testkit";
import type { FetchTitleParams, LoginParams, ScanParams } from "@bookclerk/plugin-sdk/workerd";

import { scanDeltaMigrationsFor } from "../node_modules/@bookclerk/plugin-sdk/dist/scan-delta.js";
import type { GraphicAudioAuth } from "../src/library.ts";
import { ACCESS, STORE, html, installFake, json, type FakeStore, type Seen } from "./fake-ga.ts";

const {
  access,
  accessBaseUrl,
  container,
  fetchTitle,
  gaDate,
  libraryScanBook,
  login,
  prefersHi,
  productScanBook,
  readAuth,
  runningTimeMinutes,
  runningTimeSeconds,
  scan,
  storeBaseUrl,
} = await import("../src/library.ts");
const { LINKS_PATH, LOGIN_PATH, PRODUCTS_PATH, USER_AGENT_VALUE } =
  await import("../src/client.ts");
const { BROWSER_UA } = await import("../src/magento.ts");

/** The fake of the running test. */
let fake: FakeStore | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** Settings pointing at the fakes. */
const CONFIG = { base_url: ACCESS, store_url: STORE };

/** A stored account the way the host keeps it. */
const AUTH: GraphicAudioAuth = {
  token: "",
  client_id: "bookclerk-test",
  email: "u@ex.com",
  marketplace: "us",
  password: "pw",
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
 * @param auth - The stored credentials.
 * @returns The params.
 */
function scanParams(over: Partial<ScanParams> = {}, auth: unknown = AUTH): ScanParams {
  return {
    pluginDataDir: "",
    accountId: AUTH.email,
    pageSize: 0,
    importEpisodes: false,
    importPlusTitles: false,
    credential: { accountId: AUTH.email, credentials: blob(auth), refreshKeptElsewhere: false },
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
    titleId: "99",
    credentials: blob(),
    sourceConfig: { schemaVersion: 1, mediaType: "application/json", payload: new Uint8Array() },
    fetch: { widevine: false, xheAac: false, downloadCover: true, downloadPdf: false },
    refreshKeptElsewhere: false,
    resume: [],
    ...over,
  } as FetchTitleParams;
}

/**
 * Opens a streamed file's body.
 *
 * @param body - The file's lazy body.
 * @returns The response.
 */
async function open(body: unknown): Promise<Response> {
  return (await (body as () => Promise<Response>)()) as Response;
}

/**
 * A fake Magento sign-in that sets a session cookie, then hands other
 * requests to `rest`.
 *
 * @param rest - Answers for other requests.
 * @param password - The password the store accepts.
 * @returns A handler.
 */
function magento(rest: (seen: Seen) => unknown, password = "pw"): (seen: Seen) => unknown {
  return (seen) => {
    if (seen.path === "/customer/account/login/") {
      return html('<input name="form_key" type="hidden" value="fk123"/>', 200, [
        ["set-cookie", "PHPSESSID=pre; Path=/; HttpOnly"],
      ]);
    }
    if (seen.path === "/customer/account/loginPost/") {
      assert.equal(seen.method, "POST");
      const form = new URLSearchParams(seen.body);
      assert.equal(form.get("form_key"), "fk123");
      const ok = form.get("login[password]") === password;
      return new Response(null, {
        status: 302,
        headers: [
          ["location", ok ? "/customer/account/" : "/customer/account/login/"],
          ["set-cookie", `PHPSESSID=${ok ? "signed" : "anon"}; Path=/; Secure`],
        ],
      });
    }
    if (seen.path === "/customer/account/") {
      return seen.headers["cookie"]?.includes("PHPSESSID=signed")
        ? html('<a href="/customer/account/logout/">Log Out</a> My Account')
        : html('<form action="/customer/account/login/">');
    }
    return rest(seen);
  };
}

test("a device sign-in registers a slot and keeps the token", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.method, "POST");
    assert.equal(seen.url, `${ACCESS}${LOGIN_PATH}`);
    assert.equal(seen.headers["user-agent"], USER_AGENT_VALUE);
    const form = new URLSearchParams(seen.body);
    assert.equal(form.get("username"), "u@ex.com");
    assert.equal(form.get("password"), "secret");
    assert.match(form.get("client_id") ?? "", /^bookclerk-[0-9a-f-]{36}$/);
    return { Token: "tok-1" };
  });
  const result = await login(
    { ...CONFIG, access: "device" },
    loginParams({ email: " u@ex.com ", password: "secret", marketplace: "US", label: "Mine" }),
  );
  assert.equal(result.account.accountId, "u@ex.com");
  assert.equal(result.account.source, "graphicaudio");
  assert.equal(result.account.marketplace, "us");
  assert.equal(result.account.label, "Mine");
  const auth = readAuth(result.credentials ?? new Uint8Array());
  assert.equal(auth.token, "tok-1");
  assert.equal(auth.password, "secret");
  assert.equal(auth.label, "Mine");
});

test("a device sign-in reports the store's refusal and its throttle", async () => {
  const cfg = { ...CONFIG, access: "app" };
  const creds = loginParams({ email: "e", password: "p" });
  fake = installFake(() => json({ message: "Too many devices" }, 403));
  await assert.rejects(login(cfg, creds), /Too many devices/);
  fake.restore();
  fake = installFake(() => new Response("plain refusal", { status: 401 }));
  await assert.rejects(login(cfg, creds), /plain refusal/);
  fake.restore();
  fake = installFake(() => ({ token: "" }));
  await assert.rejects(login(cfg, creds), /missing token/);
  fake.restore();
  fake = installFake(() => new Response("<html>", { status: 200 }));
  await assert.rejects(login(cfg, creds), /not JSON/);
  fake.restore();
  fake = installFake(() => json({}, 429, { "retry-after": "7" }));
  await assert.rejects(login(cfg, creds), (err) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "rate_limited");
    assert.deepEqual(err.details, { retryAfterMs: 7000 });
    return true;
  });
});

test("a web sign-in checks the password with the store and keeps it sealed", async () => {
  fake = installFake(magento(() => undefined));
  const result = await login(CONFIG, loginParams({ email: "u@ex.com", password: "pw" }));
  const auth = readAuth(result.credentials ?? new Uint8Array());
  assert.equal(auth.token, "");
  assert.equal(auth.password, "pw");
  assert.equal(auth.marketplace, "us");
  assert.equal(result.account.label, "u@ex.com");
  const posted = fake.seen.find((s) => s.path === "/customer/account/loginPost/");
  assert.equal(posted?.headers["cookie"], "PHPSESSID=pre");
  assert.equal(posted?.headers["user-agent"], BROWSER_UA);
  await assert.rejects(login(CONFIG, loginParams({ email: "u@ex.com", password: "wrong" })), {
    code: "unauthorized",
  });
  await assert.rejects(login(CONFIG, loginParams({ password: "pw" })), { code: "unauthorized" });
  await assert.rejects(login(CONFIG, loginParams({ email: "e" })), { code: "unauthorized" });
});

test("credentials from the native guest still read; others are refused", () => {
  const auth = readAuth(blob({ client_id: "c", email: "e@x" }));
  assert.deepEqual(auth, { token: "", client_id: "c", email: "e@x", marketplace: "us" });
  assert.throws(() => readAuth(new Uint8Array([0xff])), { code: "unauthorized" });
  assert.throws(() => readAuth(blob({ token: "t" })), { code: "unauthorized" });
});

test("settings pick the access path, origins and preferences", () => {
  assert.equal(access(undefined), "web");
  assert.equal(access({ access: " ZIP " }), "zip");
  assert.equal(access({ access: "api" }), "device");
  assert.equal(access({ access: "player" }), "web");
  assert.equal(
    accessBaseUrl({ access_base_url: "https://a.test/access//" }),
    "https://a.test/access",
  );
  assert.equal(accessBaseUrl({ base_url: " " }), "https://www.graphicaudio.net/access");
  assert.equal(storeBaseUrl({ store_base_url: "https://s.test/" }), "https://s.test");
  assert.equal(storeBaseUrl({ store_url: 5 }), "https://www.graphicaudio.net");
  assert.equal(prefersHi({ bitrate: "LOW" }), false);
  assert.equal(prefersHi({}), true);
  assert.equal(container({ container: "flac" }), "flac");
  assert.equal(container({ container: "ogg" }), "auto");
});

test("access app dates and running times read as the app writes them", () => {
  assert.equal(gaDate("1700000000"), "2023-11-14T22:13:20Z");
  assert.equal(gaDate("12"), undefined);
  assert.equal(gaDate("2024-01-02T03:04:05+01:00"), "2024-01-02T02:04:05Z");
  assert.equal(gaDate("2024-02-30"), undefined);
  assert.equal(gaDate("2024-2-3"), "2024-02-03T00:00:00Z");
  assert.equal(gaDate("12/25/2020"), "2020-12-25T00:00:00Z");
  assert.equal(gaDate("soon"), undefined);
  assert.equal(runningTimeMinutes("10 hrs 30 mins"), 630);
  assert.equal(runningTimeMinutes("10 hrs"), 600);
  assert.equal(runningTimeMinutes("lots hrs"), undefined);
  assert.equal(runningTimeMinutes("10:30"), 630);
  assert.equal(runningTimeMinutes("x:30"), undefined);
  assert.equal(runningTimeMinutes(" 630 "), 630);
  assert.equal(runningTimeMinutes("-5"), undefined);
  // The live API's form: a scan row lists whole minutes.
  assert.equal(runningTimeMinutes("4:29:11"), 269);
  assert.equal(runningTimeMinutes("0:59:59"), 59);
});

test("a running time keeps its seconds", () => {
  assert.equal(runningTimeSeconds("4:29:11"), 16_151);
  assert.equal(runningTimeSeconds("0:45:59"), 2_759);
  assert.equal(runningTimeSeconds("0:00:07"), 7);
  assert.equal(runningTimeSeconds("10:30"), 37_800);
  assert.equal(runningTimeSeconds("10 hrs 30 mins"), 37_800);
  assert.equal(runningTimeSeconds("630"), 37_800);
  // Seconds that do not read leave the minutes.
  for (const raw of ["1:02:", "1:02:60", "1:02:-5", "1:02:x", "1:02:1.5", "1:02:003"]) {
    assert.equal(runningTimeSeconds(raw), 3_720, raw);
  }
  for (const raw of ["", ":", "::", "x:02:03", "1:x:03", "-1:00:03", "9999999999:00:00"]) {
    assert.equal(runningTimeSeconds(raw), undefined, raw);
  }
});

test("scan rows are dramatisations", () => {
  const row = productScanBook(
    {
      id: "ga-1",
      title: "Part 1",
      productName: "Red Rising",
      author: "Pierce Brown",
      series: "Red Rising",
      episode: "1",
      genre: "Science Fiction",
      runningTime: "5 hrs",
      purchasedDate: "1700000000",
      releaseDate: "2020-01-01",
    },
    "acct",
    "us",
  );
  assert.equal(row.expressionKind, "dramatisation");
  assert.equal(row.publisher, "GraphicAudio");
  assert.equal(row.subtitle, "Part 1");
  assert.deepEqual(row.credits, [{ name: "Pierce Brown", role: "author", level: "roleDefault" }]);
  assert.deepEqual(row.seriesEntries, [{ name: "Red Rising", position: "1" }]);
  assert.equal(row.purchasedAt, "2023-11-14T22:13:20Z");
  assert.equal(row.publishedAt, "2020-01-01T00:00:00Z");
  assert.equal(row.lengthMinutes, 300n);
  assert.deepEqual(row.genres, [{ path: [{ name: "Science Fiction" }] }]);
  const card = libraryScanBook(
    { productId: "ga-2", title: " ", listenPath: undefined, coverUrl: undefined },
    "acct",
    "us",
  );
  assert.equal(card.title, "GraphicAudio ga-2");
  assert.ok(!("coverUrl" in card));
  assert.equal(
    libraryScanBook(
      { productId: "4", title: "T", listenPath: undefined, coverUrl: "https://ga.example/c.jpg" },
      "a",
      "us",
    ).coverUrl,
    "https://ga.example/c.jpg",
  );
  assert.equal(
    libraryScanBook(
      { productId: "3", title: "Named", listenPath: undefined, coverUrl: undefined },
      "a",
      "us",
    ).title,
    "Named",
  );
});

/** Access App products: one owned title and one sample. */
const PRODUCTS = [
  { Id: 1, Type: "owned", ProductName: "Volume 1", Series: "Red Rising", Author: "Pierce Brown" },
  { Id: "2", Type: "Sample", ProductName: "Free Sample" },
  { Type: "owned" },
];

test("a device scan lists owned titles, samples only when the setting asks", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.url, `${ACCESS}${PRODUCTS_PATH}`);
    assert.equal(seen.headers["authorization"], "tok");
    return PRODUCTS;
  });
  const auth = { ...AUTH, token: "tok" };
  const page = await scan({ ...CONFIG, access: "device" }, scanParams({}, auth), undefined);
  assert.deepEqual(
    page.books.map((b) => [b.productId, b.title]),
    [["1", "Red Rising Volume 1"]],
  );
  // A token and no password kept scans through the app whatever the access.
  const { password: _unused, ...tokenOnly } = auth;
  // Membership imports do not bring samples; only `import_samples` does.
  const plus = await scan(CONFIG, scanParams({ importPlusTitles: true }, tokenOnly), undefined);
  assert.equal(plus.books.length, 1);
  const all = await scan({ ...CONFIG, import_samples: true }, scanParams({}, tokenOnly), undefined);
  assert.deepEqual(
    all.books.map((b) => [b.productId, b.entitlement]),
    [
      ["1", "purchase"],
      ["2", "free"],
    ],
  );
});

test("a web scan signs in and lists the Browser Player library", async () => {
  fake = installFake(
    magento((seen) => {
      assert.equal(seen.path, "/library/index/content_library");
      assert.equal(seen.headers["x-requested-with"], "XMLHttpRequest");
      assert.match(seen.headers["cookie"] ?? "", /PHPSESSID=signed/);
      return html(`<table>
        <tr class="my-library-item" data-product-id="5273"><td><a href="/library/player/listen/title/demo-book/">Play</a></td></tr>
        <tr data-product-id="5274"><td class="product-name">Card Title</td></tr>
        <tr data-product-id="5273"></tr></table>`);
    }),
  );
  const page = await scan(CONFIG, scanParams(), undefined);
  assert.deepEqual(
    page.books.map((b) => [b.productId, b.title]),
    [
      ["5273", "demo book"],
      ["5274", "Card Title"],
    ],
  );
});

test("a scan needs the account's credentials and, for the store, its password", async () => {
  await assert.rejects(scan(CONFIG, scanParams({ accountId: "other" }), undefined), {
    code: "unauthorized",
  });
  const { password: _unused, ...noPassword } = AUTH;
  await assert.rejects(
    scan(CONFIG, scanParams({}, noPassword), undefined),
    /reconnect the account/,
  );
});

for (const profile of TEST_DATABASE_PROFILES) {
  test(`a second scan sends only changes (${profile})`, async () => {
    const db = await createTestDatabase({
      profile,
      migrations: scanDeltaMigrationsFor("SCAN_STATE"),
    });
    try {
      let products: unknown[] = PRODUCTS.slice(0, 1);
      fake = installFake(() => products);
      const cfg = { ...CONFIG, access: "device" };
      const auth = { ...AUTH, token: "tok" };
      const first = await scan(cfg, scanParams({}, auth), db.binding);
      assert.equal(first.books.length, 1);
      const again = await scan(cfg, scanParams({ syncToken: first.syncToken }, auth), db.binding);
      assert.equal(again.books.length, 0);
      products = [];
      const gone = await scan(cfg, scanParams({ syncToken: again.syncToken }, auth), db.binding);
      assert.deepEqual(gone.removed, ["1"]);
    } finally {
      await db.close();
    }
  });
}

test("a device fetch streams the preferred bitrate with the app's agent", async () => {
  fake = installFake((seen) => {
    if (seen.path.endsWith(LINKS_PATH)) {
      assert.equal(seen.query.get("product"), "99");
      return { Hi: "https://media.ga.test/hi.mp3", Lo: "https://media.ga.test/lo.mp3" };
    }
    assert.equal(seen.headers["user-agent"], USER_AGENT_VALUE);
    return new Response(seen.path);
  });
  const params = fetchParams({ credentials: blob({ ...AUTH, token: "tok" }) });
  const reply = await fetchTitle({ ...CONFIG, access: "device", bitrate: "lo" }, params);
  assert.equal(reply.files[0]?.key, "part-0001");
  assert.equal(reply.files[0]?.role, "part");
  assert.equal(await (await open(reply.files[0]?.body)).text(), "/lo.mp3");
  fake.restore();
  fake = installFake(() => ({ Hi: "", Lo: 5 }));
  await assert.rejects(fetchTitle({ ...CONFIG, access: "device" }, params), { code: "not_found" });
  fake.restore();
  fake = installFake(() => new Response("[]", { status: 500 }));
  await assert.rejects(fetchTitle({ ...CONFIG, access: "device" }, params), {
    code: "unavailable",
  });
  await assert.rejects(
    fetchTitle({ ...CONFIG, access: "device" }, fetchParams({ credentials: blob() })),
    { code: "unauthorized" },
  );
});

test("a web fetch opens the player page and streams with its cookies", async () => {
  fake = installFake(
    magento((seen) => {
      if (seen.path === "/library/index/content_library") {
        return html(
          '<tr data-product-id="5273"><a href="/library/player/listen/title/demo-book/">Play</a></tr>',
        );
      }
      if (seen.path === "/library/player/listen/title/demo-book/") {
        return html(
          '<audio id="audio-player" src="https://media.ga.test/media/hi.m4b?sig=1"></audio>',
          200,
          [["set-cookie", "CloudFront-Policy=abc; Domain=.ga.test; Path=/media"]],
        );
      }
      if (seen.url.startsWith("https://media.ga.test/")) {
        assert.equal(seen.headers["cookie"], "CloudFront-Policy=abc");
        assert.equal(seen.headers["user-agent"], BROWSER_UA);
        return new Response("ftypM4B");
      }
      return undefined;
    }),
  );
  const reply = await fetchTitle(CONFIG, fetchParams({ titleId: "5273" }));
  assert.equal(reply.files[0]?.role, "whole");
  assert.equal(reply.files[0]?.key, "whole");
  assert.equal(await (await open(reply.files[0]?.body)).text(), "ftypM4B");
  fake.restore();
  fake = installFake(
    magento((seen) =>
      seen.path === "/library/index/content_library"
        ? html('<tr data-product-id="1"><a href="/library/player/listen/id/1/">Play</a></tr>')
        : html("<p>no player</p>"),
    ),
  );
  await assert.rejects(fetchTitle(CONFIG, fetchParams({ titleId: "1" })), /no audio src/);
  await assert.rejects(fetchTitle(CONFIG, fetchParams({ titleId: "2" })), { code: "not_found" });
  await assert.rejects(
    fetchTitle(CONFIG, { ...fetchParams(), credentials: undefined } as unknown as FetchTitleParams),
    {
      code: "unauthorized",
    },
  );
});

/** My Downloadable Products with an M4B and an MP3 row for one title. */
const DOWNLOADABLE = `<html><title>My Downloadable Products</title><table>
  <tr><td><strong class="product-name">Owned Title</strong>
    <a href="${STORE}/downloadable/download/link/id/MP3/" class="action download">MP3 Zip Download</a></td>
    <td>Available</td><td>2</td></tr>
  <tr><td><strong class="product-name">Owned Title</strong>
    <a href="/downloadable/download/link/id/M4B/" class="action download">M4B Zip Download</a></td>
    <td>Available</td><td>1</td></tr>
  </table></html>`;

test("a zip fetch spends one attempt and hands the host the archive", async () => {
  fake = installFake(
    magento((seen) => {
      if (seen.path === PRODUCTS_PATH.replace(/^/, "/access")) {
        return [{ Id: "99", Type: "owned", ProductName: "Owned Title" }];
      }
      if (seen.path === "/downloadable/customer/products/") return html(DOWNLOADABLE);
      if (seen.path === "/downloadable/download/link/id/MP3/") {
        return new Response(null, { status: 307, headers: { location: "/cdn/book.zip" } });
      }
      if (seen.path === "/cdn/book.zip") return new Response("PK-zip");
      return undefined;
    }),
  );
  const params = fetchParams({ credentials: blob({ ...AUTH, token: "tok" }) });
  const reply = await fetchTitle({ ...CONFIG, access: "zip", container: "mp3" }, params);
  assert.deepEqual(
    reply.files.map((f) => [f.key, f.role]),
    [["archive", "archive"]],
  );
  assert.equal(await (await open(reply.files[0]?.body)).text(), "PK-zip");
  assert.equal(fake.seen.filter((s) => s.path.includes("/link/id/")).length, 1);
});

test("a zip fetch without a token takes the title from the library", async () => {
  fake = installFake(
    magento((seen) => {
      if (seen.path === "/library/index/content_library") {
        return html(
          '<tr data-product-id="99"><a href="/library/player/listen/title/owned-title/">Play</a></tr>',
        );
      }
      if (seen.path === "/downloadable/customer/products/") return html(DOWNLOADABLE);
      if (seen.path === "/downloadable/download/link/id/M4B/") return new Response("direct");
      return undefined;
    }),
  );
  const reply = await fetchTitle({ ...CONFIG, access: "zip" }, fetchParams());
  assert.equal(await (await open(reply.files[0]?.body)).text(), "direct");
  await assert.rejects(fetchTitle({ ...CONFIG, access: "zip" }, fetchParams({ titleId: "1" })), {
    code: "not_found",
  });
});

test("a zip fetch with no matching row, or an expired session, says so", async () => {
  fake = installFake(
    magento((seen) => {
      if (seen.path.startsWith("/access")) return json({}, 500);
      if (seen.path === "/library/index/content_library") {
        return html(
          '<tr data-product-id="99"><td class="product-name">Another Title Entirely</td></tr>',
        );
      }
      if (seen.path === "/downloadable/customer/products/") return html(DOWNLOADABLE);
      return undefined;
    }),
  );
  const params = fetchParams({ credentials: blob({ ...AUTH, token: "tok" }) });
  await assert.rejects(fetchTitle({ ...CONFIG, access: "zip" }, params), /attempts left/);
  fake.restore();
  fake = installFake(
    magento((seen) => {
      if (seen.path === "/library/index/content_library") {
        return html('<tr data-product-id="99"><td class="product-name">Owned Title</td></tr>');
      }
      return html('<a href="/customer/account/login/">Sign in</a>');
    }),
  );
  await assert.rejects(fetchTitle({ ...CONFIG, access: "zip" }, fetchParams()), {
    code: "unauthorized",
  });
});
