// Which requests count as a visit (arrivals.ts), and that the copies in the
// website and the sign-in relay are the same file.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import LINK_COPY from "../link/arrivals.ts?raw";
import SITE_COPY from "../site/arrivals.ts?raw";
import OWN_COPY from "./arrivals.ts?raw";
import { countArrival, isArrival, visitReport, type VisitReport } from "./arrivals.ts";

/** What a browser sends when somebody opens a page from another site. */
const ARRIVAL = {
  "Sec-Fetch-Mode": "navigate",
  "Sec-Fetch-Dest": "document",
  "Sec-Fetch-Site": "cross-site",
  "User-Agent": "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0",
  "Accept-Language": "de-AT,de;q=0.9,en;q=0.8",
};

/**
 * A request for the home page.
 *
 * @param headers - Changes to {@link ARRIVAL}; null removes a header.
 * @param method - The method.
 * @returns The request.
 */
function request(headers: Record<string, string | null> = {}, method = "GET"): Request {
  const sent = new Headers(ARRIVAL);
  for (const [name, value] of Object.entries(headers)) {
    if (value === null) sent.delete(name);
    else sent.set(name, value);
  }
  return new Request("https://bookclerk.example/", { method, headers: sent });
}

/** A page. */
const PAGE = new Response("<p>", { headers: { "Content-Type": "text/html; charset=utf-8" } });

describe("isArrival", () => {
  it("counts a browser arriving from anywhere but the site itself", () => {
    for (const from of ["cross-site", "same-site", "none"])
      assert.equal(isArrival(request({ "Sec-Fetch-Site": from }), PAGE), true, from);
    assert.equal(isArrival(request(), new Response(null, { status: 304 })), true, "a kept copy");
  });

  it("counts nothing else", () => {
    const others: Array<[string, Request]> = [
      ["a link within the site", request({ "Sec-Fetch-Site": "same-origin" })],
      ["an unknown origin", request({ "Sec-Fetch-Site": null })],
      ["a script's request", request({ "Sec-Fetch-Mode": "cors" })],
      ["a frame", request({ "Sec-Fetch-Dest": "iframe" })],
      ["a prefetch", request({ "Sec-Purpose": "prefetch" })],
      ["a crawler", request({ "User-Agent": "Mozilla/5.0 (compatible; Googlebot/2.1)" })],
      ["a form", request({}, "POST")],
      ["a check", request({}, "HEAD")],
      ["a plain client", new Request("https://bookclerk.example/")],
    ];
    for (const [what, r] of others) assert.equal(isArrival(r, PAGE), false, what);
    const html = { headers: { "Content-Type": "text/html" } };
    assert.equal(isArrival(request(), new Response("", { ...html, status: 404 })), false);
    assert.equal(isArrival(request(), new Response(null, { status: 301 })), false);
    assert.equal(
      isArrival(request(), new Response("", { headers: { "Content-Type": "text/markdown" } })),
      false,
    );
  });
});

describe("countArrival", () => {
  it("sends the site, the country and the first language, and nothing more", async () => {
    const sent: VisitReport[] = [];
    const r = Object.defineProperty(request(), "cf", { value: { country: "AT", city: "Graz" } });
    await countArrival("website", r, PAGE, async (v) => sent.push(v));
    await countArrival("website", request({ "Sec-Fetch-Site": "same-origin" }), PAGE, async (v) =>
      sent.push(v),
    );
    assert.deepEqual(sent, [{ site: "website", country: "AT", language: "de-AT" }]);
  });

  it("sends null for what the request does not say, and caps the language", () => {
    assert.deepEqual(visitReport("demo", request({ "Accept-Language": null })), {
      site: "demo",
      country: null,
      language: null,
    });
    assert.equal(visitReport("demo", request({ "Accept-Language": ";q=1" })).language, null);
    assert.equal(
      visitReport("demo", request({ "Accept-Language": "a".repeat(9000) })).language?.length,
      35,
    );
  });

  it("never rejects, with no counter or a failing one", async () => {
    await countArrival("website", request(), PAGE, undefined);
    await countArrival("website", request(), PAGE, async () => {
      throw new Error("down");
    });
  });
});

describe("arrivals.ts", () => {
  it("is the same file in every Worker that has it", () => {
    assert.equal(SITE_COPY, OWN_COPY);
    assert.equal(LINK_COPY, OWN_COPY);
  });
});
