/**
 * Unit tests for the Wikipedia client against a scripted `fetch`.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  MAX_BODY_BYTES,
  REQUEST_GAP_MS,
  passages,
  person,
  readCapped,
  type ClientOptions,
  type Fetch,
} from "../src/client.ts";
import { ProviderFailure } from "../src/wikipedia.ts";

/**
 * A fixture's text.
 *
 * @param name - File under `test/fixtures/`.
 * @returns The JSON text.
 */
function fixture(name: string): string {
  return readFileSync(new URL(`./fixtures/${name}`, import.meta.url), "utf8");
}

/** One request the scripted `fetch` saw. */
interface Seen {
  /** Requested URL. */
  url: string;
  /** Request headers. */
  headers: Headers;
}

/**
 * Client options whose `fetch` answers each request from `route`, and that
 * record every request and every wait.
 *
 * @param route - Builds the response for a URL, or throws to simulate a network error.
 * @returns The options, the requests seen and the waits asked for.
 */
function scripted(route: (url: URL) => Response): {
  options: ClientOptions;
  seen: Seen[];
  waits: number[];
} {
  const seen: Seen[] = [];
  const waits: number[] = [];
  const fetch: Fetch = (url, init) => {
    seen.push({ url, headers: new Headers(init.headers) });
    return Promise.resolve().then(() => route(new URL(url)));
  };
  const sleep = (ms: number): Promise<void> => {
    waits.push(ms);
    return Promise.resolve();
  };
  return {
    options: { fetch, version: "0.1.0", contactEmail: "ops@example.org", sleep },
    seen,
    waits,
  };
}

/**
 * A JSON response.
 *
 * @param text - Body text.
 * @returns The response.
 */
function json(text: string): Response {
  return new Response(text, { status: 200, headers: { "content-type": "application/json" } });
}

/** Routes a full happy path: OL search, items, then articles. */
function happy(url: URL): Response {
  const params = url.searchParams;
  if (url.hostname === "www.wikidata.org" && params.get("list") === "search") {
    return json(fixture("search_ol.json"));
  }
  if (url.hostname === "www.wikidata.org" && params.get("action") === "wbgetentities") {
    return json(fixture("entities_found.json"));
  }
  if (url.hostname === "en.wikipedia.org") return json(fixture("article_en.json"));
  if (url.hostname === "de.wikipedia.org") return json(fixture("article_de.json"));
  return new Response("", { status: 404 });
}

test("passages finds the work by its Open Library id and reads each language's plot", async () => {
  const { options, seen, waits } = scripted(happy);
  const answer = await passages(options, {
    identifiers: [
      { scheme: "openLibraryWork", value: "ol21745884w" },
      { scheme: "isbn", value: "9780593135204" },
    ],
    languages: ["en-US", "de", "xx-invalid-but-ok", "fr"],
  });
  assert.equal(answer.passages.length, 2);
  const [en, de] = answer.passages;
  assert.equal(en?.language, "en");
  assert.equal(en?.revision, "1261234567");
  assert.equal(en?.licence, "CC-BY-SA-4.0");
  assert.equal(
    en?.sourceUrl,
    "https://en.wikipedia.org/w/index.php?title=Project+Hail+Mary&oldid=1261234567",
  );
  assert.match(en?.text ?? "", /^Ryland Grace wakes up/);
  assert.match(en?.text ?? "", /Grace chooses to save Rocky/, "subsections are kept");
  assert.doesNotMatch(en?.text ?? "", /Weir began writing/, "the next section is not");
  assert.doesNotMatch(en?.text ?? "", /==/);
  assert.equal(de?.language, "de");
  assert.equal(de?.title, "Der Astronaut");
  // One search, one item read, two articles, one after another.
  assert.equal(seen.length, 4);
  assert.deepEqual(waits, [REQUEST_GAP_MS, REQUEST_GAP_MS, REQUEST_GAP_MS]);
  const search = new URL(seen[0]?.url ?? "");
  assert.equal(search.searchParams.get("srsearch"), "haswbstatement:P648=OL21745884W");
  assert.equal(search.searchParams.get("maxlag"), "5");
  assert.match(seen[0]?.headers.get("user-agent") ?? "", /ops@example\.org/);
  const read = new URL(seen[1]?.url ?? "");
  assert.equal(read.searchParams.get("ids"), "Q104585306|Q105000001");
  assert.equal(read.searchParams.get("sitefilter"), "enwiki|dewiki|xxwiki");
});

test("an edition item leads to its work, read in a second request", async () => {
  let reads = 0;
  const { options, seen } = scripted((url) => {
    if (url.searchParams.get("list") === "search") {
      return json(JSON.stringify({ query: { search: [{ title: "Q105000001" }] } }));
    }
    if (url.searchParams.get("action") === "wbgetentities") {
      reads += 1;
      return json(fixture(reads === 1 ? "entities_edition.json" : "entities_work.json"));
    }
    return json(fixture("article_en.json"));
  });
  const answer = await passages(options, {
    identifiers: [{ scheme: "openLibraryEdition", value: "OL32091245M" }],
    languages: [],
  });
  assert.equal(answer.passages.length, 1);
  assert.equal(new URL(seen[2]?.url ?? "").searchParams.get("ids"), "Q104585306");
});

