// Worker-level tests with a closed fake network. No code path here uses a real
// store, Discord token or reader identity.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import { API, editAnswer, withCovers } from "./discord.ts";
import {
  boundedBody,
  coverFile,
  parseOffer,
  publicOffers,
  publicOffersForWork,
} from "./public-media.ts";
import { sections } from "./test-support/sections.ts";
import { message, themeMessage, type Message } from "./render.ts";
import { seed } from "./test-support/fuzz.ts";

/** A documented public ISBN in the Apple example. */
const ISBN = "9780316069359";
/** An audiobook ISBN with a valid checksum. */
const AUDIO = "9781470380281";
/** Image marker bytes for a JPEG fixture, without a copyrighted work. */
const IMAGE = new Uint8Array([255, 216, 255, 224, 0, 2, 255, 217]);
/** Outbound requests as observed on the fake transport. */
const calls: { url: string; init: RequestInit }[] = [];
/** A response or a network failure to deliver at the next fetch. */
const replies: (Response | Error)[] = [];

/**
 * Creates an image response with a content type the browser could return.
 *
 * @param data - Binary fixture.
 * @param type - Declared media type.
 * @returns A response with a fresh stream.
 */
function image(data = IMAGE, type = "image/jpeg; charset=binary"): Response {
  return new Response(data, { headers: { "Content-Type": type } });
}

/**
 * Builds a reply that needs one thumbnail per given name.
 *
 * @param names - Filename references.
 * @returns An editable message with a real selection row.
 */
function cards(...names: string[]): Message {
  return {
    ...message("Private reading list"),
    flags: 0,
    embeds: names.map((name) => ({
      color: 123,
      title: "A private book",
      thumbnail: { url: "attachment://" + name },
    })),
    components: [
      {
        type: 1,
        components: [{ type: 2, style: 2, label: "Details", custom_id: "private-handle" }],
      },
    ],
  };
}

beforeEach(() => {
  calls.length = 0;
  replies.length = 0;
  vi.stubGlobal("fetch", async (url: string, init: RequestInit): Promise<Response> => {
    calls.push({ url, init });
    const reply = replies.shift();
    if (!reply) throw new Error("Unexpected network attempt");
    if (reply instanceof Error) throw reply;
    return reply;
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("bounded bodies", () => {
  it("accepts exactly the cap and cancels the first oversized chunk", async () => {
    assert.equal((await boundedBody(new Response(null), 1))?.byteLength, 0);
    const body = new Request("https://discord.example.org/", { method: "POST", body: "book" });
    assert.equal(new TextDecoder().decode(await boundedBody(body, 4)), "book");
    let cancelled = false;
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array([1, 2]));
        controller.enqueue(new Uint8Array([3, 4]));
      },
      cancel() {
        cancelled = true;
      },
    });
    assert.equal(await boundedBody(new Response(stream), 3), undefined);
    assert.equal(cancelled, true);
    assert.equal(calls.length, 0);
  });
});

describe("Open Library covers", () => {
  it("requests numeric IDs only, with no user-provided names or credentials", async () => {
    for (const name of [
      "cover-0.jpg",
      "cover-01.jpg",
      "cover-2147483648.jpg",
      "cover-10.jpg?token=private",
      "../img",
      "https://example.org/a",
    ])
      assert.equal(await coverFile(name), undefined);
    assert.equal(calls.length, 0);
    replies.push(image());
    const blob = await coverFile("cover-240727.jpg");
    assert.ok(blob instanceof Blob);
    assert.equal(blob.type, "image/jpeg");
    assert.deepEqual(new Uint8Array(await blob.arrayBuffer()), IMAGE);
    assert.equal(calls[0]?.url, "https://covers.openlibrary.org/b/id/240727-M.jpg?default=false");
    assert.equal(calls[0]?.init.redirect, "manual");
    assert.deepEqual(calls[0]?.init.headers, { "User-Agent": "Bookclerk (https://bookclerk.app)" });
  });

  it("follows only the matching padded file through both archive redirects with a common deadline", async () => {
    const archive = seed("media", "archive.txt").trim();
    const mirror = seed("media", "mirror.txt").trim();
    replies.push(Response.redirect(archive, 302), Response.redirect(mirror, 302), image());
    assert.ok(await coverFile("cover-12547191.jpg"));
    assert.deepEqual(
      calls.map((c) => c.url),
      ["https://covers.openlibrary.org/b/id/12547191-M.jpg?default=false", archive, mirror],
    );
    for (const call of calls) {
      assert.equal(call.init.signal, calls[0]?.init.signal);
      assert.equal(call.init.redirect, "manual");
      assert.deepEqual(call.init.headers, calls[0]?.init.headers);
    }
    replies.push(
      Response.redirect(archive, 302),
      Response.redirect(mirror.replace("12547191", "12547190"), 302),
    );
    assert.equal(await coverFile("cover-12547191.jpg"), undefined);
    assert.equal(calls.length, 5);
  });

  it("declines failures, incompatible image types, oversized files and arbitrary redirects", async () => {
    const responses = [
      image(IMAGE, "text/html"),
      image(IMAGE.slice(1)),
      image(IMAGE.slice(0, -2)),
      image(new Uint8Array(160 * 1024 + 1)),
      new Response("Not found", { status: 404 }),
      new Response("redirect", { status: 302 }),
      Response.redirect("https://localhost/", 302),
    ];
    for (const response of responses) {
      replies.push(response);
      assert.equal(await coverFile("cover-240727.jpg"), undefined);
    }
    assert.equal(calls.length, responses.length);
  });
});

