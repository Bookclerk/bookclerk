import { afterEach, describe, expect, it, vi } from "vitest";
import { APP_REQUEST_HEADER, markingFetch, markWindowRequests } from "./windowRequests";

const ORIGIN = "bookclerk://localhost";

/**
 * A `fetch` that records what it was given.
 *
 * @returns The recording mock.
 */
function recorder() {
  return vi.fn<typeof fetch>(() => Promise.resolve(new Response("{}")));
}

/**
 * The headers a recorded call was sent with.
 *
 * @param mock - The recorder.
 * @param at - Which call.
 * @returns Its headers.
 */
function sent(mock: ReturnType<typeof recorder>, at = 0): Headers {
  return new Headers(mock.mock.calls[at]?.[1]?.headers);
}

describe("markingFetch", () => {
  it("marks the app's own writes and keeps their headers", async () => {
    const mock = recorder();
    await markingFetch(mock, ORIGIN)("/api/jobs", {
      method: "post",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    });
    expect(sent(mock).get(APP_REQUEST_HEADER)).toBe("1");
    expect(sent(mock).get("Content-Type")).toBe("application/json");
    expect(mock.mock.calls[0]?.[1]).toMatchObject({ method: "post", body: "{}" });
  });

  it("marks a write given as a Request", async () => {
    const mock = recorder();
    const request = new Request("https://app.example/api/jobs/1", {
      method: "DELETE",
      headers: { "x-trace": "t" },
    });
    await markingFetch(mock, "https://app.example")(request);
    expect(sent(mock).get(APP_REQUEST_HEADER)).toBe("1");
    expect(sent(mock).get("x-trace")).toBe("t");
  });

  it("leaves reads and other sites alone", async () => {
    const mock = recorder();
    const marked = markingFetch(mock, ORIGIN);
    await marked("/api/status");
    await marked("https://books.example.com/x", { method: "POST" });
    expect(sent(mock, 0).has(APP_REQUEST_HEADER)).toBe(false);
    expect(sent(mock, 1).has(APP_REQUEST_HEADER)).toBe(false);
  });
});

describe("markWindowRequests", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("wraps fetch only in the desktop window", async () => {
    const mock = recorder();
    vi.stubGlobal("window", { location: { protocol: "https:", host: "a.example" }, fetch: mock });
    markWindowRequests();
    expect(window.fetch).toBe(mock);

    vi.stubGlobal("window", {
      location: { protocol: "bookclerk:", host: "localhost" },
      fetch: mock,
    });
    markWindowRequests();
    await window.fetch("/api/jobs", { method: "POST" });
    expect(sent(mock).get(APP_REQUEST_HEADER)).toBe("1");
  });
});