test("ISBNs are asked in one Query Service query when no Open Library id matches", async () => {
  const { options, seen } = scripted((url) => {
    if (url.hostname === "query.wikidata.org") {
      return json(
        JSON.stringify({
          results: {
            bindings: [
              {
                item: { type: "uri", value: "http://www.wikidata.org/entity/Q105000001" },
                isbn: { type: "literal", value: "978-0-593-13520-4" },
              },
              {
                item: { type: "uri", value: "http://www.wikidata.org/entity/Q104585306" },
                isbn: { type: "literal", value: "0-441-17271-7" },
              },
            ],
          },
        }),
      );
    }
    if (url.searchParams.get("list") === "search") return json(fixture("search_empty.json"));
    if (url.searchParams.get("action") === "wbgetentities") {
      return json(fixture("entities_found.json"));
    }
    return json(fixture("article_no_plot.json"));
  });
  const answer = await passages(options, {
    identifiers: [
      { scheme: "openLibraryWork", value: "OL1W" },
      { scheme: "isbn", value: "0-441-17271-7" },
      { scheme: "isbn", value: "9780593135204" },
      { scheme: "isbn", value: "9780593135205" },
    ],
    languages: ["en"],
  });
  assert.deepEqual(answer, { passages: [] }, "an article with no plot section gives nothing");
  const urls = seen.map((s) => new URL(s.url));
  assert.equal(urls[0]?.searchParams.get("srsearch"), "haswbstatement:P648=OL1W");
  const isbnQueries = urls.filter((u) => u.hostname === "query.wikidata.org");
  assert.equal(isbnQueries.length, 1, "one query for every ISBN");
  const sparql = isbnQueries[0]?.searchParams.get("query") ?? "";
  assert.match(sparql, /"978-0-441-17271-9"/);
  assert.match(sparql, /wdt:P957/);
  assert.match(sparql, /"0-441-17271-7"/);
  assert.match(seen[1]?.headers.get("user-agent") ?? "", /ops@example\.org/);
  // The item found by the first ISBN is read first.
  const read = urls.find((u) => u.searchParams.get("action") === "wbgetentities");
  assert.equal(read?.searchParams.get("ids"), "Q104585306|Q105000001");
});

test("nothing is asked when no identifier can be looked up", async () => {
  const { options, seen } = scripted(happy);
  assert.deepEqual(
    await passages(options, {
      identifiers: [
        { scheme: "asin", value: "B08FHBV4ZX" },
        { scheme: "isbn", value: "123" },
      ],
      languages: ["en"],
    }),
    { passages: [] },
  );
  assert.equal(seen.length, 0);
});

test("a missing page and a 404 give no passage", async () => {
  const { options } = scripted((url) => {
    if (url.searchParams.get("list") === "search") return json(fixture("search_ol.json"));
    if (url.searchParams.get("action") === "wbgetentities") {
      return json(fixture("entities_found.json"));
    }
    if (url.hostname === "de.wikipedia.org") return new Response("", { status: 404 });
    return json(fixture("article_missing.json"));
  });
  assert.deepEqual(
    await passages(options, {
      identifiers: [{ scheme: "openLibraryWork", value: "OL21745884W" }],
      languages: ["en", "de"],
    }),
    { passages: [] },
  );
});

/**
 * Asserts that `promise` rejects with a `ProviderFailure` of `code`.
 *
 * @param promise - The call under test.
 * @param code - Expected failure code.
 * @param message - Pattern the message must match.
 * @returns The failure.
 */
async function rejectsWith(
  promise: Promise<unknown>,
  code: string,
  message: RegExp,
): Promise<ProviderFailure> {
  let caught: ProviderFailure | undefined;
  await assert.rejects(promise, (err: unknown) => {
    assert.ok(err instanceof ProviderFailure);
    assert.equal(err.code, code);
    assert.match(err.message, message);
    caught = err;
    return true;
  });
  assert.ok(caught);
  return caught;
}

const ASK = {
  identifiers: [{ scheme: "openLibraryWork" as const, value: "OL21745884W" }],
  languages: ["en"],
};

test("HTTP failures map to provider failures", async () => {
  const limited = await rejectsWith(
    passages(scripted(() => new Response("", { status: 429 })).options, ASK),
    "rate_limited",
    /HTTP 429/,
  );
  assert.equal(limited.retryAfterMs, 5000);
  await rejectsWith(
    passages(
      scripted(() => new Response("", { status: 503, headers: { "retry-after": "7" } })).options,
      ASK,
    ),
    "rate_limited",
    /HTTP 503/,
  );
  await rejectsWith(
    passages(scripted(() => new Response("", { status: 500 })).options, ASK),
    "unavailable",
    /HTTP 500/,
  );
  await rejectsWith(
    passages(
      scripted(() => {
        throw new TypeError("connection reset");
      }).options,
      ASK,
    ),
    "unavailable",
    /connection reset/,
  );
  await rejectsWith(
    passages(scripted(() => json("not json")).options, ASK),
    "unavailable",
    /not JSON/,
  );
  await rejectsWith(
    passages(
      scripted(
        () =>
          new Response("{}", {
            status: 200,
            headers: { "content-length": String(MAX_BODY_BYTES + 1) },
          }),
      ).options,
      ASK,
    ),
    "unavailable",
    /too large/,
  );
  await rejectsWith(
    passages(scripted(() => json(fixture("maxlag.json"))).options, ASK),
    "rate_limited",
    /maxlag/,
  );
  await rejectsWith(
    passages(scripted(() => json(JSON.stringify({ error: { code: "badvalue" } }))).options, ASK),
    "unavailable",
    /badvalue/,
  );
});

