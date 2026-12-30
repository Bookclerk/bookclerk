/** The open image's place in an HTML body, whichever layout made it. */

import assert from "node:assert/strict";
import { test } from "node:test";

import type { NotificationMessage } from "@bookclerk/plugin-sdk/workerd";
import { htmlBody, withOpenImage } from "../src/compose.ts";

const URL = "https://library.example.com/m/AQAAAABpL_abc-123.gif?a=1&b=2";
const IMAGE =
  '<img src="https://library.example.com/m/AQAAAABpL_abc-123.gif?a=1&amp;b=2"' +
  ' alt="" width="1" height="1" style="display:block;border:0">';

/** A message about a book, with the host's open image or without. */
function message(openImageUrl?: string): NotificationMessage {
  const plain = { title: "New book", text: "It is here.", fields: [] };
  return { ...plain, openImageUrl } as unknown as NotificationMessage;
}

test("the open image goes before the last end of the body, escaped", () => {
  assert.equal(
    withOpenImage("<body><p>&lt;/body&gt;</p></body></html>", message(URL)),
    `<body><p>&lt;/body&gt;</p>${IMAGE}</body></html>`,
  );
});

test("a document without a body end, or a message without an image, stays as it is", () => {
  assert.equal(withOpenImage("<p>Hi</p>", message(URL)), "<p>Hi</p>");
  for (const url of [undefined, ""]) {
    assert.equal(withOpenImage("<body></body>", message(url)), "<body></body>");
  }
});

test("the branded layout and the plain one both carry it", async () => {
  const branded = await htmlBody(message(URL), "Library", async () => "<body>Hi</body>");
  assert.deepEqual(branded, { html: `<body>Hi${IMAGE}</body>`, branded: true });
  const plain = await htmlBody(message(URL), "Library", async () => {
    throw new Error("no layout");
  });
  assert.equal(plain.branded, false);
  assert.ok(plain.html.includes(`${IMAGE}\n</body>`) || plain.html.includes(`${IMAGE}</body>`));
});
