/**
 * Podcast sites as the tests see them: canned answers by address, and the
 * requests made; and feeds to answer with.
 */

import { mock } from "node:test";

/** What was asked for. */
export interface Requests {
  /** Every requested address, in order. */
  urls: string[];
  /** Each request's headers, in the same order. */
  headers: Headers[];
}

/**
 * Replaces `fetch` until the test ends (`mock.restoreAll`).
 *
 * @param answer - Gives the answer for an address: a document, or a whole
 *   response.
 * @returns What was asked for.
 */
export function serve(answer: (url: URL, headers: Headers) => Response | string): Requests {
  const seen: Requests = { urls: [], headers: [] };
  mock.method(globalThis, "fetch", (input: string | URL, init?: RequestInit) => {
    const url = new URL(input);
    const headers = new Headers(init?.headers);
    seen.urls.push(url.href);
    seen.headers.push(headers);
    const given = answer(url, headers);
    return Promise.resolve(given instanceof Response ? given : new Response(given));
  });
  return seen;
}

/**
 * A redirect.
 *
 * @param status - Its status.
 * @param location - Where to.
 * @returns The response.
 */
export function redirect(status: number, location: string): Response {
  return new Response(null, { status, headers: { location } });
}

/**
 * One episode of a feed.
 *
 * @param number - Its number, which its title, id and audio carry.
 * @param extra - More elements of the item.
 * @param published - Its date.
 * @returns The item.
 */
export function item(
  number: number,
  extra = "",
  published = "Tue, 01 Dec 2026 06:00:00 GMT",
): string {
  return `<item><title>Episode ${number}</title><guid isPermaLink="false">ep-${number}</guid>
<pubDate>${published}</pubDate>
<enclosure url="https://cdn.example.com/${number}.mp3" length="1200000" type="audio/mpeg"/>
${extra}</item>`;
}

/**
 * A feed.
 *
 * @param items - Its items.
 * @param channel - More elements of the channel.
 * @returns The document.
 */
export function rss(items: readonly string[], channel = ""): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"
 xmlns:podcast="https://podcastindex.org/namespace/1.0"
 xmlns:content="http://purl.org/rss/1.0/modules/content/">
<channel><title>Tide Lines</title><link>https://tides.example.com/</link>
${channel}
${items.join("\n")}
</channel></rss>`;
}
