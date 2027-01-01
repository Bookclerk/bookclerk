// Feeds' hubs: seed corpus replay and seeded mutation fuzzing of the links
// that name them and the calls they make, asking them, and the route they
// call.
//
// Anyone can write a feed, name any host as its hub and call the route, so
// all of it is untrusted (fuzzing ADR decision 6). Readers written apart
// from the parsers must find the same.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { importSecret } from "./access.ts";
import {
  askHub,
  asked,
  confirmed,
  headerLinks,
  isAskDue,
  isSilent,
  LEASE_SECONDS,
  LEFT_ALONE,
  leftAlone,
  noticePath,
  parseHubCall,
  parsePush,
  pushOf,
  readNotice,
  type Push,
} from "./podcast-hubs.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";
import { handle, type Env } from "./worker.ts";

/** One day, in seconds. */
const DAY = 86_400;

/** The time in these tests. */
const NOW = 1_798_500_000;

/** The feed in these tests, and its hub. */
const [FEED, HUB] = ["https://feeds.example.com/5.xml", "https://hub.example.com/"];

/** The signing secret in these tests. */
const SECRET = "s".repeat(40);

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "<",
  ">",
  ";",
  ",",
  '"',
  "=",
  "&",
  "%",
  "%0d%0a",
  "rel=hub",
  "rel=self",
  "hub.mode=subscribe",
  "hub.challenge=<script>",
  "hub.lease_seconds=0",
  "hub.lease_seconds=1e9",
  "hub.topic=",
  "<https://hub.example.org/>; rel=hub",
  " ",
];

/**
 * Reads a well-formed `Link` header one character at a time.
 *
 * @param header - The header.
 * @returns Its links' addresses and parameters, or undefined when it breaks
 *   the form, of which the parser may make what it can.
 */
function linkValues(header: string): { address: string; rel: string | undefined }[] | undefined {
  const out: { address: string; rel: string | undefined }[] = [];
  let at = 0;
  const space = (): void => {
    while (header[at] === " ") at++;
  };
  const token = (): string => {
    const from = at;
    while (/[a-z0-9*_.+:/-]/i.test(header.charAt(at))) at++;
    return header.slice(from, at);
  };
  for (;;) {
    space();
    if (header[at] !== "<") return undefined;
    const end = header.indexOf(">", at);
    if (end < 0 || header.slice(at + 1, end).includes("<")) return undefined;
    const address = header.slice(at + 1, end);
    at = end + 1;
    let rel: string | undefined;
    for (space(); header[at] === ";"; space()) {
      at++;
      space();
      const name = token().toLowerCase();
      if (name === "" || /[:/]/.test(name)) return undefined;
      space();
      if (header[at] !== "=") return undefined;
      at++;
      space();
      let value: string;
      if (header[at] === '"') {
        const close = header.indexOf('"', at + 1);
        if (close < 0) return undefined;
        value = header.slice(at + 1, close);
        at = close + 1;
      } else {
        value = token();
        if (value === "") return undefined;
      }
      // A quoted text that looks like a parameter is beyond this reader.
      if (name !== "rel" && /rel/i.test(value)) return undefined;
      if (name === "rel") rel ??= value;
    }
    out.push({ address, rel });
    if (at === header.length) return out;
    if (header[at] !== ",") return undefined;
    at++;
  }
}

/**
 * Checks the header parser on one text.
 *
 * @param header - The text.
 * @param label - Name for failures.
 */
function checkHeader(header: string, label: string): void {
  const links = headerLinks(header, FEED);
  for (const address of [links.hub, links.self])
    assert.ok(address === undefined || new URL(address).href === address, label);
  const values = linkValues(header);
  if (values === undefined) return;
  const first = (kind: string): string | undefined =>
    values
      .filter(({ rel }) => (rel ?? "").toLowerCase().split(/\s+/).includes(kind))
      .map(({ address }) => URL.parse(address, FEED)?.href)
      .find((address) => address !== undefined);
  assert.deepEqual([links.hub, links.self], [first("hub"), first("self")], label);
}

