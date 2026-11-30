/**
 * The Access App readers: product rows, display titles and stream links,
 * ported from the native guest's unit tests.
 */

import "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { ACCESS, installFake, json, type FakeStore } from "./fake-ga.ts";

const { AccessClient, displayTitle, isSample, parseProduct, urlForQuality } =
  await import("../src/client.ts");

/** The fake of the running test. */
let fake: FakeStore | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

test("product rows keep string and integer ids and stringish dates", () => {
  assert.deepEqual(
    parseProduct({
      Id: 7,
      "Purchased Date": 1_700_000_000,
      "Release Date": null,
      Title: "T",
      "Running Time": "1 hr",
    }),
    { id: "7", purchasedDate: "1700000000", title: "T", runningTime: "1 hr" },
  );
  assert.equal(parseProduct({ Id: 1.5 }), undefined);
  assert.equal(parseProduct({ Id: null }), undefined);
  assert.equal(parseProduct([]), undefined);
  assert.equal(parseProduct({ Id: "x", "Release Date": Infinity })?.releaseDate, undefined);
  assert.ok(isSample({ id: "1", productType: "SAMPLE" }));
  assert.ok(!isSample({ id: "1" }));
});

test("display titles join series and volume unless one holds the other", () => {
  assert.equal(
    displayTitle({ id: "1", series: "Red Rising", productName: "Volume 1" }),
    "Red Rising Volume 1",
  );
  assert.equal(
    displayTitle({ id: "1", series: "Red Rising", productName: "Red Rising: Sons of Ares" }),
    "Red Rising: Sons of Ares",
  );
  assert.equal(
    displayTitle({ id: "1", series: "The Expanse Saga", productName: "expanse" }),
    "The Expanse Saga",
  );
  assert.equal(displayTitle({ id: "1", series: " Solo " }), "Solo");
  assert.equal(displayTitle({ id: "1", productName: "Name" }), "Name");
  assert.equal(displayTitle({ id: "1", title: "MP3 (256kbps)" }), "MP3 (256kbps)");
  assert.equal(displayTitle({ id: "1", title: "" }), "1");
});

test("stream links fall back to the other bitrate", () => {
  assert.equal(urlForQuality({ hi: "h", lo: "l" }, true), "h");
  assert.equal(urlForQuality({ hi: "", lo: "l" }, true), "l");
  assert.equal(urlForQuality({ hi: "h", lo: "" }, false), "h");
  assert.equal(urlForQuality({}, false), undefined);
});

test("signed-in calls need a token and a list of products", async () => {
  assert.throws(() => new AccessClient(ACCESS).headers(true), { code: "unauthorized" });
  fake = installFake(() => json({ not: "a list" }));
  await assert.rejects(new AccessClient(`${ACCESS}/`, "t").products(), /not a list/);
  fake.restore();
  fake = installFake(() => json({}, 429));
  await assert.rejects(new AccessClient(ACCESS, "t").links("1"), { code: "rate_limited" });
  fake.restore();
  fake = installFake(() => new Response("<html>"));
  await assert.rejects(new AccessClient(ACCESS, "t").links("1"), /not JSON/);
});