test("a body that fails or grows past the cap while streaming is unavailable", async () => {
  const failing = new ReadableStream<Uint8Array>({
    pull(controller) {
      controller.error(new Error("stream broke"));
    },
  });
  await rejectsWith(
    passages(scripted(() => new Response(failing, { status: 200 })).options, ASK),
    "unavailable",
    /stream broke/,
  );
  const big = new Uint8Array(MAX_BODY_BYTES + 1);
  await rejectsWith(
    passages(scripted(() => new Response(big, { status: 200 })).options, ASK),
    "unavailable",
    /too large/,
  );
});

test("readCapped reads small bodies whole and stops past the cap", async () => {
  assert.deepEqual(await readCapped(new Response(null), 4), new Uint8Array());
  assert.deepEqual(await readCapped(new Response("abc"), 4), new TextEncoder().encode("abc"));
  assert.equal(await readCapped(new Response("abcde"), 4), undefined);
});

test("the default sleep waits between requests", async () => {
  const { options } = scripted((url) =>
    url.searchParams.get("list") === "search"
      ? json(fixture("search_ol.json"))
      : json(JSON.stringify({ entities: {} })),
  );
  delete options.sleep;
  const started = Date.now();
  assert.deepEqual(await passages(options, ASK), { passages: [] });
  assert.ok(Date.now() - started >= REQUEST_GAP_MS - 50);
});

/** A `person` request for a narrator known only by name. */
const NARRATOR = {
  name: "Scott Brick",
  roles: ["narrator" as const],
  ids: [],
  workIdentifiers: [],
  languages: ["en"],
};

/** Routes a person found by name with an article and a picture. */
function knownPerson(url: URL): Response {
  if (url.hostname === "query.wikidata.org") return json(fixture("person_query.json"));
  if (url.hostname === "www.wikidata.org") return json(fixture("person_entities.json"));
  if (url.hostname === "commons.wikimedia.org") return json(fixture("picture.json"));
  return json(fixture("introduction_en.json"));
}

test("person reads the introduction and the picture's credit", async () => {
  const { options, seen, waits } = scripted(knownPerson);
  assert.deepEqual(await person(options, NARRATOR), {
    biographies: [
      {
        language: "en",
        text: "Scott Brick is an American actor and narrator.\n\nHe has recorded hundreds of audiobooks.",
        sourceName: "Wikipedia",
        sourceUrl: "https://en.wikipedia.org/w/index.php?title=Scott+Brick&oldid=1300000001",
        revision: "1300000001",
        licence: "CC-BY-SA-4.0",
      },
    ],
    pictures: [
      {
        imageUrl:
          "https://upload.wikimedia.org/wikipedia/commons/thumb/a/ab/Scott_Brick.jpg/960px-Scott_Brick.jpg",
        sourceName: "Wikimedia Commons",
        sourceUrl: "https://commons.wikimedia.org/wiki/File:Scott_Brick.jpg",
        credit: "Ann & Ben",
        licence: "CC BY-SA 4.0",
      },
    ],
  });
  assert.equal(seen.length, 4);
  assert.equal(waits.length, 3);
  const picture = new URL(seen[3]?.url ?? "");
  assert.equal(picture.searchParams.get("titles"), "File:Scott Brick.jpg");
});

test("a person nobody can be sure of costs one request, an unasked one none", async () => {
  const nobody = { biographies: [], pictures: [] };
  const { options, seen } = scripted(() => json(JSON.stringify({ results: { bindings: [] } })));
  assert.deepEqual(await person(options, NARRATOR), nobody);
  assert.equal(seen.length, 1);
  assert.deepEqual(await person(options, { ...NARRATOR, roles: ["author"] }), nobody);
  assert.equal(seen.length, 1);
});

test("a person with a missing item, article or picture keeps what is there", async () => {
  const gone = scripted((url) =>
    url.hostname === "www.wikidata.org" ? new Response("", { status: 404 }) : knownPerson(url),
  );
  assert.deepEqual(await person(gone.options, NARRATOR), { biographies: [], pictures: [] });
  const bare = scripted((url) =>
    url.hostname.endsWith(".wikipedia.org") || url.hostname === "commons.wikimedia.org"
      ? json(fixture("article_missing.json"))
      : knownPerson(url),
  );
  assert.deepEqual(await person(bare.options, NARRATOR), { biographies: [], pictures: [] });
});
