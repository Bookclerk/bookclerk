// The launch page's Turnstile recovery in a real browser: the page as the
// Worker sends it, with its headers, demo.css and launch.js. What
// launch-page.test.ts can only assume (the heights a browser gives the
// widget inside the space demo.css reserves for it) is measured here.
//
// Nothing leaves the machine: every request is answered from this
// repository, and any other host is refused. Turnstile's api.js is a
// stand-in that builds what the real one does, so a run never depends on
// Cloudflare. `DEMO_TEST_TURNSTILE=live npx vitest run --project browser`
// lets Turnstile's own origin through instead, with its always-passing test
// sitekey, to check that the stand-in still matches.
//
// Needs Chrome: an installed one, or the browser CHROME_PATH names.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { extname } from "node:path";
import { URL } from "node:url";
import { type Browser, type Page, chromium } from "playwright-core";
import { afterAll, beforeAll, describe, it } from "vitest";
import { launchPage, PAGE_CSP, SECURITY_HEADERS } from "../src/pages.ts";

/** Whether to load Turnstile's own script instead of the stand-in. */
const LIVE = process.env.DEMO_TEST_TURNSTILE === "live";

/** The page's address. Never resolved: every request to it is answered here. */
const PAGE = "https://demo.example.test/";

/** Turnstile's origin. */
const TURNSTILE = "https://challenges.cloudflare.com";

/** Turnstile's test sitekey that always passes, with a visible widget. */
const SITE_KEY = "1x00000000000000000000AA";

/** Content types of the files the page loads. */
const TYPES: Record<string, string> = {
  ".css": "text/css",
  ".js": "text/javascript",
  ".svg": "image/svg+xml",
  ".woff2": "font/woff2",
  ".ico": "image/x-icon",
  ".png": "image/png",
};

/**
 * What the stand-in for Turnstile's api.js runs. `render` leaves in the
 * container what the real one does: one wrapper, holding a box as tall as
 * the normal widget (the real one keeps its frame in there, behind a closed
 * shadow root) and the hidden input with the answer.
 */
const STAND_IN = `(() => {
  let next = 0;
  const wrappers = new Map();
  window.turnstile = {
    render: (el, options) => {
      const id = "stand-in-" + next++;
      const wrapper = document.createElement("div");
      const frame = document.createElement("div");
      frame.style.width = options.size === "compact" ? "150px" : "300px";
      frame.style.height = options.size === "compact" ? "140px" : "65px";
      const answer = document.createElement("input");
      answer.type = "hidden";
      answer.name = "cf-turnstile-response";
      wrapper.append(frame, answer);
      el.append(wrapper);
      wrappers.set(id, wrapper);
      return id;
    },
    remove: (id) => wrappers.get(id)?.remove(),
    isExpired: () => false,
  };
  window.bookclerkDemoTurnstile();
})();`;

/**
 * Counts the widgets put into and taken out of the page's container, from
 * the page's own start. The API itself is left alone: Turnstile's script
 * refuses to load when something else already defines `window.turnstile`.
 */
const COUNT_WIDGETS = `(() => {
  const widgets = { rendered: 0, removed: 0 };
  window.demoWidgets = widgets;
  new MutationObserver((records) => {
    for (const { target, addedNodes, removedNodes } of records) {
      if (!target.matches?.(".cf-turnstile")) continue;
      widgets.rendered += addedNodes.length;
      widgets.removed += removedNodes.length;
    }
  }).observe(document, { childList: true, subtree: true });
})();`;

/** Widgets the container was given, and lost, since the page loaded. */
type Widgets = { rendered: number; removed: number };

let browser: Browser;

beforeAll(async () => {
  const path = process.env.CHROME_PATH;
  browser = await chromium.launch({
    ...(path ? { executablePath: path } : { channel: "chrome" }),
    // CI containers have no user namespaces for Chrome's own sandbox; the
    // page is this repository's.
    args: ["--no-sandbox"],
  });
});

afterAll(async () => {
  await browser?.close();
});

/**
 * Opens the launch page and waits for its widget.
 *
 * @param width - The window's width in pixels.
 * @returns The page, and the addresses of requests that were refused.
 */
