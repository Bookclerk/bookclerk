/**
 * The branded HTML from the real React Email renderer, bundled with the
 * guest's own esbuild options (the edge builds the guest ships) and run
 * here, with HTML and MIME snapshots.
 *
 * `UPDATE_SNAPSHOTS=1` rewrites `fixtures/branded.html` and
 * `fixtures/message.eml`, and `fixtures/themed.html`, after a deliberate change to the layout.
 */

import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { test } from "node:test";

import { build } from "esbuild";

import type { NotificationMessage } from "@bookclerk/plugin-sdk/workerd";
import type { BrandedMessageProps } from "@bookclerk/email/components";
import { MARK_IMAGE, markPng } from "@bookclerk/email/mark";
import { BUNDLE_OPTIONS } from "../scripts/bundle-options.ts";
import type { BrandedRenderer, Envelope } from "../src/compose.ts";
import { CLASSIC, READING_ROOM } from "./themes.ts";

/** The bundled modules under test. */
interface Bundle {
  /** The guest's renderer. */
  renderBranded: BrandedRenderer;
  /** The guest's composer. */
  compose: (
    message: NotificationMessage,
    envelope: Envelope,
    render: BrandedRenderer,
  ) => Promise<string>;
  /** The guest's HTML step. */
  htmlBody: (
    message: NotificationMessage,
    sender: string,
    render: BrandedRenderer,
  ) => Promise<{ html: string; branded: boolean }>;
}

const out = await build({
  ...BUNDLE_OPTIONS,
  stdin: {
    contents:
      'export { renderBranded } from "@bookclerk/email/render";\nexport { compose, htmlBody } from "./src/compose.ts";\n',
    resolveDir: new URL("..", import.meta.url).pathname,
    loader: "ts",
  },
  write: false,
});
const { renderBranded, compose, htmlBody } = (await import(
  `data:text/javascript;base64,${Buffer.from(out.outputFiles[0]!.contents).toString("base64")}`
)) as Bundle;

/** A rendered message. */
const MESSAGE: NotificationMessage = {
  notificationId: "n-7",
  notificationType: "invite",
  severity: "info",
  title: "You're invited",
  text: "Pat invited you.\n\nUse the link below.",
  link: "https://library.example.com/claim?t=a&b",
  fields: [{ name: "Library", value: "Home <books>" }],
  alertAction: "none",
  sensitive: true,
  libraryOrigin: "https://library.example.com/",
};

/**
 * Compares `actual` with a snapshot, or rewrites it.
 *
 * @param name - File under `fixtures/`.
 * @param actual - What the code produced.
 */
function snapshot(name: string, actual: string): void {
  const url = new URL(`./fixtures/${name}`, import.meta.url);
  if (process.env["UPDATE_SNAPSHOTS"] === "1") writeFileSync(url, actual);
  assert.equal(
    actual,
    readFileSync(url, "utf8"),
    `${name} changed; rerun with UPDATE_SNAPSHOTS=1 if that is intended`,
  );
}

