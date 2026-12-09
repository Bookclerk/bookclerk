// Worker routes: health, robots.txt, refusals and headers.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import worker, { handle } from "./worker.ts";

describe("worker", () => {
  it("answers health checks under the base path", async () => {
    const response = handle(new Request("https://api.bookclerk.app/catalog/health"));
    assert.equal(response.status, 200);
    assert.equal(await response.text(), "ok\n");
    assert.equal(response.headers.get("x-content-type-options"), "nosniff");
    assert.equal(response.headers.get("cache-control"), "no-store");
  });

  it("keeps crawlers out", async () => {
    const response = worker.fetch(new Request("https://api.bookclerk.app/robots.txt"));
    assert.equal(await response.text(), "User-agent: *\nDisallow: /\n");
  });

  it("refuses other paths and methods", () => {
    assert.equal(handle(new Request("https://api.bookclerk.app/health")).status, 404);
    const post = handle(
      new Request("https://api.bookclerk.app/catalog/health", { method: "POST" }),
    );
    assert.equal(post.status, 405);
    assert.equal(post.headers.get("allow"), "GET, HEAD");
  });
});