/**
 * Checks the call parser on one query.
 *
 * @param query - The query.
 * @param label - Name for failures.
 */
function checkCall(query: string, label: string): void {
  const call = parseHubCall(new URLSearchParams(query));
  // The first pair of each name, taken apart by hand.
  const said = new Map<string, string>();
  for (const pair of query.replace(/^\?/, "").split("&")) {
    const [name = "", ...rest] = pair.split("=");
    const [key = "", value = ""] = [name, rest.join("=")].map((text) =>
      new TextDecoder("utf-8", { ignoreBOM: true }).decode(percentBytes(text.replaceAll("+", " "))),
    );
    if (!said.has(key)) said.set(key, value);
  }
  const mode = said.get("hub.mode");
  const topic = said.get("hub.topic");
  const challenge = said.get("hub.challenge") ?? "";
  const lease = Number(said.get("hub.lease_seconds"));
  if (topic === undefined || topic.length > 2048) {
    assert.equal(call, undefined, label);
  } else if (mode === "denied") {
    assert.deepEqual(call, { kind: "denied", topic }, label);
  } else {
    const safe = [...challenge].every((c) => /[A-Za-z0-9]/.test(c) || "+-./=_".includes(c));
    const good = mode === "subscribe" && safe && challenge !== "" && challenge.length <= 512;
    if (!good) assert.equal(call, undefined, label);
    else if (call !== undefined) {
      assert.ok(call.kind === "confirm" && call.lease > 0 && call.lease <= 90 * DAY, label);
      assert.deepEqual([call.topic, call.challenge], [topic, challenge], label);
    } else assert.equal(lease, 0, label);
  }
}

/**
 * Text with percent escapes as bytes.
 *
 * @param text - The text.
 * @returns The bytes.
 */
function percentBytes(text: string): Uint8Array {
  const bytes = [...new TextEncoder().encode(text)];
  const out: number[] = [];
  for (let at = 0; at < bytes.length; at++) {
    const digits = String.fromCharCode(...bytes.slice(at + 1, at + 3));
    if (bytes[at] === 0x25 && /^[0-9a-f]{2}$/i.test(digits)) {
      out.push(parseInt(digits, 16));
      at += 2;
    } else out.push(bytes[at] ?? 0);
  }
  return Uint8Array.from(out);
}

/** A hub that was never asked. */
const NEW: Push = { hub: HUB, topic: FEED, next: NOW, tries: 0, missed: 0 };

/** The hub's route reads no catalog file, so it asks for nothing to read them with. */
const noDeps = (): never => {
  throw new Error("asked for the bucket");
};

describe("hubs fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("hub_link")) checkHeader(text, name);
    for (const [name, text] of seeds("hub_call")) checkCall(text, name);
    assert.deepEqual(headerLinks(seed("hub_link", "both.txt"), "https://other.example.com/"), {
      hub: "https://pubsubhubbub.appspot.com/",
      self: FEED,
    });
    assert.deepEqual(headerLinks(seed("hub_link", "relative.txt"), FEED), {
      hub: "http://hub.example.net/",
      self: "https://feeds.example.com/feed.xml",
    });
    assert.deepEqual(parseHubCall(new URLSearchParams(seed("hub_call", "confirm.txt"))), {
      kind: "confirm",
      topic: FEED,
      challenge: "14529368052783",
      lease: LEASE_SECONDS,
    });
  });

  it("survives seeded mutations", () => {
    for (let s = 1; s <= 6000; s++) {
      const rand = rng(s);
      const [header, link] = choose(rand, seeds("hub_link"));
      checkHeader(mutate(rand, link, FRAGMENTS), `${header} seed ${s}`);
      const [name, query] = choose(rand, seeds("hub_call"));
      checkCall(mutate(rand, query, FRAGMENTS), `${name} seed ${s}`);
    }
  });

  it("knows only the addresses it made", async () => {
    const key = await importSecret(SECRET);
    const path = await noticePath(key, 5, FEED);
    const address = await readNotice(key, path);
    assert.equal(address?.show, 5);
    assert.equal(await noticePath(key, 5, FEED), path);
    assert.equal(await readNotice(await importSecret("t".repeat(40)), path), undefined);
    for (let s = 1; s <= 500; s++) {
      const changed = mutate(rng(s), path, ["/", "5", "=", "A", "%2F"]);
      if (changed !== path) assert.equal(await readNotice(key, changed), undefined, changed);
    }
    const other = await noticePath(key, 6, FEED);
    assert.equal(await readNotice(key, path.replace("/5/", "/6/")), undefined);
    assert.notEqual(other, path.replace("/5/", "/6/"));
  });
});