test("the branded body carries the text, fields, button, logo and footer", async () => {
  const { html, branded } = await htmlBody(MESSAGE, "Riverside Library", renderBranded);
  assert.ok(branded);
  assert.ok(html.toLowerCase().startsWith("<!doctype html"), html.slice(0, 200));
  assert.match(html, /<html[^>]* lang="en"/);
  assert.match(html, /<title>You(&#x27;|&#39;|')re invited<\/title>/);
  assert.ok(html.includes("Pat invited you."));
  assert.ok(html.includes("Use the link below."));
  assert.ok(html.includes("Home &lt;books&gt;"));
  assert.ok(html.includes("Riverside Library"));
  assert.ok(html.includes('src="cid:mark@bookclerk"'));
  assert.ok(html.includes('href="https://bookclerk.app"'));
  assert.ok(html.includes('href="https://library.example.com/"'));
  // The link is a button with a short label; the long URL is only in the href.
  assert.ok(html.includes('href="https://library.example.com/claim?t=a&amp;b"'));
  assert.ok(html.includes("Open Riverside Library"));
  assert.equal(html.split("claim?t=a").length - 1, 1);
  // Nothing is fetched to show it: no web fonts, remote images or scripts.
  assert.ok(!html.includes("fonts.googleapis"));
  assert.ok(!/src="https?:/.test(html), html);
  assert.ok(!/<script/i.test(html));
  assert.ok(!/<link[^>]+stylesheet/i.test(html));
  snapshot("branded.html", html);
});

test("a link the body already holds is not repeated, and invites introduce Bookclerk", async () => {
  const inline: NotificationMessage = {
    ...MESSAGE,
    text: "Open now",
    html: '<p><a href="https://library.example.com/claim?t=a&amp;b">Open</a></p>',
    fields: [],
  };
  const { html } = await htmlBody(inline, "", renderBranded);
  assert.equal(html.split('href="https://library.example.com/claim').length - 1, 1);
  assert.ok(!html.includes("New to Bookclerk?"));
  const invite = await htmlBody(
    { ...MESSAGE, notificationType: "account_invite" },
    "x",
    renderBranded,
  );
  assert.ok(invite.html.includes("New to Bookclerk?"));
  assert.ok(invite.html.includes('href="https://bookclerk.app"'));
});

test("text and host values are escaped", async () => {
  const props: BrandedMessageProps = {
    lang: "en",
    title: "<script>alert(1)</script>",
    preview: "preview <b>",
    paragraphs: ["a <img src=x onerror=alert(1)> b"],
    fields: [{ name: "<n>", value: '"v"' }],
    button: { href: 'https://x.example/?a="b"', text: "<go>" },
    footer: ["plain <tag>", { href: "https://y.example/", text: "<y>" }],
  };
  const html = await renderBranded(props);
  assert.ok(!html.includes("<script>alert"));
  assert.ok(!html.includes("<img src=x"));
  assert.ok(
    !html.includes("<n>") &&
      !html.includes("<go>") &&
      !html.includes("<tag>") &&
      !html.includes("<y>"),
  );
  assert.ok(html.includes("preview &lt;b&gt;"));
});

test("a whole message nests its parts as the native guest did", async () => {
  const envelope: Envelope = {
    from: "Clerk@example.com",
    fromName: "Riverside Library",
    to: ["pat@example.org"],
    destinationId: "p1",
    date: "Mon, 23 Nov 2026 05:00:00 +0000",
    boundary: "=_b",
  };
  const mail = await compose(MESSAGE, envelope, renderBranded);
  // multipart/alternative holds the text and a multipart/related of the
  // HTML and the logo.
  const alternative = mail.indexOf('Content-Type: multipart/alternative; boundary="=_b"');
  const text = mail.indexOf("Content-Type: text/plain; charset=utf-8");
  const related = mail.indexOf("Content-Type: multipart/related;");
  const html = mail.indexOf("Content-Type: text/html; charset=utf-8");
  const image = mail.indexOf("Content-Type: image/png");
  assert.ok(
    alternative > 0 && alternative < text && text < related && related < html && html < image,
    mail.slice(0, 800),
  );
  assert.ok(mail.includes("Content-ID: <mark@bookclerk>"));
  assert.ok(mail.split("\r\n").every((line) => line.length <= 998));
  assert.ok(!/[^\r]\n/.test(mail), "bare LF");
  snapshot("message.eml", mail);
});

test("the classic theme is the look mail has without one", async () => {
  const envelope: Envelope = {
    from: "clerk@example.com",
    fromName: "Riverside Library",
    to: ["pat@example.org"],
    destinationId: "p1",
    date: "Mon, 23 Nov 2026 05:00:00 +0000",
    boundary: "=_b",
  };
  assert.equal(
    await compose(MESSAGE, { ...envelope, theme: CLASSIC }, renderBranded),
    await compose(MESSAGE, envelope, renderBranded),
  );
});

test("a theme restyles every part with inline values only", async () => {
  const mail: string[] = [];
  const envelope: Envelope = {
    from: "clerk@example.com",
    fromName: "Riverside Library",
    to: ["pat@example.org"],
    destinationId: "p1",
    date: "Mon, 23 Nov 2026 05:00:00 +0000",
    boundary: "=_b",
    theme: READING_ROOM,
  };
  const invite: NotificationMessage = { ...MESSAGE, notificationType: "account_invite" };
  let html = "";
  mail.push(
    await compose(invite, envelope, async (props) => {
      html = await renderBranded(props);
      return html;
    }),
  );
  for (const value of [
    READING_ROOM.page,
    READING_ROOM.card,
    READING_ROOM.panel,
    READING_ROOM.text,
    READING_ROOM.mutedText,
    READING_ROOM.accent,
    READING_ROOM.line,
    READING_ROOM.buttonBackground,
    READING_ROOM.buttonText,
    "Palatino",
    "Verdana",
  ])
    assert.ok(html.includes(value), value);
  for (const [name, value] of Object.entries(CLASSIC))
    if (typeof value === "string" && value.startsWith("#"))
      assert.ok(!html.includes(value), `${name} is still classic`);
  assert.ok(!html.includes("var(--"), "mail clients drop CSS variables");
  assert.match(html, /<img[^>]+alt="Elm Street"[^>]+src="cid:mark@bookclerk"/);
  assert.match(html, /width="120"/);
  assert.ok(!mail[0]!.includes("bookclerk.png"));
  assert.ok(mail[0]!.includes('filename="logo.png"'));
  assert.ok(mail[0]!.includes("iVBORw=="), "the logo's own bytes travel with it");
  snapshot("themed.html", html);
});

test("the mark matches the PNG it was made from", () => {
  const png = readFileSync(
    new URL("../../../../../packages/email/assets/mark-64.png", import.meta.url),
  );
  assert.deepEqual(Buffer.from(markPng()), png);
  assert.equal(MARK_IMAGE.contentType, "image/png");
});

test("a patron's own copy carries the one-click unsubscribe headers and footer link", async () => {
  const envelope: Envelope = {
    from: "clerk@example.com",
    fromName: "Riverside Library",
    to: ["pat@example.org"],
    destinationId: "p1",
    date: "Mon, 23 Nov 2026 05:00:00 +0000",
    boundary: "=_b",
  };
  const url = "https://library.example.com/unsubscribe/AQAAAABpL_abc-123";
  const patron: NotificationMessage = {
    ...MESSAGE,
    notificationType: "echo:book_new",
    sensitive: false,
    unsubscribeUrl: url,
  };
  const mail = await compose(patron, envelope, renderBranded);
  const headers = mail.slice(0, mail.indexOf("\r\n\r\n"));
  assert.ok(headers.includes(`\r\nList-Unsubscribe: <${url}>\r\n`), headers);
  assert.ok(headers.includes("\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click"), headers);
  // Both parts link to it.
  assert.ok(
    mail.includes(`Stop getting these notifications at this address: ${url}`) ||
      mail
        .replace(/=\r\n/g, "")
        .includes(`Stop getting these notifications at this address: ${url}`),
    "plain footer",
  );
  const { html } = await htmlBody(patron, envelope.fromName, renderBranded);
  assert.ok(html.includes(`href="${url}"`), "HTML footer");
  assert.ok(html.includes("Stop getting these notifications at this address"));

  // No link, or one that cannot sit in the header: neither header nor line.
  const { unsubscribeUrl: _dropped, ...without } = patron;
  const variants: NotificationMessage[] = [
    without,
    { ...patron, unsubscribeUrl: "http://library.example.com/u/x" },
    { ...patron, unsubscribeUrl: "https://a.example/<x>" },
  ];
  for (const variant of variants) {
    const plain = await compose(variant, envelope, renderBranded);
    assert.ok(!plain.includes("List-Unsubscribe"), String(variant.unsubscribeUrl));
    assert.ok(!plain.includes("Stop getting these notifications"), String(variant.unsubscribeUrl));
  }
});

test("the open image is the last thing in the HTML body, and nowhere else", async () => {
  const url = "https://library.example.com/m/AQAAAABpL_abc-123.gif";
  const image = `<img src="${url}" alt="" width="1" height="1" style="display:block;border:0">`;
  const plainly: NotificationMessage = { ...MESSAGE, sensitive: false };
  const asked: NotificationMessage = { ...plainly, openImageUrl: url };
  for (const render of [renderBranded, async () => Promise.reject(new Error("no layout"))]) {
    const { html } = await htmlBody(asked, "Riverside Library", render as BrandedRenderer);
    assert.ok(html.includes(`${image}</body>`), html.slice(-400));
    assert.equal(html.split('<img src="https://library.example.com/m/').length, 2);
    const without = await htmlBody(plainly, "Riverside Library", render as BrandedRenderer);
    assert.equal(html.replace(image, ""), without.html);
  }
  const envelope: Envelope = {
    from: "clerk@example.com",
    fromName: "Riverside Library",
    to: ["pat@example.org"],
    destinationId: "p1",
    date: "Mon, 23 Nov 2026 05:00:00 +0000",
    boundary: "=_b",
  };
  const [plain] = (await compose(asked, envelope, renderBranded)).split("text/html");
  assert.ok(!plain?.includes("/m/"), "never in the plain text");
});
