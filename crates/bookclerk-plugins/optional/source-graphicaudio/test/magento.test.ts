/**
 * The Magento session's cookie jar, its page readers and its failure
 * paths, ported from the native guest's unit tests.
 */

import "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { STORE, html, installFake, type FakeStore } from "./fake-ga.ts";

const {
  CookieJar,
  MagentoClient,
  extractAudioSrc,
  extractFormKey,
  findPlayerListenUrl,
  formatRank,
  fullSizeImage,
  parseDownloadableProducts,
  parseLibraryItems,
  remainingFromText,
  selectDownloadable,
  titleFromListenPath,
} = await import("../src/magento.ts");

/** The fake of the running test. */
let fake: FakeStore | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

test("the jar sends each cookie only where and while it applies", () => {
  const jar = new CookieJar();
  const at = new URL("https://www.ga.test/customer/account/login/");
  const now = 1_000_000;
  jar.set(at, "session=1; Path=/", now);
  jar.set(at, "scoped=2; Path=/customer", now);
  jar.set(at, "wide=3; Domain=.GA.test; Path=/; Secure", now);
  jar.set(at, "short=4; Path=/; Max-Age=10", now);
  jar.set(at, "dated=5; Expires=Wed, 01 Jan 2200 00:00:00 GMT", now);
  jar.set(at, "foreign=6; Domain=other.test", now);
  jar.set(at, "=7", now);
  jar.set(at, "novalue", now);
  jar.set(at, " =8", now);
  jar.set(at, "dated=9; Expires=Thu, 01 Jan 1970 00:00:00 GMT", now);
  assert.equal(
    jar.header(new URL("https://www.ga.test/customer/x"), now),
    "session=1; scoped=2; wide=3; short=4",
  );
  assert.equal(
    jar.header(new URL("https://www.ga.test/customerx"), now),
    "session=1; wide=3; short=4",
  );
  assert.equal(jar.header(new URL("http://media.ga.test/a"), now), undefined);
  assert.equal(jar.header(new URL("https://media.ga.test/a"), now), "wide=3");
  assert.equal(jar.header(new URL("https://www.ga.test/"), now + 20_000), "session=1; wide=3");
  jar.set(at, "short=x; Path=/; Max-Age=0", now);
  assert.equal(jar.header(new URL("https://www.ga.test/"), now), "session=1; wide=3");
  // A default path is the request's directory.
  const deep = new CookieJar();
  deep.set(new URL("https://www.ga.test/a/b/c"), "d=1", now);
  assert.equal(deep.header(new URL("https://www.ga.test/a/b/x"), now), "d=1");
  assert.equal(deep.header(new URL("https://www.ga.test/a/x"), now), undefined);
});

test("downloadable rows read their title, attempts and format", () => {
  const rows = parseDownloadableProducts(`<table><tr>
    <td>1001</td><td>7/23/26</td>
    <td><strong class="product-name">Red Rising: Sons of Ares Volume 1</strong>
    <a href="https://www.graphicaudio.net/downloadable/download/link/id/ABC/" class="action download">M4B Zip Download, Listen with Access App</a></td>
    <td>Available</td><td>3</td></tr></table>`);
  rows.push(
    ...parseDownloadableProducts(
      '<a href="/downloadable/download/link/id/NOTITLE/">FLAC</a><a href="">x</a>',
    ),
  );
  assert.equal(rows.length, 2);
  assert.equal(rows[0]?.title, "Red Rising: Sons of Ares Volume 1");
  assert.equal(rows[0]?.remaining, 3);
  assert.equal(rows[0]?.status, "Available");
  assert.equal(rows[1]?.title, "");
  assert.equal(rows[1]?.remaining, undefined);
  assert.equal(remainingFromText("Available 99 then 4"), 4);
  assert.equal(remainingFromText("no word"), undefined);
  assert.equal(remainingFromText("available but nothing"), undefined);
  assert.equal(formatRank("auto", "FLAC Zip"), 2);
  assert.equal(formatRank("auto", "WAV"), 3);
  assert.equal(formatRank("flac", "FLAC Zip"), 0);
  assert.equal(formatRank("flac", "MP3 Zip"), 10);
  const row = (title: string, optionLabel: string, remaining?: number) => ({
    title,
    optionLabel,
    downloadUrl: optionLabel,
    remaining,
    status: "",
  });
  const choices = [row("Book", "MP3 Zip"), row("Book", "M4B Zip"), row("Book", "FLAC", 0)];
  assert.equal(selectDownloadable(choices, "Book", "auto")?.optionLabel, "M4B Zip");
  assert.equal(selectDownloadable(choices, "book", "mp3")?.optionLabel, "MP3 Zip");
  assert.equal(selectDownloadable(choices, "Other", "auto"), undefined);
});

