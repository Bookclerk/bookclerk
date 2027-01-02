// Signed interaction tests for channel guides and private navigation and details.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";

import { COMMANDS } from "./commands.ts";
import { isObject } from "./library-key.ts";
import { GLOBAL_QUERY_REQUIRED } from "./recommend.ts";
import { sections } from "./test-support/sections.ts";
import { CLUB_TEXT, TEXT } from "./render.ts";
import { Routing } from "./routing.ts";
import {
  buttonUrls,
  emptyRouting,
  FakeLibrary,
  fakeDiscord,
  ID,
  interact,
  link,
  testEnv,
  type,
  type DiscordCall,
} from "./test-support/bot.ts";

/** Catalog id shared by the public result and private selection. */
const work = "W" + "0".repeat(26);
/** A plugin-issued handle in a private library result. */
const handle = "k".repeat(91);
/** A separate, write-only selection sealed by the reader's library. */
const wishlistId = "w".repeat(91);
/** A library whose administrator enabled public patron links. */
const libraryUrl = "https://books.example.org/books/one";
/** An unheld title's recording on the linked instance. */
const discoverUrl = "https://books.example.org/books/audible/B000000001";
/** Fictional interests sent only after a private lookup. */
const radar = [
  { name: "Dystopian fiction", share: 1000, bookShare: 920 },
  { name: "Space opera", share: 615, bookShare: 995 },
  { name: "Political intrigue", share: 840, bookShare: 690 },
  { name: "Fantasy", share: 900, bookShare: 460 },
  { name: "Adventure", share: 595, bookShare: 820 },
  { name: "Mystery", share: 735, bookShare: 310 },
];
/** A book with two different editions and an older audio-only identifier. */
const book = {
  id: work,
  title: "North",
  authors: ["Alice"],
  audio: true,
  asin: "B000000001",
  isbn: "9780441172719",
  editions: [
    { format: "ebook", isbn: "9780261102217" },
    { format: "audio", asin: "B000000001" },
  ],
  series: [{ name: "Compass", place: "1.5" }],
  genres: ["Adventure"],
  description: "A mountain journey.",
};
/** Catalog responses for the public routes. */
const env = testEnv({
  CATALOG: {
    suggest: async () => ({ ok: true, value: [] }),
    find: async () => ({ ok: true, value: [] }),
    search: async () => ({ ok: true, value: { books: [{ ...book, score: 0.8 }], meaning: true } }),
    books: async () => ({ ok: true, value: [book] }),
  },
});
/** The deferred private acknowledgment. */
const deferred = { type: 5, data: { flags: 64 } };
/** Linked users in the current test. */
let routing: Routing;
/** Calls to Discord in the current test. */
let calls: DiscordCall[];
beforeEach(async () => {
  routing = await emptyRouting();
  calls = fakeDiscord();
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/** A signed modal submission, including its label wrapper. */
function submit(form: string, value: string, service = env) {
  return interact(
    5,
    {
      custom_id: "prompt:" + form,
      components: [{ type: 18, component: { type: 4, custom_id: "query", value } }],
    },
    {},
    service,
  );
}

/** The last answer in either text or embed mode. */
function last() {
  return JSON.stringify(calls.at(-1)?.body ?? {});
}

describe("discovery controls", () => {
  it("checks the first reply of every registered slash command in an empty server", async () => {
    // Exercise the initial, private manager and account prompts, including refusals.
    // Successful rounds and follow-ups are checked in clubs.test.ts.
    const cases: [string, Record<string, string>, "channel" | "private"][] = [
      ["link", { code: "invalid" }, "private"],
      ["unlink", {}, "private"],
      ["libraries", {}, "private"],
      ["default", { library: "1" }, "private"],
      ["book", { query: "North" }, "channel"],
      ["series", { query: "Compass" }, "channel"],
      ["podcasts", { query: "stars" }, "channel"],
      ["recommend", { query: "mountains" }, "channel"],
      ["taste", { clubs: "off" }, "private"],
      ["forget", {}, "private"],
      ["addbot", {}, "channel"],
      ["help", {}, "channel"],
      ["pair", { code: "invalid" }, "private"],
      ["unpair", {}, "private"],
      ["nominations", {}, "private"],
      ["picks", {}, "private"],
      ["vote", {}, "private"],
      ["pick", {}, "private"],
      ["clearclub", {}, "private"],
      ["nominate", { book: "North", author: "J. South" }, "channel"],
      ["withdraw", { book: "North" }, "channel"],
    ];
    assert.deepEqual(new Set(cases.map(([name]) => name)), new Set(COMMANDS.map((c) => c.name)));
    for (const [name, options, audience] of cases) {
      const answer = await type(name, options, { permissions: "32" }, env);
      const flags = answer.data?.flags;
      assert.ok(typeof flags === "number", name);
      assert.equal(flags & 64, audience === "channel" ? 0 : 64, name);
    }
  });

  it("shares lookups by default, accepts only an explicit boolean override and rejects retired commands", async () => {
    const from = { permissions: "0" };
    for (const name of ["book", "series", "recommend", "podcasts"]) {
      const option = COMMANDS.find((c) => c.name === name)?.options?.find(
        (o) => o.name === "private",
      );
      assert.equal(option?.type, 5);
      assert.equal(option.required, false);
      for (const hidden of [undefined, false, true]) {
        const answer = await type(
          name,
          { query: "North", ...(hidden === undefined ? {} : { private: hidden }) },
          from,
          env,
        );
        assert.deepEqual(answer, { type: 5, data: { flags: hidden ? 64 : 0 } });
      }
      const query = { type: 3, name: "query", value: "North" };
      const flag = { type: 5, name: "private", value: true };
      for (const options of [
        [query, flag, flag],
        [query, { ...flag, type: 3 }],
        [query, { ...flag, value: "true" }],
      ]) {
        assert.equal((await interact(2, { name, options }, from, env)).data?.content, TEXT.unknown);
      }
    }
    const count = calls.length;
    assert.equal((await type("search", { query: "North" }, from, env)).data?.content, TEXT.unknown);
    assert.equal(
      (await type("recommend", { theme: "North" }, from, env)).data?.content,
      TEXT.unknown,
    );
    assert.equal((await submit("search", "North")).data?.content, TEXT.unknown);
    assert.equal((await interact(3, { custom_id: "form:search" })).data?.content, TEXT.unknown);
    assert.equal(calls.length, count);
  });

  it("shares the top linked book and checks the price separately for each reader", async () => {
    const library = await (await FakeLibrary.register()).connect();
    for (const user of [ID.user, ID.other]) await link(routing, user, library.id);
    const from = { permissions: "0" };
    const authors = ["Alice", "Bob", "Carol", "Dan"];
    const catalogWith = (credits: string[]) =>
      testEnv({
        CATALOG: {
          ...env.CATALOG!,
          search: async () => ({
            ok: true,
            value: { books: [{ ...book, authors: credits, score: 1 }], meaning: true },
          }),
        },
      });
    const joint = catalogWith(authors);
    const first = await type("book", { query: "North" }, from, joint);
    assert.deepEqual(first, { type: 5, data: { flags: 0 } });
    const asked = await library.answer({
      kind: "books",
      more: 4,
      books: [
        {
          title: "North",
          authors,
          workId: handle,
          description: "A polar adventure.",
          held: true,
          libraryUrl,
          formats: ["audio"],
          access: { held: true, libraryUrl },
        },
        { title: "Not shown", authors: ["Jane"] },
      ],
    });
    assert.deepEqual(asked.question, { kind: "search", query: "North" });
    await vi.waitFor(() => assert.match(last(), /Check pricing/));
    assert.match(last(), /North.*Alice.*Audiobook.*polar adventure/);
    assert.doesNotMatch(last(), /Maple Street|Not shown|books\.example|ld:|k{30}|USD/);
    const post = source();
    const custom_id = last().match(/"custom_id":"(check:[^"]+)"/)?.[1];
    assert.ok(custom_id);
    for (const user of [ID.user, ID.other]) {
      const answer = library.answer(
        user === ID.user
          ? { kind: "suits", held: true, libraryUrl }
          : {
              kind: "suits",
              held: false,
              discoverUrl,
              offers: [
                {
                  store: "Shop",
                  amount: 1599,
                  currency: "USD",
                  audience: "member",
                  url: "https://shop.example.org/north",
                },
                {
                  store: "Audible",
                  amount: 999,
                  currency: "USD",
                  audience: "member",
                  url: "https://www.audible.com/pd/B000000001",
                },
              ],
            },
      );
      const pressed = await interact(3, { custom_id }, { ...from, user, message: post }, joint);
      assert.deepEqual(pressed, deferred);
      const got = await answer;
      assert.equal(got.user, user);
      assert.equal(got.question.kind, "suits");
      assert.match(last(), /North/);
      assert.doesNotMatch(
        last(),
        /About the book|mountain journey|polar adventure|Compass|Genres|Edition details|Formats|Alice|15.99|shop\.example/,
      );
      if (user === ID.user) {
        assert.deepEqual(buttonUrls(calls.at(-1)), [libraryUrl]);
        assert.doesNotMatch(last(), /USD/);
      } else {
        assert.match(last(), /9.*99 USD/);
        assert.deepEqual(buttonUrls(calls.at(-1)), [
          discoverUrl,
          "https://www.audible.com/pd/B000000001",
        ]);
        assert.match(last(), /Open in Discover/);
        assert.doesNotMatch(last(), /Open in my library/);
      }
    }
    const other = catalogWith(["Alice", "Bob", "Carol", "Someone Else"]);
    assert.deepEqual(await interact(3, { custom_id }, from, other), deferred);
    assert.equal(calls.at(-1)?.body.content, CLUB_TEXT.noDetails);
  });

  it("never discloses the reason a linked lookup failed to a channel", async () => {
    const from = { permissions: "0" };
    await type("recommend", {}, from, env);
    assert.equal(calls.at(-1)?.body.content, TEXT.sharedUnavailable);
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    await type("book", { query: "North" }, from, env);
    const count = calls.length;
    await library.answer({ kind: "refused", reason: "not_linked" });
    await vi.waitFor(() => assert.equal(calls.length, count + 1));
    assert.equal(calls.at(-1)?.body.content, TEXT.sharedUnavailable);
    assert.equal(await routing.destination(ID.user, ID.guild), undefined);
    await type("recommend", { private: true }, from, env);
    assert.equal(calls.at(-1)?.body.content, TEXT.noLink);
  });

  it("keeps authorless shared recommendations readable without Embed Links", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    await type("recommend", {}, { permissions: "0", bot: "0" }, env);
    await library.answer({
      kind: "books",
      books: [
        {
          title: "Winter Birds",
          authors: [],
          description: "A field guide.",
          workId: handle,
          held: true,
          libraryUrl,
        },
      ],
      more: 0,
    });
    await vi.waitFor(() =>
      assert.match(calls.at(-1)?.body.content ?? "", /Winter Birds.*\nA field guide/),
    );
    assert.doesNotMatch(last(), /Maple Street|books\.example|ld:|k{30}|price:/);
  });

  it("shares linked recommendations without exposing the originator’s private selection controls", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const books = Array.from({ length: 6 }, (_, i) => ({
      title: "Title " + String(i),
      authors: ["Sam"],
      description: "Adventure",
      workId: handle,
      held: true,
      libraryUrl,
    }));
    const first = await type("recommend", {}, { permissions: "0" }, env);
    assert.deepEqual(first, { type: 5, data: { flags: 0 } });
    const requested = await library.answer({ kind: "books", books, more: 0 });
    assert.equal(requested.question.kind, "recommend");
    await vi.waitFor(() => assert.match(last(), /Title 4/));
    assert.doesNotMatch(last(), /Maple Street|Title 5|books\.example|ld:|k{30}/);
    assert.match(last(), /"custom_id":"price"/);
  });

  it("uses the same audience for submitted forms and slash commands without exposing a linked account", async () => {
    const library = await FakeLibrary.register();
    await link(routing, ID.user, library.id);
    const from = { permissions: "0", personal: true };
    const modal = async (name: string, option: string) =>
      interact(
        5,
        {
          custom_id: "prompt:" + name,
          components: [
            { type: 18, component: { type: 4, custom_id: "query", value: "North" } },
            { type: 18, component: { type: 3, custom_id: "kind", values: [option] } },
          ],
        },
        from,
        env,
      );
    assert.equal((await modal("book", "global")).data?.flags, 0);
    assert.match(last(), /mountain journey/);
    assert.doesNotMatch(last(), /Maple Street|books\.example\.org/);
    assert.equal((await modal("podcasts", "episode")).data?.flags, 0);
    for (const kind of ["default", "library"]) {
      assert.deepEqual(await modal("book", kind), { type: 5, data: { flags: 0 } });
      assert.ok(last().includes(TEXT.sharedUnavailable));
    }
    // A private override applies even in group DMs.
    assert.deepEqual(
      await type("book", { query: "North", scope: "global", private: true }, {}, env),
      deferred,
    );
    assert.deepEqual(await type("podcasts", { query: "stars", private: true }, {}, env), deferred);
  });

  it("shares static guides in a server and opens each reader's help topics privately", async () => {
    for (const personal of [true, false]) {
      const from = { permissions: "0", personal };
      const home = await type("help", {}, from);
      const invite = await type("addbot", {}, from);
      assert.equal(home.data?.flags, 0);
      assert.equal(invite.data?.flags, 4);
      const help = { custom_id: "help", values: ["account"] };
      for (const message of [
        { application_id: ID.application, ...home.data },
        undefined,
        { application_id: ID.guild, flags: 64, components: [] },
      ]) {
        const opened = await interact(3, help, { ...from, message });
        assert.equal(opened.type, 4);
        assert.equal(opened.data?.flags, 64);
        assert.match(JSON.stringify(opened), /My private picks/);
        assert.equal(
          (
            await interact(3, help, {
              ...from,
              message: { application_id: ID.application, ...opened.data },
            })
          ).type,
          7,
        );
      }
    }
  });

  it("updates the original help post and opens a labeled input for each action", async () => {
    const start = await type("help");
    assert.equal(start.data?.flags, 64);
    assert.match(JSON.stringify(start), /form:podcasts/);
    for (const topic of ["account", "server", "club", "books", "podcasts"]) {
      const selected = await interact(
        3,
        { custom_id: "help", values: [topic] },
        { message: { application_id: ID.application, ...start.data } },
      );
      assert.equal(selected.type, 7);
      assert.equal(selected.data?.flags, 0);
      assert.match(JSON.stringify(selected), /Browse help topics/);
    }
    for (const form of ["book", "recommend", "podcasts"]) {
      const modal = await interact(3, { custom_id: "form:" + form });
      assert.equal(modal.type, 9);
      assert.match(JSON.stringify(modal), new RegExp("prompt:" + form));
      assert.equal((await submit(form, "  North  ")).type, 5);
    }
    assert.match(JSON.stringify(calls), /mountain journey/);
    assert.equal((await submit("book", "  ")).data?.content, TEXT.unknown);
    assert.equal((await submit("link", "secret")).data?.content, TEXT.unknown);
    for (const custom_id of [
      "format:video:" + work,
      "format:audio:" + work + ":extra",
      "details:other",
      "ld:short",
      "form:unlink",
      "help",
    ]) {
      assert.equal((await interact(3, { custom_id })).data?.content, TEXT.unknown);
    }
  });

  it("keeps full private lookups distinct from the short follow-up to a public card", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const service = testEnv({ CATALOG: env.CATALOG!, PUBLIC_STORE_PRICES: "off" });
    const prices = {
      kind: "suits",
      radar,
      wishlistId,
      held: false,
      percent: 82,
      discoverUrl,
      offers: [
        {
          store: "Audible",
          audience: "member",
          currency: "USD",
          amount: 999,
          url: "https://www.audible.com/pd/B000000001",
        },
      ],
    };
    const query = { query: "North", scope: "global" };
    assert.deepEqual(await type("book", query, {}, service), { type: 5, data: { flags: 0 } });
    assert.match(last(), /mountain journey.*Check pricing/);
    assert.doesNotMatch(last(), /USD|Discover|Maple Street|taste.png|Dystopian fiction|wish:/);
    const custom_id = last().match(/"custom_id":"(check:[^"]+)"/)?.[1];
    assert.equal(custom_id, "check:" + work);
    const requested = library.answer(prices);
    assert.deepEqual(await interact(3, { custom_id }, {}, service), deferred);
    await requested;
    assert.match(
      last(),
      /North.*82%.*Member.*9.*99 USD.*taste\.png.*Dystopian fiction.*Open in Discover/,
    );
    const wish = "wish:" + wishlistId;
    assert.ok(last().includes(wish));
    assert.equal(last().replaceAll("\\", "").match(/9\.99/g)?.length, 1);
    assert.doesNotMatch(
      last(),
      /Compass|journey|Formats|Check pricing|Alice|thumbnail|About the book/,
    );
    const full = library.answer(prices);
    assert.deepEqual(await type("book", { ...query, private: true }, {}, service), deferred);
    await full;
    assert.match(
      last(),
      /North.*82%.*Member.*9.*99 USD.*taste\.png.*mountain journey.*Open in Discover/,
    );
    assert.doesNotMatch(last(), /Check pricing/);
    assert.ok(last().includes(wish));
    assert.match(last(), /Add to wishlist/);
    const from = { permissions: "0", message: source(32768 + 64) };
    const save = library.answer({ kind: "done" });
    assert.deepEqual(
      await interact(3, { component_type: 2, custom_id: wish }, from, service),
      deferred,
    );
    const stored = await save;
    assert.equal(stored.user, ID.user);
    assert.deepEqual(stored.question, { kind: "wish", wishlistId });
    await vi.waitFor(() => assert.match(last(), /Saved to your wishlist/));
    assert.doesNotMatch(last(), /North|wish:|USD|taste\.png/);
  });

  it("rejects forged and expired wishlist controls but preserves a completed save after unlinking", async () => {
    const library = await (await FakeLibrary.register()).connect();
    const push = { component_type: 2, custom_id: "wish:" + wishlistId };
    const from = {
      permissions: "0",
      message: { application_id: ID.application, flags: 64, components: [] },
    };
    for (const wrong of [
      { ...push, component_type: 3 },
      { ...push, values: [wishlistId] },
      { ...push, custom_id: "wish:ABC" },
    ]) {
      assert.equal((await interact(3, wrong, from)).data?.content, TEXT.unknown);
    }
    assert.equal(
      (await interact(3, push, { permissions: "0", message: { ...from.message, flags: 0 } })).data
        ?.content,
      TEXT.unknown,
    );
    assert.deepEqual(await interact(3, push, from), deferred);
    assert.equal(calls.at(-1)?.body.content, TEXT.noLink);
    await link(routing, ID.user, library.id);
    for (const [answer, text] of [
      [{ kind: "refused", reason: "expired" }, /selection expired/],
      [{ kind: "refused", reason: "not_allowed" }, /may not do this/],
      [{ kind: "suits", held: false, wishlistId }, /Something went wrong/],
    ] as const) {
      const question = library.answer(answer);
      assert.deepEqual(await interact(3, push, from), deferred);
      await question;
      await vi.waitFor(() => assert.match(last(), text));
      assert.doesNotMatch(last(), /Saved|wish:/);
    }
    assert.deepEqual(await interact(3, push, from), deferred);
    const request = await library.next();
    await routing.unlink(ID.user, library.id);
    await link(routing, ID.user, library.id);
    library.send({ type: "answer", nonce: request["nonce"], answer: { kind: "done" } });
    await vi.waitFor(() => assert.equal(calls.at(-1)?.body.content, "✓ Saved to your wishlist."));
    assert.doesNotMatch(last(), /wish:|Maple Street|books\.example|North/);
  });

  it("opens a private library match in full and keeps older libraries' price buttons compact", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const book = {
      title: "North",
      authors: ["Alice"],
      description: "A mountain journey.",
      workId: handle,
    };
    const held = {
      kind: "books",
      more: 0,
      books: [{ ...book, held: true, libraryUrl, access: { held: true, percent: 72, radar } }],
    };
    for (const modern of [true, false]) {
      const count = calls.length;
      await type("book", { query: "North", private: true }, {}, env);
      const asked = await library.answer(modern ? held : { kind: "books", more: 0, books: [book] });
      assert.deepEqual(asked.question, { kind: "search", query: "North", withAccess: true });
      await vi.waitFor(() => assert.ok(calls.length > count));
      assert.match(last(), /mountain journey/);
      if (!modern) {
        const custom_id = last().match(/"custom_id":"(check:[^"]+)"/)?.[1];
        assert.equal(custom_id, "check:" + handle);
        const sent = library.answer(held);
        assert.deepEqual(await interact(3, { custom_id }), deferred);
        await sent;
        await vi.waitFor(() => assert.match(last(), /Open in my library/));
        assert.doesNotMatch(last(), /mountain journey|Alice/);
      }
      assert.deepEqual(buttonUrls(calls.at(-1)), [libraryUrl]);
      assert.doesNotMatch(last(), /Check pricing/);
      assert.match(last(), /72%.*taste\.png.*Open in my library/);
    }
  });

  it("sends only the selected edition to the current patron's library and never shops for a holding", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    for (const format of ["ebook", "audio"]) {
      const editions = book.editions.filter((item) => item.format === format);
      const service = testEnv({
        CATALOG: {
          ...env.CATALOG!,
          books: async () => ({
            ok: true,
            value: [{ ...book, audio: format === "audio", asin: undefined, editions }],
          }),
        },
      });
      const answering = library.answer({
        kind: "suits",
        held: true,
        libraryUrl,
        wishlistId,
        price: { currency: "USD", amount: 1299 },
      });
      assert.deepEqual(await interact(3, { custom_id: "details:" + work }, {}, service), deferred);
      const { question, user } = await answering;
      assert.equal(user, ID.user);
      assert.ok(question.kind === "suits");
      assert.equal(question.book.format, format);
      assert.equal(question.book.asin, format === "audio" ? "B000000001" : undefined);
      assert.equal(question.book.isbn, format === "ebook" ? "9780261102217" : undefined);
      assert.deepEqual(buttonUrls(calls.at(-1)), [libraryUrl]);
      assert.doesNotMatch(last(), /USD|itunes|Google Books|Audible|wish:/);
    }
    assert.equal(
      (await interact(3, { custom_id: "format:print:" + work }, {}, env)).data?.content,
      TEXT.unknown,
    );
    assert.deepEqual(
      await interact(3, { custom_id: "details:" + work }, { user: "211111111111111111" }, env),
      deferred,
    );
    assert.match(last(), /mountain journey/);
    assert.doesNotMatch(last(), /books\.example\.org|Maple Street/);
  });

  it("rechecks the agreement after a personalized quote has been requested", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await routing.reserveLink(ID.user, library.id);
    await interact(3, { custom_id: "details:" + work }, {}, env);
    assert.equal(calls.at(-1)?.body.content, TEXT.linkPending);
    await link(routing, ID.user, library.id);
    const waiting = interact(3, { custom_id: "details:" + work }, {}, env);
    const request = await library.next();
    await routing.unlink(ID.user, library.id);
    await link(routing, ID.user, library.id);
    library.send({
      type: "answer",
      nonce: request["nonce"],
      answer: { kind: "suits", held: true, libraryUrl },
    });
    assert.deepEqual(await waiting, deferred);
    assert.equal(calls.at(-1)?.body.content, TEXT.linkChanged);
    assert.doesNotMatch(last(), /books\.example\.org/);
  });

  it("keeps a fresh shelf offer private to the detail response", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const url = "https://www.audible.com/pd/B00ABCDE01";
    const answer = {
      kind: "books",
      more: 0,
      books: [
        {
          title: "North",
          authors: ["Alice"],
          formats: ["audio"],
          workId: handle,
          access: {
            held: false,
            wishlistId,
            discoverUrl,
            offers: [{ audience: "member", amount: 999, currency: "USD", url, store: "Audible" }],
          },
        },
      ],
    };
    const first = library.answer(answer);
    await type("recommend", { private: true });
    await first;
    await vi.waitFor(() => assert.ok(last().includes(handle)));
    assert.doesNotMatch(last(), /USD|audible\.com|books\.example|wish:/);
    const second = library.answer(answer);
    assert.deepEqual(await interact(3, { custom_id: "ld:" + handle }), deferred);
    await second;
    await vi.waitFor(() => assert.deepEqual(buttonUrls(calls.at(-1)), [discoverUrl, url]));
    assert.match(last(), /9.*99 USD.*Add to wishlist/);
  });

  it("resolves sealed library controls privately with no catalog fallback", async () => {
    const library = await (await FakeLibrary.register()).connect();
    const button = { custom_id: "ld:" + handle };
    assert.deepEqual(await interact(3, button), deferred);
    assert.equal(calls.at(-1)?.body.content, TEXT.noLink);
    await link(routing, ID.user, library.id);
    for (const selection of [button, { custom_id: "ld", values: [handle] }]) {
      const answering = library.answer({
        kind: "books",
        more: 0,
        books: [{ title: "North", authors: ["Alice"], held: true, libraryUrl }],
      });
      assert.deepEqual(await interact(3, selection), deferred);
      assert.deepEqual((await answering).question, { kind: "detail", workId: handle });
      await vi.waitFor(() => assert.deepEqual(buttonUrls(calls.at(-1)), [libraryUrl]));
      assert.ok(!last().includes(handle));
      calls.length = 0;
    }
  });
});

