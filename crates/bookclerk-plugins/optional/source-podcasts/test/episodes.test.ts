import "./sdk.ts";
import { item, redirect, rss, serve } from "./fake.ts";

import assert from "node:assert/strict";
import { afterEach, beforeEach, mock, test } from "node:test";

import type { FetchTitleParams, ListEpisodesParams } from "@bookclerk/plugin-sdk/workerd";

const { default: PodcastsPlugin, Storefront } = await import("../src/index.ts");
const { listEpisodes, parseToken } = await import("../src/episodes.ts");
const { fetchTitle } = await import("../src/fetch.ts");
const { MAX_FEED_BYTES, documentText, resetClient, retryAfterMs } =
  await import("../src/client.ts");
const { episodeId, showId } = await import("../src/ids.ts");

beforeEach(() => resetClient());
afterEach(() => mock.restoreAll());

/** The show's address in most tests. */
const AT = "https://tides.example.com/feed";

/** A call for a page. */
function asked(extra: Partial<ListEpisodesParams> = {}): ListEpisodesParams {
  return { showId: "", address: AT, token: "", cursor: "", limit: 200, ...extra };
}

test("a new show is listed with its episodes", async () => {
  const seen = serve(() => rss([item(2), item(1)], "<itunes:author>Coast Radio</itunes:author>"));
  const page = await listEpisodes(asked());
  assert.equal(page.show.productId, showId(AT));
  assert.equal(page.show.title, "Tide Lines");
  assert.equal(page.website, "https://tides.example.com/");
  assert.equal(page.movedTo, undefined);
  assert.equal(page.personal, false);
  assert.equal(page.nextCursor, "");
  assert.ok(page.nextCheckMs > 0);
  assert.deepEqual(
    page.episodes.map(({ record }) => [record.title, record.parentProductId, record.productId]),
    [
      ["Episode 2", showId(AT), episodeId(showId(AT), "ep-2")],
      ["Episode 1", showId(AT), episodeId(showId(AT), "ep-1")],
    ],
  );
  const [author] = page.show.credits;
  assert.equal(author?.role, "author");
  assert.deepEqual(page.episodes[0]?.record.credits, [author]);
  assert.match(seen.headers[0]?.get("user-agent") ?? "", /^Bookclerk-Podcasts\//);
});

test("an unchanged feed answers empty, by its validator or by its content", async () => {
  const feed = (built: string) => rss([item(1)], `<lastBuildDate>${built}</lastBuildDate>`);
  serve(() => new Response(feed("Mon"), { headers: { etag: '"a"', "last-modified": "Mon" } }));
  const { token } = await listEpisodes(asked());
  const seen = serve(() => new Response(null, { status: 304 }));
  const first = await listEpisodes(asked({ token }));
  assert.deepEqual([first.unchanged, first.token, first.show.productId], [true, token, ""]);
  assert.ok(first.nextCheckMs > 0);
  assert.equal(seen.headers[0]?.get("if-none-match"), '"a"');
  assert.equal(seen.headers[0]?.get("if-modified-since"), "Mon");
  serve(() => feed("Tue"));
  assert.equal((await listEpisodes(asked({ token }))).unchanged, true);
  serve(() => rss([item(2), item(1)]));
  assert.equal((await listEpisodes(asked({ token }))).episodes.length, 2);
});

test("a token from elsewhere is left aside", () => {
  for (const other of ["", "x", "null", "{}", '{"feed":{}}', '{"feed":{},"habit":{"gapMs":"1"}}']) {
    assert.equal(parseToken(other), undefined);
  }
});

test("a long show is paged over one reading of its feed", async () => {
  const seen = serve(() => rss([5, 4, 3, 2, 1].map((n) => item(n))));
  const titles: string[] = [];
  let cursor = "";
  for (;;) {
    const page = await listEpisodes(asked({ cursor, limit: 2, showId: cursor && showId(AT) }));
    assert.equal(page.show.productId === "", cursor !== "");
    assert.equal(page.token === "", page.nextCursor !== "");
    titles.push(...page.episodes.map(({ record }) => record.title));
    if (page.nextCursor === "") break;
    cursor = page.nextCursor;
  }
  assert.equal(titles.length, 5);
  assert.equal(seen.urls.length, 1);
  resetClient();
  serve(() => rss([item(9)]));
  await assert.rejects(listEpisodes(asked({ cursor, showId: showId(AT) })), {
    code: "unavailable",
  });
  await assert.rejects(listEpisodes(asked({ cursor: "x", showId: "s" })), { code: "unavailable" });
});

test("a feed that moved for good is known by its new address", async () => {
  serve((url) => {
    if (url.pathname === "/feed") return redirect(301, "/second");
    if (url.pathname === "/second") return redirect(302, "https://cdn.example.com/today");
    return rss([item(1)]);
  });
  const page = await listEpisodes(asked());
  assert.equal(page.movedTo, "https://tides.example.com/second");
  assert.equal(page.show.productId, showId("https://tides.example.com/second"));
  const known = await listEpisodes(asked({ showId: "kept" }));
  assert.equal(known.show.productId, "kept");
});

test("a new address a feed names for itself is believed when a feed is there", async () => {
  const named = (to: string) => rss([], `<itunes:new-feed-url>${to}</itunes:new-feed-url>`);
  serve((url) =>
    url.hostname === "tides.example.com" ? named("https://new.example.com/f") : rss([item(1)]),
  );
  assert.equal((await listEpisodes(asked())).movedTo, "https://new.example.com/f");
  resetClient();
  serve((url) =>
    url.hostname === "tides.example.com"
      ? named("https://gone.example.com/f")
      : new Response("", { status: 404 }),
  );
  assert.equal((await listEpisodes(asked())).movedTo, undefined);
});

test("a feed that only says where it went is read at its new address", async () => {
  const to = "https://new.example.com/f";
  serve((url) =>
    url.hostname === "tides.example.com"
      ? rss(
          [],
          `<itunes:complete>yes</itunes:complete><itunes:new-feed-url>${to}</itunes:new-feed-url>`,
        )
      : rss([item(3), item(2), item(1)]),
  );
  const first = await listEpisodes(asked({ limit: 2 }));
  assert.deepEqual([first.movedTo, first.ended, first.episodes.length], [to, false, 2]);
  const showId = first.show.productId;
  // The host asks for the rest where it asked for the first page.
  const rest = await listEpisodes(asked({ limit: 2, cursor: first.nextCursor, showId }));
  assert.deepEqual([rest.episodes.length, rest.nextCursor], [1, ""]);
  const next = await listEpisodes(asked({ address: to, token: rest.token, showId }));
  assert.equal(next.unchanged, true);
  const params = { ...wanted("ep-1"), showId, titleId: rest.episodes[0]?.record.productId ?? "" };
  assert.equal((await fetchTitle(params)).files.length, 1);
});

test("a show's web page leads to its feed", async () => {
  serve((url) =>
    url.pathname === "/rss"
      ? rss([item(1)])
      : '<html><link rel="alternate" type="application/rss+xml" href="/rss"></html>',
  );
  const page = await listEpisodes(asked({ address: "https://tides.example.com/" }));
  assert.equal(page.movedTo, "https://tides.example.com/rss");
  serve(() => "<html></html>");
  await assert.rejects(listEpisodes(asked()), { code: "not_found" });
});

test("a member's feed is marked, and its sign-in goes only to its own site", async () => {
  const seen = serve((url) =>
    url.hostname === "tides.example.com" ? redirect(302, "https://cdn.example.com/f") : rss([]),
  );
  const page = await listEpisodes(asked({ address: "https://me:p%40ss@tides.example.com/feed" }));
  assert.equal(page.personal, true);
  assert.equal(page.movedTo, undefined);
  assert.deepEqual(seen.urls, ["https://tides.example.com/feed", "https://cdn.example.com/f"]);
  assert.equal(seen.headers[0]?.get("authorization"), `Basic ${btoa("me:p@ss")}`);
  assert.equal(seen.headers[1]?.get("authorization"), null);
  resetClient();
  serve(() => rss([], "<itunes:block>yes</itunes:block>"));
  assert.equal((await listEpisodes(asked())).personal, true);
});

test("a member's feed is marked wherever an address leads to it", async () => {
  const member = "https://member.supercast.com/private/listener-key";
  const ways: ((url: URL) => Response | string)[] = [
    () => redirect(302, member),
    () => redirect(301, member),
    // Through a member's address to one that looks like any other.
    (url) =>
      url.pathname === "/feed"
        ? redirect(307, "https://tides.example.com/f?token=hunter2")
        : redirect(302, "https://cdn.example.com/f"),
    () => `<html><link rel="alternate" type="application/rss+xml" href="${member}"></html>`,
    () => rss([], `<itunes:new-feed-url>${member}</itunes:new-feed-url>`),
  ];
  for (const way of ways) {
    resetClient();
    serve((url) =>
      url.href === member || url.hostname === "cdn.example.com" ? rss([item(1)]) : way(url),
    );
    assert.equal((await listEpisodes(asked())).personal, true, String(way));
  }
});

test("an unchanged feed is marked once a member's address answers for it", async () => {
  const feed = () => new Response(rss([item(1)]), { headers: { etag: '"1"' } });
  serve(feed);
  const { token, personal } = await listEpisodes(asked());
  assert.equal(personal, false);
  for (const answer of [() => new Response(null, { status: 304 }), feed]) {
    serve((url) =>
      url.hostname === "tides.example.com"
        ? redirect(302, "https://member.supercast.com/private/listener-key")
        : answer(),
    );
    const page = await listEpisodes(asked({ token, showId: "kept" }));
    assert.deepEqual([page.unchanged, page.personal], [true, true]);
  }
});

test("failures say which site and never the address", async () => {
  const secret = "https://tides.example.com/feed?token=hunter2";
  const refused = async (answer: () => Response | string, code: string) => {
    serve(answer);
    await assert.rejects(listEpisodes(asked({ address: secret })), (err: Error) => {
      assert.equal((err as unknown as { code: string }).code, code);
      assert.doesNotMatch(err.message, /hunter2/);
      return true;
    });
  };
  await refused(() => new Response("", { status: 404 }), "not_found");
  await refused(() => new Response("", { status: 401 }), "unauthorized");
  await refused(() => new Response("", { status: 500 }), "unavailable");
  await refused(() => new Response("", { status: 429 }), "rate_limited");
  await refused(
    () => new Response("", { status: 503, headers: { "retry-after": "5" } }),
    "rate_limited",
  );
  await refused(() => redirect(302, secret), "unavailable");
  await refused(() => redirect(302, "ftp://x"), "unavailable");
  await refused(() => {
    throw new TypeError(`failed to fetch ${secret}`);
  }, "unavailable");
  await assert.rejects(listEpisodes(asked({ address: "file:///etc/passwd" })), {
    code: "invalid_params",
  });
});

test("a feed over the size limit is refused", async () => {
  const chunk = new Uint8Array(4 * 1024 * 1024);
  let left = MAX_FEED_BYTES / chunk.length + 1;
  serve(
    () =>
      new Response(
        new ReadableStream<Uint8Array>({
          pull(controller) {
            if (left-- > 0) controller.enqueue(chunk);
            else controller.close();
          },
        }),
      ),
  );
  await assert.rejects(listEpisodes(asked()), { code: "unsupported" });
});

test("waits and encodings", () => {
  assert.equal(retryAfterMs("5"), 5000);
  assert.equal(retryAfterMs("999999999"), 86_400_000);
  assert.equal(retryAfterMs("soon"), undefined);
  assert.equal(retryAfterMs(null), undefined);
  const latin = Buffer.from(
    '<?xml version="1.0" encoding="ISO-8859-1"?><t>caf\u00e9</t>',
    "latin1",
  );
  assert.match(documentText(latin, "text/xml"), /café/);
  assert.match(documentText(latin, "text/xml; charset=iso-8859-1"), /café/);
  assert.match(documentText(new TextEncoder().encode("café"), "text/xml; charset=nope"), /café/);
});

/** A download as the host asks for one. */
function wanted(guid: string): FetchTitleParams {
  const show = showId(AT);
  return {
    titleId: episodeId(show, guid),
    showId: show,
    showAddress: AT,
    resume: [{ key: "episode", offset: 500 }],
  } as unknown as FetchTitleParams;
}

test("an episode is one audio file from its first byte, and a picture", async () => {
  const seen = serve((url) => {
    if (url.href === AT) {
      return rss(
        [item(1, '<itunes:image href="https://cdn.example.com/gone.jpg"/>')],
        '<itunes:image href="https://cdn.example.com/show.jpg"/>',
      );
    }
    if (url.pathname === "/show.jpg") {
      return new Response("picture", { headers: { "content-type": "image/jpeg" } });
    }
    if (url.pathname === "/gone.jpg") return new Response("", { status: 404 });
    return new Response("audio");
  });
  const got = await fetchTitle(wanted("ep-1"));
  assert.deepEqual(
    got.files.map(({ key, role, contentType, startOffset }) => [
      key,
      role,
      contentType,
      startOffset,
    ]),
    [
      ["episode", "whole", "audio/mpeg", undefined],
      ["cover", "cover", "image/jpeg", undefined],
    ],
  );
  const body = got.files[0]?.body;
  assert.ok(typeof body === "function");
  await body();
  assert.equal(seen.urls.at(-1), "https://cdn.example.com/1.mp3");
  assert.equal(seen.headers.at(-1)?.get("range"), null);
});

test("audio that cannot be had says why, without its address", async () => {
  let status = 404;
  serve((url) => {
    if (url.href === AT) return rss([item(1)]);
    if (status === 0) throw new TypeError(url.href);
    return new Response("", { status });
  });
  const got = await fetchTitle(wanted("ep-1"));
  assert.equal(got.files.length, 1);
  const body = got.files[0]?.body;
  assert.ok(typeof body === "function");
  for (const [next, code] of [
    [404, "not_found"],
    [403, "unauthorized"],
    [429, "rate_limited"],
    [500, "unavailable"],
    [0, "unavailable"],
  ] as const) {
    status = next;
    await assert.rejects(
      async () => body(),
      (err: Error) => {
        assert.equal((err as unknown as { code: string }).code, code);
        assert.doesNotMatch(err.message, /1\.mp3/);
        return true;
      },
    );
  }
});

test("an episode that came out since the last reading is found, one taken down is not", async () => {
  let items = [item(1)];
  serve((url) => (url.href === AT ? rss(items) : new Response("audio")));
  await listEpisodes(asked());
  items = [item(2), item(1)];
  assert.equal((await fetchTitle(wanted("ep-2"))).files.length, 1);
  await assert.rejects(fetchTitle(wanted("ep-3")), { code: "not_found" });
  await assert.rejects(fetchTitle({ ...wanted("ep-1"), showId: "" }), { code: "not_found" });
});

test("no episode is downloaded once the feed is a member's own", async () => {
  const seen = serve((url) =>
    url.hostname === "tides.example.com"
      ? redirect(302, "https://member.supercast.com/private/listener-key")
      : rss([item(1)]),
  );
  await assert.rejects(fetchTitle(wanted("ep-1")), { code: "unsupported" });
  assert.equal(seen.urls.length, 2, "neither audio nor picture was asked for");
});

test("the store says what it can do", async () => {
  const about = await new PodcastsPlugin({} as never, {} as never).describe();
  assert.equal(about.portalAuthMode, "none");
  assert.equal(about.catalog?.episodeListing, true);
  assert.equal(about.catalog?.showAddresses, true);
  const store = new Storefront({} as never, {} as never);
  assert.equal((await store.health()).ok, true);
  assert.equal((await store.diagnose()).length, 1);
  assert.deepEqual(await store.searchCatalog(), []);
  assert.deepEqual(await store.expandCandidates(), []);
  serve((url) => (url.href === AT ? rss([item(1)]) : new Response("audio")));
  assert.equal((await store.listEpisodes(asked())).episodes.length, 1);
  assert.equal((await store.fetchTitle(wanted("ep-1"))).files.length, 1);
});