describe("public store lookups", () => {
  it("quotes the known digital formats together without forwarding text or print IDs", async () => {
    const details = {
      audio: true,
      description: "PRIVATE",
      genres: [],
      series: "PRIVATE",
      editions: [
        { format: "print" as const, isbn: "9780345539809" },
        { format: "ebook" as const, isbn: ISBN },
        { format: "audio" as const, isbn: AUDIO },
      ],
    };
    replies.push(
      new Response(seed("media", "apple.json")),
      new Response(seed("media", "book.json")),
    );
    const offers = await publicOffersForWork(details);
    assert.deepEqual(
      offers.map((o) => [o.format, o.store]),
      [
        ["audio", "Apple Books"],
        ["ebook", "Apple Books"],
      ],
    );
    assert.deepEqual(
      calls.map((c) => c.url),
      [
        "https://itunes.apple.com/lookup?isbn=" + AUDIO + "&country=us&limit=2",
        "https://itunes.apple.com/lookup?isbn=" + ISBN + "&country=us&limit=2",
      ],
    );
    assert.deepEqual(
      calls.map((c) => c.init.headers),
      [undefined, undefined],
    );
    assert.doesNotMatch(JSON.stringify(offers), /PRIVATE/);
    replies.push(new Error("timeout"), new Response(seed("media", "book.json")));
    assert.deepEqual(
      (await publicOffersForWork(details)).map((o) => o.format),
      ["ebook"],
    );
  });

  it("keeps the cheapest verified edition per format and avoids a title search on exact audio hits", async () => {
    const incoming = [
      new Response(seed("media", "apple.json")),
      new Response(seed("media", "apple.json").replace("5.99", "2.99").replace("1639989728", "13")),
      new Response(seed("media", "book.json")),
      new Response(seed("media", "book.json").replace("11.99", "5.99").replace("395519191", "14")),
    ];
    replies.push(...incoming);
    const fallback = vi.fn(async () => undefined);
    const offers = await publicOffersForWork(
      {
        audio: true,
        genres: [],
        description: "",
        series: "",
        editions: [
          { format: "audio", isbn: AUDIO },
          { format: "ebook", isbn: ISBN },
        ],
        audioIsbns: [AUDIO, "invalid", "9780307969941"],
        ebookIsbns: [ISBN, "9781101146460"],
        printIsbns: ["9780441569564"],
      },
      fallback,
    );
    assert.equal(calls.length, 4);
    assert.equal(fallback.mock.calls.length, 0);
    assert.deepEqual(
      offers.map((o) => [o.url, o.price]),
      [
        ["https://books.apple.com/us/audiobook/id13", "US$2.99"],
        ["https://books.apple.com/us/book/id14", "US$5.99"],
      ],
    );
  });

  it("never borrows an ISBN from an unidentified or different edition", async () => {
    const base = { audio: false, description: "", genres: [], series: "", isbn: AUDIO };
    for (const details of [
      undefined,
      base,
      { ...base, unspecified: { isbn: AUDIO, imprint: "print" } },
      { ...base, audio: true, asin: "B00I2VWW5U" },
      {
        ...base,
        audio: true,
        editions: [{ format: "audio" as const }, { format: "print" as const, isbn: ISBN }],
      },
    ])
      assert.deepEqual(await publicOffersForWork(details), []);
    assert.equal(calls.length, 0);
    replies.push(new Response(seed("media", "apple.json")));
    const legacy = await publicOffersForWork({ ...base, audio: true });
    assert.equal(legacy[0]?.format, "audio");
    assert.equal(calls.length, 1);
  });

  it("asks about valid catalog ISBNs only and sends no credentials", async () => {
    for (const isbn of [
      undefined,
      "123",
      "9780316069350",
      "9780316069359&user=person",
      "1234567890128",
    ]) {
      assert.deepEqual(await publicOffers("ebook", isbn), []);
    }
    assert.deepEqual(await publicOffers(undefined, ISBN), []);
    assert.deepEqual(await publicOffers("print", ISBN), []);
    assert.equal(calls.length, 0);
    replies.push(
      new Response(seed("media", "book.json")),
      new Response(seed("media", "apple.json")),
    );
    assert.deepEqual(await publicOffers("ebook", ISBN), [
      {
        format: "ebook",
        price: "US$11.99",
        store: "Apple Books",
        url: "https://books.apple.com/us/book/id395519191",
      },
    ]);
    assert.deepEqual(await publicOffers("audio", AUDIO), [
      {
        format: "audio",
        price: "US$5.99",
        store: "Apple Books",
        url: "https://books.apple.com/us/audiobook/id1639989728",
      },
    ]);
    assert.equal(calls.length, 2);
    for (const { url, init } of calls) {
      assert.ok(url.startsWith("https://itunes.apple.com/lookup?isbn="));
      assert.ok(url.endsWith("&country=us&limit=2"));
      assert.equal(init.headers, undefined);
      assert.equal(init.redirect, "manual");
    }
  });

  it("preserves independent successes on malformed, unavailable or oversized replies", async () => {
    for (const error of [
      new Response("!"),
      new Response(new Uint8Array(96 * 1024 + 1)),
      new Response("error", { status: 503 }),
      new Error("timeout"),
    ]) {
      replies.push(error, new Response(seed("media", "book.json")));
      const result = await publicOffersForWork({
        audio: true,
        description: "",
        series: "",
        genres: [],
        editions: [
          { format: "audio", isbn: AUDIO },
          { format: "ebook", isbn: ISBN },
        ],
      });
      assert.equal(result.length, 1);
      assert.equal(result[0]?.format, "ebook");
    }
  });

  it("rejects mismatched, ambiguous and unpriced rows, even with matching titles", () => {
    const audio = seed("media", "apple.json");
    const ebook = seed("media", "book.json");
    for (const text of [
      audio.replace("USA", "CAN"),
      audio.replace("USD", "CAD"),
      audio.replace("5.99", "-1"),
      audio.replace("1639989728", "0"),
      audio.replace("audiobook", "ebook"),
      audio.replace('"wrapperType"', '"kind":"ebook","wrapperType"'),
      audio.replace('"audiobook"', '"track","kind":"audiobook"'),
      audio.replace("collectionPrice", "notPrice"),
      audio.replace("collectionId", "trackId"),
    ])
      assert.equal(parseOffer(text, AUDIO, "audio"), undefined);
    for (const text of [
      "{}",
      "null",
      "unfinished{",
      seed("media", "google.json"),
      audio,
      ebook.replace(/"resultCount":\s*1/, '"resultCount":2'),
      ebook.replace('"price"', '"isbn":"wrong","price"'),
      ebook.replace("11.99", "1.999"),
    ])
      assert.equal(parseOffer(text, ISBN, "ebook"), undefined);
    assert.equal(parseOffer(ebook, ISBN, "print"), undefined);
  });
});