/** Five distinct public works plus a sixth for search pagination. */
const shelf = Array.from({ length: 6 }, (_, i) => ({
  ...book,
  id: "W" + String(i).repeat(26),
  title: "Compass " + String(i + 1),
  series: [{ name: "Compass", place: String(i + 1) }],
  score: 1 - i * 0.05,
}));
/** A closed catalog with real-looking, ordered discovery results. */
const publicEnv = testEnv({
  CATALOG: {
    suggest: async () => ({ ok: true, value: [] }),
    find: async (q) => ({ ok: true, value: shelf.filter((b) => b.id === q) }),
    search: async () => ({ ok: true, value: { meaning: true, books: shelf } }),
    books: async (ids) => ({ ok: true, value: shelf.filter((b) => ids.includes(b.id)) }),
  },
});
/** Original application response as echoed by a signed Discord interaction. */
function source(flags = 32768) {
  return {
    ...calls.at(-1)!.body,
    flags,
    application_id: ID.application,
    interaction_metadata: { user: { id: ID.user } },
  };
}

describe("mobile discovery", () => {
  it("accepts paragraph queries only on book and recommendation lookups", async () => {
    for (const name of ["book", "recommend", "series", "podcasts"]) {
      const long = name === "book" || name === "recommend";
      const max = long ? 500 : 100;
      const option = COMMANDS.find((c) => c.name === name)?.options?.find(
        (o) => o.name === "query",
      );
      assert.equal(option?.max_length, max);
      const form = await interact(3, { custom_id: "form:" + name });
      assert.equal(form.type, 9);
      const field = form.data?.components?.[0];
      assert.ok(field && "component" in field && isObject(field.component));
      assert.equal(field.component["max_length"], max);
      assert.equal(field.component["style"], long ? 2 : 1);
      assert.equal((await submit(name, "a".repeat(max + 1))).data?.content, TEXT.unknown);
    }
    for (const command of COMMANDS)
      for (const option of command.options ?? [])
        if (option.max_length !== undefined && option.name !== "query")
          assert.equal(option.max_length, 100);
  });

  it("passes the whole plot to global search and keeps the reply and its controls short", async () => {
    const query =
      "A cartographer sails through a chain of islands.\n".repeat(11).slice(0, 488) +
      " final clue.";
    assert.equal(query.length, 500);
    const search = vi.fn(publicEnv.CATALOG!.search);
    const service = testEnv({ CATALOG: { ...publicEnv.CATALOG!, search } });
    for (const name of ["book", "recommend"]) {
      const options = { query: query + " excess", private: true, scope: "global" };
      assert.deepEqual(await type(name, options, { permissions: "0" }, service), deferred);
      assert.equal(search.mock.calls.at(-1)?.[0], query);
      assert.doesNotMatch(last(), /final clue/);
      assert.equal((await submit(name, query, service)).data?.flags, 0);
      assert.equal(search.mock.calls.at(-1)?.[0], query);
      assert.match(last(), /Compass/);
      assert.doesNotMatch(last(), /final clue/);
    }
    assert.equal(search.mock.calls.length, 4);
  });

  it("keeps catalog defaults and rejects empty global recommendations without consulting a link", async () => {
    const library = await FakeLibrary.register();
    await link(routing, ID.user, library.id);
    const route = vi.spyOn(Routing.prototype, "destination");
    const member = { permissions: "0" };
    for (const name of ["series", "recommend"]) {
      const scope = COMMANDS.find((c) => c.name === name)?.options?.find((o) => o.name === "scope");
      assert.equal(scope?.required, false);
      assert.deepEqual(
        scope.choices?.map((c) => c.value),
        ["global", "library"],
      );
      assert.match(scope.description, /global catalog by default/i);
      for (const opts of [{}, { scope: "global", private: true }]) {
        const answer = await type(name, { query: "Compass", ...opts }, member, publicEnv);
        assert.equal(answer.data?.flags, opts.private ? 64 : 0);
        assert.match(last(), /Compass 1/);
      }
    }
    const empty = await type("recommend", { scope: "global" }, member, publicEnv);
    assert.equal(empty.data?.content, GLOBAL_QUERY_REQUIRED);
    assert.equal(Number(empty.data.flags) & 64, 64);
    assert.equal(route.mock.calls.length, 0);
  });

  it("keeps arbitrary linked recommendation queries local and details bound to the clicker", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const from = { permissions: "0" };
    const search = vi.fn(env.CATALOG!.search);
    const service = testEnv({ CATALOG: { ...env.CATALOG!, search } });
    const query =
      'author:"Alice" island mysteries ' + "A sailor finds a hidden map. ".repeat(10).trim();
    const books = Array.from({ length: 6 }, (_, i) => ({
      title: i === 0 ? "North" : "Voyage " + String(i),
      authors: ["Alice"],
      workId: i === 0 ? handle : String(i).repeat(91),
      description: "Sailing by moonlight",
      held: true,
      libraryUrl,
      access: { held: true, libraryUrl, percent: 91 },
    }));
    const response = { kind: "books", books: [books[0], ...books], more: 0 };
    for (const hidden of [true, false]) {
      const asking = library.answer(response);
      const first = await type(
        "recommend",
        { query, scope: "library", private: hidden },
        from,
        service,
      );
      assert.deepEqual(first, { type: 5, data: { flags: hidden ? 64 : 0 } });
      assert.deepEqual((await asking).question, { kind: "search", query });
      assert.match(last(), /North.*Voyage 4/);
      assert.doesNotMatch(last(), /Voyage 5|books\.example|91%|in your library.*held/);
      assert.equal(search.mock.calls.length, 0);
      if (hidden) {
        assert.match(last(), /Maple Street/);
        assert.ok(last().includes("ld:" + handle));
        const opening = library.answer({ kind: "books", books: [books[0]], more: 0 });
        assert.deepEqual(
          await interact(3, { custom_id: "ld", values: [handle] }, from, service),
          deferred,
        );
        assert.deepEqual((await opening).question, { kind: "detail", workId: handle });
      } else {
        assert.doesNotMatch(last(), /Maple Street|ld:|k{30}|island mysteries/);
        const custom_id = last().match(/"custom_id":"(price:[^"]+)"/)?.[1];
        assert.ok(custom_id);
        const another = { ...from, user: ID.other, message: source() };
        assert.deepEqual(await interact(3, { custom_id }, another, service), deferred);
        assert.equal(search.mock.calls[0]?.[0], "north");
        assert.match(last(), /mountain journey/);
        assert.doesNotMatch(last(), /Maple Street|books\.example|k{30}/);
      }
    }
    await type("recommend", { scope: "library", private: true }, from, service);
    const picks = await library.answer(response);
    assert.deepEqual(picks.question, { kind: "recommend" });
    await vi.waitFor(() => assert.match(last(), /Voyage 3/));
  });

  it("resolves a linked series by book or series name, orders distinct members and uses private selections", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const from = { permissions: "0" };
    const search = vi.fn(env.CATALOG!.search);
    const service = testEnv({ CATALOG: { ...env.CATALOG!, search } });
    const books = ["North", "East", "South", "West", "Home", "Journey"].map((title, index) => ({
      title,
      series: "Compass",
      seriesPosition: String(index + 1),
      authors: ["Alice"],
      held: true,
      libraryUrl,
      workId: index === 0 ? handle : String(index).repeat(91),
    }));
    const series = {
      kind: "books",
      more: 0,
      books: [
        { ...books[0], title: "Unrelated", authors: ["Bob"] },
        ...books.toReversed(),
        { ...books[1], title: "Other series", series: "Voyage" },
        { ...books[2], title: "Collected", seriesPosition: "3" },
      ],
    };
    const pending = type("series", { query: "East", scope: "library" }, from, service);
    const first = await library.answer({ kind: "books", more: 0, books: [books[1]] });
    assert.deepEqual(first.question, { kind: "search", query: "East" });
    const second = await library.answer(series);
    assert.deepEqual(second.question, { kind: "search", query: "Compass" });
    assert.deepEqual(await pending, { type: 5, data: { flags: 0 } });
    assert.match(last(), /North.*East.*South.*West.*Home.*Journey/);
    assert.doesNotMatch(
      last(),
      /Maple Street|k{30}|books\.example|ld:|Unrelated|Other series|Collected|volumes:/,
    );
    assert.match(last(), /"custom_id":"price"/);
    const ready = library.answer({ ...series, books: books.toReversed() });
    assert.deepEqual(
      await type("series", { query: "Compass", scope: "library", private: true }, from, service),
      deferred,
    );
    assert.deepEqual((await ready).question, { kind: "search", query: "Compass" });
    assert.match(last(), /Maple Street.*North.*Journey/);
    assert.ok(last().includes("ld:" + handle));
    const solo = library.answer({
      kind: "books",
      more: 0,
      books: [{ title: "Standalone", authors: ["Alice"] }],
    });
    await type("series", { query: "Standalone", scope: "library" }, from, service);
    await solo;
    assert.match(last(), /Standalone.*couldn’t confirm a series/);
    assert.equal(search.mock.calls.length, 0);
  });

  it("never retries a library-only query globally on missing links, misses, refusal or a replaced agreement", async () => {
    const search = vi.fn(env.CATALOG!.search);
    const service = testEnv({ CATALOG: { ...env.CATALOG!, search } });
    const from = { permissions: "0" };
    const options = { query: "Secret", scope: "library" };
    for (const name of ["recommend", "series"]) {
      await type(name, options, from, service);
      assert.equal(calls.at(-1)?.body.content, TEXT.sharedUnavailable);
    }
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const empty = library.answer({ kind: "books", more: 0, books: [] });
    await type("recommend", options, from, service);
    await empty;
    assert.match(last(), /No matching book/);
    const refused = library.answer({ kind: "refused", reason: "not_allowed" });
    await type("series", options, from, service);
    await refused;
    assert.equal(calls.at(-1)?.body.content, TEXT.sharedUnavailable);
    const pending = type("series", { ...options, private: true }, from, service);
    const request = await library.next();
    await routing.unlink(ID.user, library.id);
    await link(routing, ID.user, library.id);
    library.send({
      type: "answer",
      nonce: request["nonce"],
      answer: { kind: "books", more: 0, books: [{ title: "Secret", authors: ["Alice"] }] },
    });
    await pending;
    assert.equal(calls.at(-1)?.body.content, TEXT.linkChanged);
    assert.doesNotMatch(last(), /Secret|Maple Street/);
    assert.equal(search.mock.calls.length, 0);
  });

  it("shares just the strongest catalog work with scope global, even for linked readers, and keeps every price check private", async () => {
    const library = await FakeLibrary.register();
    await link(routing, ID.user, library.id);
    const lookup = vi.spyOn(Routing.prototype, "destination");
    const books = vi.fn(publicEnv.CATALOG!.books);
    const configured = testEnv({
      CATALOG: { ...publicEnv.CATALOG!, books },
      PUBLIC_STORE_PRICES: "off",
    });
    for (const from of [
      { permissions: "0" },
      { permissions: "0", personal: true },
      { permissions: "0", bot: "0" },
      {},
      { direct: true },
    ]) {
      const response = await type("book", { query: "Compass", scope: "global" }, from, configured);
      assert.deepEqual(response, { type: 5, data: { flags: 0 } });
      assert.match(last(), /Compass 1/);
      assert.match(last(), /Check pricing/);
      assert.doesNotMatch(
        last(),
        /Compass 2|Maple Street|books\.example\.org|Next|View another book|personalized/,
      );
      assert.deepEqual(books.mock.calls.at(-1), [[shelf[0]!.id], true]);
    }
    assert.equal(lookup.mock.calls.length, 0);
    assert.deepEqual(
      await interact(3, { custom_id: "check:" + shelf[0]!.id }, { permissions: "0" }, configured),
      deferred,
    );
    assert.match(last(), /couldn’t confirm availability or personal prices/);
    assert.ok(lookup.mock.calls.length);
    const blocked = testEnv({ LIMIT_COMMANDS: { limit: async () => ({ success: false }) } });
    const limited = await type("book", { query: "Compass" }, { permissions: "0" }, blocked);
    assert.equal(limited.data?.flags, 4); // Suppress embeds, visible to the channel.
    assert.equal(limited.data?.content, TEXT.tooManyTries);
    assert.equal(
      (await type("book", { query: "private", scope: "other" }, { permissions: "0" }, configured))
        .data?.content,
      TEXT.unknown,
    );
    assert.equal(
      (await type("book", {}, { permissions: "0" }, configured)).data?.content,
      TEXT.unknown,
    );
    assert.equal(
      (await type("book", { query: "missing", scope: "global" }, { permissions: "0" }, testEnv()))
        .data?.flags,
      0,
    );
    assert.ok(last().includes(TEXT.searchUnavailable));
  });

  it("accepts public book and series forms with the default source", async () => {
    for (const form of ["book", "series"]) {
      const member = { permissions: "0" };
      const modal = await interact(3, { custom_id: "form:" + form }, member);
      assert.equal(modal.type, 9);
      assert.match(JSON.stringify(modal), /public/);
      const reply = await interact(
        5,
        {
          custom_id: "prompt:" + form,
          components: [{ type: 18, component: { type: 4, custom_id: "query", value: "Compass" } }],
        },
        member,
        publicEnv,
      );
      assert.equal(reply.data?.flags, 0);
    }
  });

  it("uses the current recommendation form with public visibility", async () => {
    const member = { permissions: "2048" };
    const modal = await interact(3, { custom_id: "form:recommend" }, member, publicEnv);
    assert.equal(modal.type, 9);
    assert.match(JSON.stringify(modal), /public in a server/);
    const submit = await interact(
      5,
      {
        custom_id: "prompt:recommend",
        components: [
          { type: 18, component: { type: 4, custom_id: "query", value: "lighthouses" } },
        ],
      },
      member,
      publicEnv,
    );
    assert.deepEqual(submit, { type: 5, data: { flags: 0 } });
    assert.equal(sections(calls.at(-1)!.body).direct.length, 5);
  });

  it("shows all five public club picks together and confirms nominations separately", async () => {
    const member = { permissions: "2048" };
    const reply = await type("recommend", { query: "lighthouses" }, member, publicEnv);
    assert.equal(reply.data?.flags, 0);
    const first = source();
    const a = sections(calls.at(-1)!.body);
    assert.deepEqual(
      a.direct,
      a.menu.options.map((o) => "details:" + o.value),
    );
    assert.equal(a.titles.length, 5);
    assert.deepEqual(a.buttons, ["propose", "suits"]);
    assert.match(a.text, /Book 1[\s\S]*Book 5/);
    assert.match(a.text, /Compass 4[\s\S]+Compass 5/);
    assert.doesNotMatch(a.text, /1–3 of/);
    assert.deepEqual(
      await interact(
        3,
        { custom_id: a.direct[4] },
        { ...member, user: ID.other, message: first },
        publicEnv,
      ),
      deferred,
    );
    assert.match(last(), /Compass 5/);
    assert.doesNotMatch(last(), /"format:|propose/);
    assert.equal(
      (await interact(3, { custom_id: "ideas:3" }, { ...member, message: first }, publicEnv)).data
        ?.content,
      TEXT.unknown,
    );
    const modal = await interact(
      3,
      { custom_id: "propose" },
      { ...member, message: first },
      publicEnv,
    );
    assert.equal(modal.type, 9);
    assert.match(JSON.stringify(modal), /confirm:nominate/);
    const confirmation = await interact(
      5,
      {
        custom_id: "confirm:nominate",
        components: [{ type: 18, component: { type: 3, custom_id: "work", values: [work] } }],
      },
      member,
      publicEnv,
    );
    assert.match(confirmation.data?.content ?? "", /Nominated .*Compass 1/);
    assert.equal((confirmation.data?.flags ?? 64) & 64, 0);
  });

  it("uses native cards without guild embed permission, including the selected edition", async () => {
    const member = { permissions: "0", bot: "3072", personal: true };
    assert.deepEqual(await type("recommend", { query: "space travel" }, member, publicEnv), {
      type: 5,
      data: { flags: 0 },
    });
    const first = source();
    const a = sections(calls.at(-1)!.body);
    assert.deepEqual(a.buttons, ["suits"]);
    assert.match(a.text, /mountain journey/);
    assert.match(a.text, /Audiobook/);
    assert.deepEqual(
      await interact(3, { custom_id: a.direct[0] }, { ...member, message: first }, publicEnv),
      deferred,
    );
    assert.equal(calls.at(-1)?.body["flags"], 32768);
    assert.match(last(), /About the book/);
    assert.match(last(), /View another book/);
    assert.doesNotMatch(last(), /Details 1|propose/);
  });

  it("rejects missing, foreign, malformed and out-of-range page sources", async () => {
    const member = { permissions: "2048", personal: true };
    await type("series", { query: "Compass", private: true }, member, publicEnv);
    const first = source(32768 + 64);
    const a = sections(calls.at(-1)!.body);
    assert.deepEqual(a.buttons, ["volumes:5", "suits"]);
    const [one] = a.menu.options;
    for (const message of [
      undefined,
      { ...first, application_id: "wrong" },
      ...[[one, one], [{}], [{ label: "Bad", value: handle }], [{ value: work, label: " " }]].map(
        (options) => ({
          ...first,
          components: [{ type: 1, components: [{ ...a.menu, options }] }],
        }),
      ),
    ]) {
      assert.equal(
        (await interact(3, { custom_id: "volumes:5" }, { ...member, message }, publicEnv)).data
          ?.content,
        TEXT.unknown,
      );
    }
    for (const custom_id of ["propose", "volumes:10", "volumes:15"]) {
      assert.equal(
        (await interact(3, { custom_id }, { ...member, message: first }, publicEnv)).data?.content,
        TEXT.unknown,
      );
    }
    assert.deepEqual(
      await interact(3, { custom_id: "volumes:5" }, { ...member, message: first }, publicEnv),
      deferred,
    );
    assert.deepEqual(sections(calls.at(-1)!.body).buttons, ["volumes:0", "suits"]);
    const blocked = testEnv({
      ...publicEnv,
      LIMIT_THEMES: { limit: async () => ({ success: false }) },
    });
    await interact(3, { custom_id: "volumes:5" }, { ...member, message: first }, blocked);
    assert.equal(calls.at(-1)?.body.content, TEXT.searchLimited);
  });

  it("gives every selection its own private reply and leaves the original detail intact", async () => {
    const member = { permissions: "2048" };
    await type("recommend", { query: "Compass", private: true }, member, publicEnv);
    const list = source(32768 + 64);
    const select = { custom_id: "suits", values: [work] };
    assert.deepEqual(await interact(3, select, { ...member, message: list }, publicEnv), deferred);
    const detail = source(64);
    assert.match(last(), /View another book/);
    for (const message of [
      { ...detail, flags: 0 },
      { ...detail, application_id: "foreign" },
      { ...detail, interaction_metadata: {} },
      { ...detail, interaction_metadata: { user: { id: "foreign" } } },
    ]) {
      assert.deepEqual(await interact(3, select, { ...member, message }, publicEnv), deferred);
    }
    for (const from of [
      { ...member, message: detail },
      { direct: true, message: { ...detail, flags: 0 } },
    ]) {
      // A direct bot conversation is already private. Discord persists DM replies.
      const fresh = "direct" in from ? { type: 5, data: { flags: 0 } } : deferred;
      assert.deepEqual(await interact(3, select, from, publicEnv), fresh);
      assert.match(last(), /Compass 1/);
      assert.match(last(), /View another book/);
    }
  });

  it("allows another selection on a catalog miss but strips controls on access refusal", async () => {
    await type("recommend", { query: "Compass", private: true }, {}, publicEnv);
    const initial = source(32768 + 64);
    const select = { custom_id: "suits", values: [work] };
    const missing = testEnv({
      CATALOG: { ...publicEnv.CATALOG!, books: async () => ({ ok: true, value: [] }) },
    });
    assert.deepEqual(await interact(3, select, { message: initial }, missing), deferred);
    assert.equal(calls.at(-1)?.body.content, CLUB_TEXT.noDetails);
    assert.match(last(), /View another book/);
    const retry = source(64);
    const library = await (await FakeLibrary.register()).connect();
    await routing.reserveLink(ID.user, library.id);
    assert.deepEqual(await interact(3, select, { message: retry }, publicEnv), deferred);
    assert.equal(calls.at(-1)?.body.content, TEXT.linkPending);
    assert.doesNotMatch(last(), /View another book|Compass/);
  });

  it("honors the selected search scope and podcast type in help forms", async () => {
    const searchPodcasts = vi.fn(async (_query: string, _kind: string) => ({
      ok: true,
      value: { episodes: [] },
    }));
    const service = testEnv({ CATALOG: { ...publicEnv.CATALOG!, searchPodcasts } });
    const send = (form: string, value: string) =>
      interact(
        5,
        {
          custom_id: "prompt:" + form,
          components: [
            { type: 18, component: { type: 4, custom_id: "query", value: "Compass" } },
            { type: 18, component: { type: 3, custom_id: "kind", values: [value] } },
          ],
        },
        {},
        service,
      );
    for (const form of ["book", "podcasts", "series", "recommend"])
      assert.match(JSON.stringify(await interact(3, { custom_id: "form:" + form })), /"kind"/);
    for (const form of ["book", "series", "recommend"]) {
      await send(form, "library");
      assert.equal(calls.at(-1)?.body.content, TEXT.sharedUnavailable);
    }
    for (const scope of ["default", "global"]) {
      await send("book", scope);
      assert.match(last(), /Compass 1/);
      assert.doesNotMatch(last(), /Compass 2/);
    }
    await send("podcasts", "episode");
    assert.equal(searchPodcasts.mock.calls[0]?.[1], "episode");
    for (const [form, value] of [
      ["book", "episode"],
      ["podcasts", "global"],
      ["recommend", "show"],
      ["series", "default"],
    ] as const)
      assert.equal((await send(form, value)).data?.content, TEXT.unknown);
  });
});