test("a scaled product image names its original", () => {
  const base = "https://www.graphicaudio.net/media/catalog/product";
  const hash = "580bce3b044d0b0a78a636a27ee66f51";
  assert.equal(fullSizeImage(`${base}/cache/${hash}/w/a/w.jpg`), `${base}/w/a/w.jpg`);
  for (const other of [
    `${base}/w/a/w.jpg`,
    `${base}/cache/small/w/a/w.jpg`,
    `https://cdn.test/cache/${hash}/w.jpg`,
  ]) {
    assert.equal(fullSizeImage(other), other);
  }
});

test("library and player pages give titles, listen links and streams", () => {
  const card = `<tr class="my-library-item" data-product-id="5273">
    <td><a href="/library/player/listen/title/red-rising-sons-of-ares-volume-1/">Play</a></td></tr>`;
  assert.equal(
    findPlayerListenUrl(card, "5273"),
    "/library/player/listen/title/red-rising-sons-of-ares-volume-1/",
  );
  assert.equal(
    findPlayerListenUrl(card, "1"),
    "/library/player/listen/title/red-rising-sons-of-ares-volume-1/",
  );
  assert.equal(findPlayerListenUrl("<p>none</p>", "1"), undefined);
  assert.deepEqual(parseLibraryItems(card)[0]?.title, "red rising sons of ares volume 1");
  assert.equal(parseLibraryItems(card)[0]?.coverUrl, undefined);
  const pictured = `<div data-product-id="1"><img src="https://ga.example/placeholder.jpg">
    <img src="data:image/gif;base64,AA" data-src=" https://ga.example/ares.jpg "></div>`;
  assert.equal(parseLibraryItems(pictured)[0]?.coverUrl, "https://ga.example/ares.jpg");
  assert.equal(titleFromListenPath("/library/player/listen/title//"), undefined);
  assert.equal(titleFromListenPath("/elsewhere"), undefined);
  assert.equal(
    extractAudioSrc(
      '<audio id="audio-player" src="/rel" data-src="https://media.graphicaudio.net/app-high/x_hi.m4a">',
    ),
    "https://media.graphicaudio.net/app-high/x_hi.m4a",
  );
  assert.equal(
    extractAudioSrc("var u = 'https://media.graphicaudio.net/a/b.m4a';"),
    "https://media.graphicaudio.net/a/b.m4a",
  );
  assert.equal(
    extractAudioSrc("tail http://media.graphicaudio.net/end"),
    "http://media.graphicaudio.net/end",
  );
  assert.equal(extractAudioSrc("<p>nothing</p>"), undefined);
  assert.equal(extractFormKey('<input name="form_key" value=" ">'), undefined);
});

test("the client refuses bad links, failed pages and endless redirects", async () => {
  const client = new MagentoClient(`${STORE}/`);
  assert.throws(() => client.url("http://[bad"), { code: "unavailable" });
  fake = installFake(() => html("down", 503));
  await assert.rejects(client.login("e", "p"), /login page failed/);
  fake.restore();
  fake = installFake(() => html("<p>no key</p>"));
  await assert.rejects(client.login("e", "p"), /missing form_key/);
  fake.restore();
  fake = installFake((seen) =>
    seen.path === "/customer/account/login/"
      ? html('<input name="form_key" value="k">')
      : html("no", 500),
  );
  await assert.rejects(client.login("e", "p"), { code: "unauthorized" });
  fake.restore();
  fake = installFake(
    (seen) => new Response(null, { status: 302, headers: { location: seen.path } }),
  );
  await assert.rejects(client.send("/loop"), /too many times/);
  fake.restore();
  fake = installFake(() => new Response(null, { status: 302 }));
  await assert.rejects(
    client.resolveDownloadUrl("/downloadable/download/link/id/X/"),
    /missing Location/,
  );
  fake.restore();
  fake = installFake(() => html("gone", 410));
  await assert.rejects(
    client.resolveDownloadUrl("/downloadable/download/link/id/X/"),
    /failed \(410\)/,
  );
  await assert.rejects(client.listLibrary(), /content_library failed/);
  fake.restore();
  fake = installFake((seen) =>
    seen.path === "/library/index/content_library"
      ? html('<tr data-product-id="1"><a href="/library/player/listen/title/x/">P</a></tr>')
      : html("err", 500),
  );
  await assert.rejects(client.playerAudioUrl("1"), /Browser Player page failed/);
});
