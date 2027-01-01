// Interactions use a disposable signing key, a fake catalog and a private webhook mailbox.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import type { CatalogBooks } from "./catalog.ts";
import { podcastPage, podcastResults } from "./podcasts.ts";
import type { Message } from "./render-parts.ts";
import {
  emptyRouting,
  fakeDiscord,
  interact,
  SHUT,
  testEnv,
  type,
  type DiscordCall,
} from "./test-support/bot.ts";

/** Realistic fields beside fields that must never be used. */
const ITEM = {
  show: 7,
  id: "eb7f1234ab56de90",
  title: "Exploring Venus",
  podcast: "Night skies",
  seconds: 3650,
  at: 1700000000,
  season: 1,
  number: 9,
  notes: "A trip to Venus @everyone <@123> https://private.invalid/",
  explicit: true,
  page: "https://open.spotify.com/episode/" + "b".repeat(22),
  transcripts: ["private"],
};
/** A public listing and a first page. */
const SHOW = {
  show: 7,
  title: "Night skies",
  author: "The stars",
  description: "About stars",
  language: "en",
  categories: ["Science"],
  explicit: true,
  apple: 12345,
  feed: "https://private.invalid",
  art: "https://private.invalid",
  total: 2,
  episodes: [ITEM],
  next: ITEM.id,
};
/** A synthetic direct-message origin for rendering tests. */
const DM = {
  application: "app",
  token: "token",
  direct: true,
  user: { id: "user", name: "listener" },
};

/** A bot using the wrong search method must fail the test. */
async function wrong(): Promise<never> {
  return assert.fail("unexpected book call");
}
/** An isolated binding with distinct result shapes. */
const CATALOG: CatalogBooks = {
  suggest: wrong,
  search: wrong,
  find: wrong,
  books: wrong,
  searchPodcasts: async (text, kind, limit) => {
    assert.deepEqual([text, limit], ["stars", 10]);
    return { ok: true, value: kind === "episode" ? { episodes: [ITEM] } : { podcasts: [SHOW] } };
  },
  podcast: async (show, id, after) => {
    assert.equal(show, 7);
    assert.ok(!(id && after));
    if (id) assert.equal(id, ITEM.id);
    if (after) assert.equal(after, ITEM.id);
    return {
      ok: true,
      value: id
        ? { ...SHOW, selected: ITEM }
        : after
          ? { ...SHOW, next: undefined, episodes: [{ ...ITEM, id: "0".repeat(16) }] }
          : SHOW,
    };
  },
};