describe("a feed's hub", () => {
  it("is the header's before the document's, over https on the open internet", () => {
    const push = (header: object, document: object, before?: Push): Push | undefined =>
      pushOf(before, FEED, header, document, NOW);
    assert.deepEqual(push({}, { hub: HUB }), NEW);
    assert.equal(
      push({ hub: "http://hub.example.org/x" }, { hub: HUB })?.hub,
      "https://hub.example.org/x",
    );
    // Another host's page is no hub, and a header without a hub leaves the document's.
    assert.equal(push({ self: "https://a.example.com/" }, { hub: HUB })?.topic, FEED);
    for (const hub of [
      "https://127.0.0.1/",
      "https://hub.internal/",
      "ftp://hub.example.com/",
      "x",
    ])
      assert.equal(push({}, { hub }), undefined, hub);
    assert.equal(push({}, {}), undefined);
    const held = { ...NEW, next: NOW + 9, missed: 2 };
    assert.equal(push({}, { hub: HUB, self: FEED }, held), held);
    assert.deepEqual(push({}, { hub: HUB, self: `${FEED}?a` }, held), {
      ...NEW,
      topic: `${FEED}?a`,
    });
  });

  it("is asked again before its lease ends, and ever later while it does not confirm", () => {
    const once = asked(NEW, NOW);
    assert.deepEqual([once.tries, once.next], [1, NOW + DAY]);
    assert.equal(asked({ ...NEW, tries: 3 }, NOW).next, NOW + 8 * DAY);
    assert.equal(asked({ ...NEW, tries: 99 }, NOW).next, NOW + 32 * DAY);
    const until = NOW + 10 * DAY;
    const leased = confirmed(once, until, NOW);
    assert.deepEqual(leased, { ...NEW, next: NOW + 8 * DAY, until });
    assert.ok(!isAskDue(leased, NOW) && isAskDue(leased, NOW + 8 * DAY));
    // A lease of seconds does not have it asked every hour.
    assert.equal(confirmed(once, NOW + 5, NOW).next, NOW + DAY);
    assert.equal(confirmed(once, NOW - 5, NOW), once);
    assert.deepEqual(confirmed(leased, 0, NOW), { ...NEW, next: NOW + LEFT_ALONE });
    assert.ok(!isSilent({ ...leased, missed: 2 }) && isSilent({ ...leased, missed: 3 }));
    assert.deepEqual(leftAlone({ ...leased, missed: 3 }, NOW), { ...NEW, next: NOW + LEFT_ALONE });
    assert.deepEqual(parsePush(JSON.parse(JSON.stringify(leased))), leased);
  });

  it("is asked with a form, and says whether to go on", async () => {
    const at: string[] = [];
    const answer = (...responses: (() => Response)[]): Promise<string> => {
      at.length = 0;
      return askHub(NEW, "https://api.example.com/x", async (url, init) => {
        at.push(String(url));
        assert.deepEqual([init?.method, init?.redirect], ["POST", "manual"]);
        const form = new URLSearchParams(init?.body as string);
        assert.deepEqual(Object.fromEntries(form), {
          "hub.mode": "subscribe",
          "hub.topic": FEED,
          "hub.callback": "https://api.example.com/x",
          "hub.lease_seconds": String(LEASE_SECONDS),
        });
        return (responses.shift() ?? responses[0] ?? (() => new Response()))();
      });
    };
    const status = (code: number, location?: string) => (): Response =>
      new Response(null, { status: code, headers: location === undefined ? {} : { location } });
    assert.equal(await answer(status(202)), "accepted");
    assert.equal(await answer(status(404)), "refused");
    for (const code of [429, 500, 503]) assert.equal(await answer(status(code)), "busy");
    assert.equal(
      await answer(() => {
        throw new Error("no route");
      }),
      "busy",
    );
    assert.equal(await answer(status(307, "/other"), status(202)), "accepted");
    assert.deepEqual(at, [HUB, "https://hub.example.com/other"]);
    // Never on to a private network, over http, or without end.
    assert.equal(await answer(status(308, "https://10.0.0.1/")), "refused");
    assert.equal(await answer(status(307, "http://hub.example.com/")), "refused");
    assert.equal(at.length, 1);
    assert.equal(await answer(...Array.from({ length: 9 }, () => status(307, "/"))), "refused");
    assert.equal(at.length, 4);
    assert.equal(await answer(status(302, "/")), "refused");
  });
});