async function open(width = 1280): Promise<{ page: Page; refused: string[] }> {
  const context = await browser.newContext({ viewport: { width, height: 800 } });
  // Well inside the test timeout, so a widget that never shows says so.
  context.setDefaultTimeout(20_000);
  const refused: string[] = [];
  await context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.href === PAGE) {
      await route.fulfill({
        contentType: "text/html; charset=utf-8",
        headers: { ...SECURITY_HEADERS, "Content-Security-Policy": PAGE_CSP },
        body: launchPage({
          siteKey: SITE_KEY,
          siteUrl: "https://bookclerk.example.test",
          sessionMinutes: 30,
          estimateSeconds: 20,
        }),
      });
    } else if (url.origin === new URL(PAGE).origin) {
      await route.fulfill({
        contentType: TYPES[extname(url.pathname)] ?? "application/octet-stream",
        body: readFileSync(new URL(`../public${url.pathname}`, import.meta.url)),
      });
    } else if (url.origin === TURNSTILE && LIVE) {
      await route.continue();
    } else if (url.href.startsWith(`${TURNSTILE}/turnstile/v0/api.js?`)) {
      await route.fulfill({
        contentType: "text/javascript",
        headers: { "Cross-Origin-Resource-Policy": "cross-origin" },
        body: STAND_IN,
      });
    } else {
      refused.push(url.href);
      await route.abort();
    }
  });
  const page = await context.newPage();
  await page.addInitScript(COUNT_WIDGETS);
  await page.goto(PAGE);
  await widgetShown(page);
  return { page, refused };
}

/** Waits until Turnstile's widget takes up room in its container. */
async function widgetShown(page: Page): Promise<void> {
  // Playwright's own wait: a polled expression would need `eval`, which the
  // page's Content-Security-Policy refuses.
  await page.locator(".cf-turnstile > *").first().waitFor({ state: "visible" });
}

/** What the container was given and lost so far. */
async function widgets(page: Page): Promise<Widgets> {
  return page.evaluate<Widgets>("({ ...window.demoWidgets })");
}

/** Whether the page is reported visible or hidden, with the event that says so. */
function visibility(state: "visible" | "hidden"): string {
  return `Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "${state}" });
document.dispatchEvent(new Event("visibilitychange"));`;
}

/** The event of a page restored from the back/forward cache. */
const RESTORED = `window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }));`;

/** Runs `script` in the page as one task, then lets the timers it set run. */
async function act(page: Page, script: string): Promise<void> {
  await page.evaluate(`{ ${script} } new Promise((done) => setTimeout(done, 100))`);
}

/** Takes the widget's frame away, as a browser reclaiming a hidden tab does. */
const DROP_FRAME = `document.querySelector(".cf-turnstile > * > div").remove();`;

describe("the launch page in a browser", () => {
  it("shows the widget once, inside the space the stylesheet keeps for it", async () => {
    for (const width of [1280, 340]) {
      const { page, refused } = await open(width);
      assert.deepEqual(await widgets(page), { rendered: 1, removed: 0 }, `${width}px`);
      assert.deepEqual(refused, [], `${width}px`);
      await page.context().close();
    }
  });

  it("keeps a healthy widget after a short time hidden", async () => {
    const { page } = await open();
    await act(page, visibility("hidden"));
    await act(page, visibility("visible"));
    assert.deepEqual(await widgets(page), { rendered: 1, removed: 0 });
    await page.context().close();
  });

  it("renders the widget again, once, when its frame is gone on return", async () => {
    const { page } = await open();
    await act(page, visibility("hidden"));
    await act(page, DROP_FRAME);
    // The container keeps its height, which is why launch.js measures what
    // is inside it.
    assert.equal(
      await page.evaluate(`document.querySelector(".cf-turnstile").offsetHeight >= 65`),
      true,
    );
    await act(page, visibility("visible"));
    await widgetShown(page);
    assert.deepEqual(await widgets(page), { rendered: 2, removed: 1 });
    assert.equal(await page.locator(".cf-turnstile > *").count(), 1);
    // The new widget is a healthy one.
    await act(page, visibility("hidden"));
    await act(page, visibility("visible"));
    assert.deepEqual(await widgets(page), { rendered: 2, removed: 1 });
    await page.context().close();
  });

  it("renders once for a restore that fires visibilitychange and pageshow", async () => {
    const { page } = await open();
    await act(page, visibility("hidden"));
    // Without its frame the widget is one that each event alone replaces.
    await act(page, DROP_FRAME);
    await act(page, visibility("visible") + RESTORED);
    await widgetShown(page);
    assert.deepEqual(await widgets(page), { rendered: 2, removed: 1 });
    assert.equal(await page.locator(".cf-turnstile > *").count(), 1);
    await page.context().close();
  });
});