describe("private podcast browser", () => {
  let calls: DiscordCall[];
  beforeEach(async () => {
    await emptyRouting();
    calls = fakeDiscord();
  });
  afterEach(() => vi.unstubAllGlobals());

  /** Every result replaces one original reply and cannot ping, post or fetch media. */
  function edited() {
    assert.equal(calls.length, 1);
    const call = calls.pop();
    assert.ok(call);
    assert.match(call.line, /^PATCH \/webhooks\/\d+\/interaction-token\/messages\/@original$/);
    assert.equal(call.authorization, null);
    const answer = call.body as unknown as Message;
    assert.deepEqual(answer.allowed_mentions, { parse: [] });
    assert.doesNotMatch(JSON.stringify(answer), /private|everyone|@123|thumbnail|transcripts/iu);
    return answer;
  }

  it("uses one ephemeral reply through show search, episode paging, selection and back", async () => {
    const env = testEnv({ CATALOG });
    const from = { permissions: "0", personal: true };
    const first = await type("podcasts", { query: "stars" }, from, env);
    assert.deepEqual(first, { type: 5, data: { flags: 64 } });
    const listing = edited();
    assert.equal(listing.flags, 0);
    assert.match(listing.embeds?.[0]?.description ?? "", /Night skies/);
    const menu = listing.components[0]?.components[0];
    assert.ok(
      menu?.type === 3 && menu.custom_id === "podcast" && menu.options[0]?.value === "show:7",
    );
    const choose = async (id: string, choice?: string) => {
      const res = await interact(
        3,
        {
          custom_id: id,
          ...(choice ? { component_type: 3, values: [choice] } : { component_type: 2 }),
        },
        from,
        env,
      );
      assert.deepEqual(res, { type: 6 });
      return edited();
    };
    const show = await choose("podcast", "show:7");
    assert.match(show.embeds?.[0]?.description ?? "", /About stars.*[\s\S]*Exploring Venus/);
    assert.match(
      JSON.stringify(show.components),
      /https:\/\/podcasts\.apple\.com\/podcast\/id12345/,
    );
    assert.match(JSON.stringify(show.components), /https:\/\/podcastindex\.org\/podcast\/7/);
    assert.ok(JSON.stringify(show.components).includes("episodes:7:" + ITEM.id));
    const older = await choose("episodes:7:" + ITEM.id);
    assert.match(older.embeds?.[0]?.description ?? "", /Older episodes/);
    assert.match(JSON.stringify(older.components), /Newest episodes/);
    assert.doesNotMatch(JSON.stringify(older.components), /episodes:7:/);
    await choose("show:7");
    const selected = await choose("podcast", "episode:7:" + ITEM.id);
    assert.equal(selected.embeds?.[0]?.title, ITEM.title);
    assert.match(
      selected.embeds?.[0]?.description ?? "",
      /1 h 1 min.*Season 1.*Explicit[\s\S]*trip to Venus/,
    );
    assert.ok(JSON.stringify(selected.components).includes(ITEM.page));
    assert.match(JSON.stringify(selected.components), /show:7/);
  });

  it("searches episodes separately and keeps controls without Embed Links", async () => {
    const first = await type(
      "podcasts",
      { query: "stars", kind: "episode" },
      { permissions: "0", bot: "0" },
      testEnv({ CATALOG }),
    );
    assert.equal(first.data?.flags, 64);
    const answer = edited();
    assert.deepEqual(answer.embeds, []);
    assert.match(answer.content, /Exploring Venus[\s\S]+Night skies/);
    assert.ok(JSON.stringify(answer.components).includes("episode:7:" + ITEM.id));
  });

  it("charges the global budget first and handles absent, failing or older catalogs privately", async () => {
    const search = vi.fn(CATALOG.searchPodcasts!);
    for (const extra of [{ LIMIT_THEMES: SHUT }, { LIMIT_CLUB: SHUT }]) {
      await type(
        "podcasts",
        { query: "stars" },
        { permissions: "0" },
        testEnv({ CATALOG: { ...CATALOG, searchPodcasts: search }, ...extra }),
      );
      assert.match(edited().content, /wait a minute/);
    }
    assert.equal(search.mock.calls.length, 0);
    for (const env of [
      testEnv(),
      testEnv({ CATALOG: { ...CATALOG, searchPodcasts: wrong } }),
      testEnv({ CATALOG: { suggest: wrong, search: wrong, find: wrong, books: wrong } }),
    ]) {
      await type("podcasts", { query: "private" }, {}, env);
      assert.match(edited().content, /available right now/);
    }
  });

  it("clears stale cards and never emits fallback addresses or a mismatched episode", () => {
    for (const result of [
      null,
      { ok: true, value: {} },
      { ok: true, value: { podcasts: [null, {}, { show: 7, title: "@everyone" }] } },
      { ok: false, reason: "invalid" },
    ]) {
      const answer = podcastResults(DM, "show", result);
      assert.ok(answer.content);
      assert.deepEqual(answer.components, []);
    }
    for (const kind of ["show", "episode"] as const)
      assert.match(
        podcastResults(DM, kind, { ok: true, value: { podcasts: [], episodes: [] } }).content,
        /No matching/,
      );
    const detail = (value: unknown) => podcastPage(DM, 7, ITEM.id, undefined, { ok: true, value });
    for (const value of [
      null,
      {},
      { ...SHOW, show: 6 },
      SHOW,
      { ...SHOW, selected: { ...ITEM, id: "a".repeat(16) } },
      { ...SHOW, selected: { ...ITEM, title: "" } },
    ])
      assert.match(detail(value).content, /available right now/);
    for (const page of [
      "https://evil.invalid/",
      "https://open.spotify.com.evil/episode/" + "a".repeat(22),
      ITEM.page + "?token=private",
      "https://podcasts.apple.com/podcast/id123?i=12#evil",
      42,
    ]) {
      const answer = detail({ ...SHOW, selected: { ...ITEM, page } });
      assert.doesNotMatch(JSON.stringify(answer), /evil|private|Open episode|everyone|thumbnail/);
    }
    const stale = podcastPage(DM, 7, undefined, undefined, { ok: false, reason: "missing" });
    assert.match(stale.content, /no longer/);
    assert.deepEqual([stale.embeds, stale.components], [[], []]);
    const bare = podcastPage(DM, 7, undefined, undefined, {
      ok: true,
      value: { show: 7, title: "Empty" },
    });
    assert.match(bare.embeds?.[0]?.description ?? "", /No episodes/);
  });

  it("bounds untrusted rows, drops malformed identities and offers each value once", () => {
    const valid = { ...ITEM, title: "***🐱".repeat(1000), podcast: "🚀".repeat(200) };
    const bad = [null, {}, { ...ITEM, id: "private" }, valid, valid];
    const answer = podcastResults(DM, "episode", { ok: true, value: { episodes: bad } });
    const choice = answer.components[0]?.components[0];
    assert.ok(choice?.type === 3);
    assert.equal(choice.options.length, 1);
    assert.ok(
      choice.options.every((o) => o.label.length <= 100 && (o.description?.length ?? 0) <= 100),
    );
    const many = Array.from({ length: 25 }, (_, i) => ({ ...valid, show: i + 1 }));
    const page = podcastResults(DM, "episode", { ok: true, value: { episodes: many } });
    assert.ok((page.embeds?.[0]?.description?.length ?? Infinity) <= 4096);
    const menu = page.components[0]?.components[0];
    assert.ok(menu?.type === 3 && menu.options.length === 10);
  });
});