describe("the route hubs call", () => {
  /** What the object was told. */
  let told: unknown[][] = [];
  /** The Worker's bindings, with the feed checks on. */
  const env = (over: object = {}): Env =>
    ({
      TOKEN_SECRET: SECRET,
      SCHEDULED_IMPORTS: "podcast-feeds",
      LIMIT_BASIC: { limit: async () => ({ success: true }) },
      PODCAST_NOTICES: {
        getByName: () => ({ add: async (...call: unknown[]) => void told.push(call) }),
      },
      ...over,
    }) as unknown as Env;
  const call = async (
    method: string,
    query = "",
    bindings = env(),
    show = 5,
  ): Promise<Response> => {
    told = [];
    const path = await noticePath(await importSecret(SECRET), show, FEED);
    const url = `https://api.example.com${path}${query}`;
    const body = method === "POST" ? "<rss/>" : undefined;
    return handle(
      new Request(url, { method, ...(body === undefined ? {} : { body }) }),
      bindings,
      noDeps,
    );
  };

  it("answers the challenge of what was asked for, and nothing else", async () => {
    const good = await call("GET", `?${seed("hub_call", "confirm.txt")}`);
    assert.deepEqual([good.status, await good.text()], [200, "14529368052783"]);
    assert.equal(good.headers.get("content-type"), "application/octet-stream");
    assert.equal(good.headers.get("x-content-type-options"), "nosniff");
    const [[show, until] = []] = told;
    const lease = Number(until) - Date.now() / 1000;
    assert.ok(show === 5 && Math.abs(lease - LEASE_SECONDS) < 60);

    const denied = await call("GET", `?${seed("hub_call", "denied.txt")}`);
    assert.deepEqual([denied.status, told], [200, [[5, 0]]]);
    const another = seed("hub_call", "confirm.txt").replace("5.xml", "6.xml");
    for (const query of [seed("hub_call", "unsubscribe.txt"), another, ""])
      assert.deepEqual([(await call("GET", `?${query}`)).status, told], [404, []], query);
  });

  it("keeps that a feed changed", async () => {
    assert.deepEqual([(await call("POST")).status, told], [202, [[5]]]);
    assert.equal((await call("DELETE")).status, 405);
    const wrong = new Request("https://api.example.com/catalog/v1/podcasts/notices/5/x/y");
    assert.equal((await handle(wrong, env(), noDeps)).status, 404);
  });

  it("listens to nobody while the checks are off, or to one who calls without end", async () => {
    for (const over of [
      { SCHEDULED_IMPORTS: "" },
      { PODCAST_NOTICES: undefined },
      { PODCAST_RELEASE: "a".repeat(64) },
    ])
      assert.deepEqual([(await call("POST", "", env(over))).status, told], [410, []]);
    const LIMIT_BASIC = { limit: async () => ({ success: false }) };
    assert.deepEqual([(await call("POST", "", env({ LIMIT_BASIC }))).status, told], [429, []]);
  });
});