describe("Discord multipart delivery", () => {
  /** One selected public result with its catalog cover reference. */
  const picks = themeMessage(
    "a story",
    [
      {
        book: { title: "North", work: "W" + "1".repeat(26), authors: "Alice" },
        details: {
          cover: "attachment://cover-12.jpg",
          audio: true,
          description: "A journey north.",
          genres: [],
          series: "Compass #1",
        },
      },
    ],
    { cards: true, buttons: false },
  );

  /** Five different covers exercise the V2 component cap after upload preparation. */
  const shelf = themeMessage(
    "distant worlds",
    Array.from({ length: 5 }, (_, i) => ({
      book: {
        title: "World " + i,
        work: "W" + String(i + 1).padStart(26, "0"),
        authors: "A. Writer",
      },
      details: {
        audio: true,
        description: "An expedition into deep space.",
        genres: ["Space Opera"],
        series: "Worlds #" + (i + 1),
        cover: "attachment://cover-" + (i + 1) + ".jpg",
      },
    })),
    { cards: true, buttons: false },
  );

  it("delivers five distinct V2 accessories and controls through the actual multipart edit", async () => {
    replies.push(...Array.from({ length: 5 }, () => image()), new Response(null, { status: 204 }));
    assert.equal(await editAnswer("application", "only", shelf), "ok");
    const form = calls[5]?.init.body;
    assert.ok(form instanceof FormData);
    const raw = form.get("payload_json");
    assert.ok(typeof raw === "string");
    assert.match(raw, /"flags":32768/);
    assert.equal(raw.match(/"type":11,/g)?.length, 5);
    assert.equal(raw.match(/"label":"Details"/g)?.length, 5);
    for (let i = 0; i < 5; i++) {
      const file: ReturnType<FormData["get"]> = form.get("files[" + i + "]");
      assert.ok(file instanceof File);
      assert.equal(file.name, "cover-" + (i + 1) + ".jpg");
      assert.ok(raw.includes("attachment://" + file.name));
    }
  });

  it("retains public cover URLs after transient download failures, never the redirect target", async () => {
    replies.push(
      new Error("Request timed out"),
      ...[429, 503, 403, 408].map((status) => new Response(null, { status })),
      new Response(null, { status: 204 }),
    );
    assert.equal(await editAnswer("application", "only", shelf), "ok");
    const raw = calls[5]?.init.body;
    assert.ok(typeof raw === "string");
    assert.match(raw, /"flags":32768/);
    assert.equal(raw.match(/"type":11,/g)?.length, 5);
    for (let i = 1; i <= 5; i++)
      assert.ok(raw.includes("https://covers.openlibrary.org/b/id/" + i + "-M.jpg?default=false"));
    assert.doesNotMatch(raw, /attachment:|timed out/);
  });

  it("keeps a mixture of local and deferred covers without reviving unsafe or missing images", async () => {
    replies.push(
      image(),
      new Response(null, { status: 429 }),
      new Response(null, { status: 404 }),
      Response.redirect("https://private.example.org/", 302),
      image(IMAGE, "text/html"),
      new Response(null, { status: 204 }),
    );
    assert.equal(await editAnswer("application", "only", shelf), "ok");
    const form = calls[5]?.init.body;
    assert.ok(form instanceof FormData);
    const raw = form.get("payload_json");
    assert.ok(typeof raw === "string");
    assert.equal(raw.match(/"type":11,/g)?.length, 2);
    assert.ok(raw.includes("attachment://cover-1.jpg"));
    assert.ok(raw.includes("https://covers.openlibrary.org/b/id/2-M.jpg?default=false"));
    assert.doesNotMatch(raw, /private.example|[345]-M.jpg|cover-[345]/);
    assert.equal(raw.match(/"label":"Details"/g)?.length, 5);
  });

  it("sends native sections alongside files and keeps the public thumbnail without upload permission", async () => {
    replies.push(image(), new Response(null, { status: 403 }), new Response(null, { status: 204 }));
    assert.equal(await editAnswer("application", "only", picks), "ok");
    const form = calls[1]?.init.body;
    assert.ok(form instanceof FormData);
    const payload = form.get("payload_json");
    assert.ok(typeof payload === "string");
    const cards = sections(JSON.parse(payload) as Record<string, unknown>);
    assert.match(cards.text, /journey north/);
    assert.match(payload, /attachment:\/\/cover-12\.jpg/);
    const without = calls[2]?.init.body;
    assert.ok(typeof without === "string");
    assert.ok(
      without.includes('"url":"https://covers.openlibrary.org/b/id/12-M.jpg?default=false"'),
    );
    assert.doesNotMatch(without, /attachment:|files\[/);
    assert.deepEqual(sections(JSON.parse(without) as Record<string, unknown>), cards);
  });

  it("keeps the select but drops unsupported layout fields and missing images", async () => {
    replies.push(...[404, 400, 204].map((status) => new Response(null, { status })));
    assert.equal(await editAnswer("application", "only", picks), "ok");
    const compact = calls[2]?.init.body;
    assert.ok(typeof compact === "string");
    assert.match(compact, /journey north/);
    assert.match(compact, /"suits"/);
    assert.doesNotMatch(
      compact,
      /attachment:|thumb|embeds|covers\.openlibrary\.org|32768|Details 1/,
    );
  });
  it("leaves normal JSON and direct trusted cover URLs untouched", async () => {
    const original = {
      ...cards(),
      embeds: [{ title: "A", color: 1, thumbnail: { url: "https://covers.libro.fm/book.jpg" } }],
    };
    const upload = await withCovers(original);
    assert.equal(upload.body, original);
    assert.equal(upload.fallback, original);
    assert.equal(calls.length, 0);
  });

  it("reuses duplicates, drops missing files and caps the upload at five requests", async () => {
    const original = cards(
      "cover-1.jpg",
      "cover-2.jpg",
      "cover-1.jpg",
      "cover-3.jpg",
      "cover-4.jpg",
      "cover-5.jpg",
      "cover-6.jpg",
    );
    const before = JSON.stringify(original);
    replies.push(image(), new Response(null, { status: 404 }), image(), image(), image());
    const { body, fallback } = await withCovers(original);
    assert.equal(calls.length, 5);
    assert.ok(body instanceof FormData);
    assert.equal(body.get("files[4]"), null);
    const json = body.get("payload_json");
    assert.ok(typeof json === "string");
    const payload = JSON.parse(json) as Message & {
      attachments: { id: number; filename: string }[];
    };
    const names = ["cover-1.jpg", "cover-3.jpg", "cover-4.jpg", "cover-5.jpg"];
    assert.deepEqual(
      payload.attachments,
      names.map((filename, id) => ({ id, filename })),
    );
    for (const [i, name] of names.entries()) {
      const file = body.get("files[" + String(i) + "]");
      assert.ok(file instanceof File);
      assert.equal(file.name, name);
      assert.equal(file.type, "image/jpeg");
    }
    assert.equal(payload.embeds?.[2]?.thumbnail?.url, "attachment://cover-1.jpg");
    assert.equal(payload.embeds?.[1]?.thumbnail, undefined);
    assert.equal(payload.embeds?.[6]?.thumbnail, undefined);
    assert.doesNotMatch(JSON.stringify(fallback), /attachment:|cover-/);
    assert.equal(JSON.stringify(original), before);
    assert.doesNotMatch(JSON.stringify(calls), /private-handle|Private reading list/);
  });

  it("falls back to JSON if every cover is missing", async () => {
    replies.push(new Response(null, { status: 404 }));
    const upload = await withCovers(cards("cover-44.jpg"));
    assert.equal(upload.body, upload.fallback);
    assert.doesNotMatch(JSON.stringify(upload.body), /attachment:/);
  });

  it("reserves the final retry for text and controls after transient failures", async () => {
    replies.push(image(), ...[404, 429, 502, 204].map((status) => new Response(null, { status })));
    assert.equal(await editAnswer("application", "test/only", cards("cover-77.jpg"), 1500), "ok");
    assert.equal(calls.length, 5);
    for (const call of calls.slice(1, 4)) assert.ok(call.init.body instanceof FormData);
    const fallback = calls[4]?.init.body;
    assert.ok(typeof fallback === "string");
    assert.match(fallback, /private-handle/);
    assert.doesNotMatch(fallback, /attachment:|files\[/);
  });

  it("switches to JSON when attachment permission is denied even on a retry", async () => {
    replies.push(
      image(),
      new Response(null, { status: 404 }),
      new Response(null, { status: 403 }),
      new Response(null, { status: 204 }),
    );
    const result = await editAnswer("application", "test/only", cards("cover-77.jpg"), 1500);
    assert.equal(result, "ok");
    assert.equal(calls.length, 4);
    assert.equal(calls[0]?.url, "https://covers.openlibrary.org/b/id/77-M.jpg?default=false");
    for (const { url, init } of calls.slice(1)) {
      assert.equal(url, API + "/webhooks/application/test%2Fonly/messages/@original");
      assert.equal(init.method, "PATCH");
      assert.equal(init.redirect, "manual");
      assert.equal(new Headers(init.headers).get("Authorization"), null);
    }
    const multipart = calls[1]?.init;
    assert.ok(multipart?.body instanceof FormData);
    assert.equal(calls[2]?.init.body, multipart.body);
    assert.equal(new Headers(multipart.headers).get("Content-Type"), null);
    const request = new Request("https://discord.example.org/", {
      method: "PATCH",
      body: multipart.body,
    });
    assert.match(request.headers.get("Content-Type") ?? "", /^multipart\/form-data; boundary=/);
    assert.ok((await request.formData()).has("files[0]"));
    const fallback = calls[3]?.init;
    assert.equal(new Headers(fallback?.headers).get("Content-Type"), "application/json");
    assert.ok(typeof fallback?.body === "string");
    assert.match(fallback.body, /private-handle/);
    assert.doesNotMatch(fallback.body, /attachment:|files\[/);
  });
});
