// Interactions use a disposable signing key, a fake catalog and a private webhook mailbox.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import type { CatalogBooks } from "./catalog.ts";
import { readable, V2, wireMessage } from "./discovery-layout.ts";
import { isObject } from "./library-key.ts";
import { podcastThumbnail } from "./podcast-cover.ts";
import { podcastPage, podcastResults } from "./podcasts.ts";
import type { Message } from "./render-parts.ts";
import {
  call,
  emptyRouting,
  fakeDiscord,
  ID,
  interact,
  sign,
  SHUT,
  testEnv,
  type,
  type DiscordCall,
} from "./test-support/bot.ts";
import { seed } from "./test-support/fuzz.ts";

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
/** Public directory record as carried by the pinned listing when its partition has no episodes. */
const DARKNET = {
  show: 577105,
  title: "Darknet Diaries",
  author: "Jack Rhysider",
  language: "eng",
  categories: ["technology"],
  apple: 1296350485,
  cover:
    "https://f.prxu.org/7057/images/18744d5d-8091-4bb8-b41a-1ed06efcd508/darknet-diaries-rss.jpg",
  description:
    "Explore true stories of the dark side of the Internet and cyber crime.¿Hablas español? Escucha en español aquí ➔",
};
/** A synthetic direct-message origin for rendering tests. */
const DM = {
  application: "app",
  token: "token",
  direct: true,
  user: { id: "user", name: "listener" },
};

/** Inspect the actual HTTP payload, including nested text blocks and accessories. */
function native(reply: { flags: number; components: readonly unknown[] }) {
  assert.equal(reply.flags, V2);
  assert.ok(!("embeds" in reply || "content" in reply || "poll" in reply));
  let count = 0;
  let length = 0;
  const visit = (item: unknown) => {
    assert.ok(isObject(item));
    count++;
    if (item["type"] === 10) {
      assert.ok(typeof item["content"] === "string" && item["content"].length);
      length += item["content"].length;
    }
    const children = item["components"];
    if (item["type"] === 9) {
      assert.ok(Array.isArray(children) && children.length > 0 && children.length <= 3);
      assert.ok(children.every((child: unknown) => isObject(child) && child["type"] === 10));
      visit(item["accessory"]);
    }
    if (Array.isArray(children)) children.forEach(visit);
    if (item["type"] === 24) {
      const sections = item["items"];
      assert.ok(Array.isArray(sections));
      for (const section of sections as unknown[]) {
        assert.ok(isObject(section) && Array.isArray(section["components"]));
        section["components"].forEach(visit);
      }
    }
  };
  reply.components.forEach(visit);
  assert.ok(count > 0 && count <= 40);
  assert.ok(length > 0 && length <= 4000);
  return JSON.stringify(reply.components);
}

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
    return {
      ok: true,
      value:
        kind === "episode"
          ? { episodes: [ITEM], previews: [{ ...SHOW, selected: ITEM }] }
          : { podcasts: [SHOW], previews: [SHOW] },
    };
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

describe("shared podcast search and private browser", () => {
  let calls: DiscordCall[];
  beforeEach(async () => {
    await emptyRouting();
    calls = fakeDiscord();
  });
  afterEach(() => vi.unstubAllGlobals());

  /** Every result replaces one original reply and cannot ping, post or fetch media. */
  function edited(directory = false) {
    if (directory) {
      const lookup = calls.shift();
      assert.equal(
        lookup?.line.split(" ")[1],
        "https://itunes.apple.com/lookup?id=12345&entity=podcastEpisode&limit=50&country=us",
      );
      assert.equal(lookup.authorization, null);
      assert.deepEqual(lookup.body, {});
    }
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

  it("sends a native search list and supports in-place paging, selection and back", async () => {
    const env = testEnv({ CATALOG });
    const from = { permissions: "0", personal: true };
    const first = await type("podcasts", { query: "stars" }, from, env);
    assert.deepEqual(first, { type: 5, data: { flags: 0 } });
    const listing = edited();
    assert.equal(listing.flags, V2);
    assert.equal(listing.embeds, undefined);
    assert.equal(listing.content, undefined);
    const panel = native(listing);
    assert.match(panel, /Night skies.*The stars.*Science.*English.*About stars/);
    assert.match(panel, /"custom_id":"show:7"/);
    const menu = listing.components[2]?.components[0];
    assert.ok(
      menu?.type === 3 && menu.custom_id === "podcast" && menu.options[0]?.value === "show:7",
    );
    let previous = listing;
    const choose = async (id: string, choice?: string) => {
      const res = await interact(
        3,
        {
          custom_id: id,
          ...(choice ? { component_type: 3, values: [choice] } : { component_type: 2 }),
        },
        {
          ...from,
          message: {
            application_id: ID.application,
            flags: V2 | 64,
            components: previous.components,
          },
        },
        env,
      );
      assert.deepEqual(res, { type: 6 });
      previous = edited(choice?.startsWith("episode:"));
      return previous;
    };
    const show = await choose("podcast", "show:7");
    assert.match(
      native(show),
      /Night skies.*The stars.*Science.*About stars.*Latest episodes.*Exploring Venus/,
    );
    assert.match(
      JSON.stringify(show.components),
      /https:\/\/podcasts\.apple\.com\/podcast\/id12345/,
    );
    assert.doesNotMatch(JSON.stringify(show.components), /podcastindex\.org/);
    assert.ok(JSON.stringify(show.components).includes("episodes:7:" + ITEM.id));
    const older = await choose("episodes:7:" + ITEM.id);
    assert.match(native(older), /Older episodes/);
    assert.doesNotMatch(native(older), /About stars|Latest episodes/);
    assert.match(JSON.stringify(older.components), /Newest episodes/);
    assert.doesNotMatch(JSON.stringify(older.components), /episodes:7:/);
    await choose("show:7");
    const selected = await choose("podcast", "episode:7:" + ITEM.id);
    assert.match(native(selected), /## Exploring Venus.*Night skies/);
    assert.match(native(selected), /1 h 1 min.*Season 1.*Explicit[\s\S]*trip to Venus/);
    assert.doesNotMatch(native(selected), /Latest episodes|About stars|Choose an episode/);
    assert.ok(JSON.stringify(selected.components).includes(ITEM.page));
    assert.match(JSON.stringify(selected.components), /show:7/);
  });

  it("lets readers browse directory-only shows and binds each tap to its public show", async () => {
    const show = 738797;
    const apple = 79016499;
    const listing = {
      show,
      apple,
      title: "Security Now (Audio)",
      website: "https://twit.tv/shows/security-now",
      author: "TWiT",
      cover: "https://f.prxu.org/7057/images/18744d5d-8091-4bb8-b41a-1ed06efcd508/show.jpg",
    };
    const podcast = vi.fn(async () => ({ ok: true, value: listing }));
    const env = testEnv({ CATALOG: { ...CATALOG, podcast } });
    const episodes = Array.from({ length: 10 }, (_, i) => ({
      collectionId: apple,
      wrapperType: "podcastEpisode",
      kind: "podcast-episode",
      trackId: 1000809998543 - i,
      trackName: "Security news " + i,
      artworkUrl600: "https://is1-ssl.mzstatic.com/image/thumb/episode.jpg",
      cover: DARKNET.cover,
      description: "A week in review.",
      trackTimeMillis: 3600000,
    }));
    const endpoint =
      "https://itunes.apple.com/lookup?id=79016499&entity=podcastEpisode&limit=10&country=us";
    const requests: string[] = [];
    calls = fakeDiscord((line) => {
      if (line.startsWith("PATCH ")) return new Response("{}");
      requests.push(line);
      return Response.json({ resultCount: episodes.length, results: episodes });
    });
    const open = async (value: string) => {
      const reply = await interact(
        3,
        { custom_id: "podcast", component_type: 3, values: [value] },
        {
          permissions: "0",
          message: { application_id: ID.application, flags: V2 | 64, components: [] },
        },
        env,
      );
      assert.deepEqual(reply, { type: 6 });
      return calls.at(-1)!.body as unknown as Message;
    };
    const page = await open("show:738797");
    const menu = page.components[1]?.components[0];
    assert.ok(menu?.type === 3);
    assert.equal(menu.options.length, 10);
    assert.match(menu.placeholder, /Choose an episode/);
    assert.match(native(page), /Latest episodes · Apple Podcasts/);
    assert.ok(native(page).includes(listing.cover));
    assert.ok(JSON.stringify(page).includes(listing.website));
    assert.match(
      JSON.stringify(page),
      /"label":"Apple Podcasts","url":"https:\/\/podcasts\.apple\.com\/podcast\/id79016499"/,
    );
    const choice = menu.options[8]!.value;
    assert.equal(choice, "episode:738797:a-1000809998535");
    const opened = await open(choice);
    assert.match(native(opened), /## Security news 8/);
    assert.ok(native(opened).includes(listing.cover));
    assert.ok(JSON.stringify(opened).includes(listing.website));
    assert.doesNotMatch(JSON.stringify(opened), /mzstatic|darknet-diaries-rss/);
    assert.match(native(opened), /A week in review/);
    assert.ok(
      JSON.stringify(opened).includes(
        "https://podcasts.apple.com/podcast/id79016499?i=1000809998535",
      ),
    );
    assert.equal(requests.length, 2);
    assert.ok(requests.every((line) => line.split(" ")[1] === endpoint));
    assert.deepEqual(podcast.mock.calls, [
      [show, undefined, undefined],
      [show, undefined, undefined],
    ]);
    episodes.splice(8, 1);
    const stale = await open(choice);
    assert.match(native(stale), /couldn’t load that episode.*Refresh the show/);
    assert.match(JSON.stringify(stale.components), /show:738797/);
    episodes.length = 0;
    assert.equal(native(await open(choice)), native(stale));
    const empty = await open("show:738797");
    assert.match(native(empty), /Browse this show/);
    assert.doesNotMatch(JSON.stringify(empty), /a-10008/);
  });

  it("opens Ricky on Apple and returns to the show after a transient read failure", async () => {
    const selected = {
      show: DARKNET.show,
      id: "c4c27b9c4f56a6a8",
      title: "181: Ricky",
      number: 181,
      at: 1792479600,
      seconds: 4815,
    };
    const directory = JSON.stringify({
      resultCount: 1,
      results: [
        {
          wrapperType: "podcastEpisode",
          kind: "podcast-episode",
          collectionId: DARKNET.apple,
          trackId: 1000796525154,
          trackName: "Ricky",
          releaseDate: "2026-10-20T07:00:00Z",
          trackTimeMillis: 4815000,
        },
      ],
    });
    calls = fakeDiscord((line) =>
      line.startsWith("PATCH ") ? new Response("{}") : new Response(directory),
    );
    const reads: (string | undefined)[] = [];
    const podcast = async (_show: number, episode?: string) => {
      reads.push(episode);
      if (reads.length === 3) return { ok: false, reason: "not_loaded" };
      return {
        ok: true,
        value: episode ? { ...DARKNET, selected } : { ...DARKNET, episodes: [selected] },
      };
    };
    const limit = vi.fn(async () => ({ success: true }));
    const env = testEnv({ CATALOG: { ...CATALOG, podcast }, LIMIT_THEMES: { limit } });
    const show = { custom_id: "show:" + DARKNET.show, component_type: 2 };
    const source = (card: Message) => ({
      direct: true,
      message: { application_id: ID.application, flags: V2, components: card.components },
    });
    assert.deepEqual(await interact(3, show, { direct: true }, env), {
      type: 5,
      data: { flags: 0 },
    });
    const listing = edited();
    const value = "episode:" + DARKNET.show + ":" + selected.id;
    assert.ok(native(listing).includes(value));
    const select = { custom_id: "podcast", component_type: 3, values: [value] };
    assert.deepEqual(await interact(3, select, source(listing), env), { type: 6 });
    assert.equal(
      calls.shift()?.line.split(" ")[1],
      "https://itunes.apple.com/lookup?id=1296350485&entity=podcastEpisode&limit=50&country=us",
    );
    const episode = edited();
    assert.ok(
      native(episode).includes("https://podcasts.apple.com/podcast/id1296350485?i=1000796525154"),
    );
    assert.ok(native(episode).includes(show.custom_id));
    assert.deepEqual(await interact(3, show, source(episode), env), { type: 6 });
    assert.deepEqual(edited(), listing);
    assert.deepEqual(reads, [undefined, selected.id, undefined, undefined]);
    assert.equal(limit.mock.calls.length, reads.length);
  });

  it("keeps the episode and reports unavailable or rate-limited navigation privately", async () => {
    const source = {
      permissions: "0",
      message: { application_id: ID.application, flags: V2 | 64, components: [] },
    };
    const podcast = vi.fn(async () => {
      throw new Error("provider secret");
    });
    for (const budget of [2, 1, 0]) {
      podcast.mockClear();
      let remaining = budget;
      const env = testEnv({
        CATALOG: { ...CATALOG, podcast },
        LIMIT_THEMES: { limit: async () => ({ success: remaining-- > 0 }) },
      });
      const back = { custom_id: "show:7", component_type: 2 };
      assert.deepEqual(await interact(3, back, source, env), { type: 6 });
      assert.equal(podcast.mock.calls.length, budget);
      assert.equal(remaining, budget === 0 ? -1 : budget - 2);
      assert.equal(calls.length, 1);
      const notice = calls.pop()!;
      assert.match(notice.line, /^POST \/webhooks\/\d+\/interaction-token$/);
      assert.equal(notice.body["flags"], 64);
      assert.match(
        String(notice.body["content"]),
        budget === 2 ? /available right now/ : /wait a minute/,
      );
      assert.doesNotMatch(JSON.stringify(notice.body), /provider secret/);
    }
  });

  it("retries a private notice if Discord has not registered the acknowledgment yet", async () => {
    const env = testEnv({ CATALOG, LIMIT_THEMES: SHUT });
    const back = { custom_id: "show:7", component_type: 2 };
    const source = {
      permissions: "0",
      message: { application_id: ID.application, flags: V2 | 64, components: [] },
    };
    calls = fakeDiscord(() =>
      calls.length === 1 ? new Response('{"code":10015}', { status: 404 }) : new Response("{}"),
    );
    assert.deepEqual(await interact(3, back, source, env), { type: 6 });
    assert.equal(calls.length, 2);
    assert.deepEqual(calls[0], calls[1]);
    const notice = calls[0]!;
    assert.match(notice.line, /^POST \/webhooks\/\d+\/interaction-token$/);
    assert.equal(notice.authorization, null);
    assert.equal(notice.body["flags"], 64);
    assert.match(String(notice.body["content"]), /wait a minute/);

    // An uncertain POST could already have delivered the message.
    for (const status of [503, 403, 429, 0]) {
      calls = fakeDiscord(() => {
        if (status === 0) throw new Error("connection closed");
        return new Response("{}", { status });
      });
      assert.deepEqual(await interact(3, back, source, env), { type: 6 });
      assert.deepEqual(calls, [notice]);
    }
  });

  it("gives a catalog episode its own website and Apple track without sending Apple any selection data", async () => {
    const website = "https://darknetdiaries.com/";
    const selected = {
      show: DARKNET.show,
      id: "79b4cef15dc656c6",
      title: "184: NoirNet 2",
      number: 184,
      at: 1797321600,
      seconds: 2101,
      website: website + "episode/184",
    };
    const value = {
      show: DARKNET.show,
      title: DARKNET.title,
      apple: DARKNET.apple,
      website,
      selected,
    };
    const env = testEnv({ CATALOG: { ...CATALOG, podcast: async () => ({ ok: true, value }) } });
    let directory = seed("apple_episodes", "darknet.json");
    const open = async () => {
      calls = fakeDiscord((line) =>
        line.startsWith("PATCH ") ? new Response("{}") : new Response(directory),
      );
      await interact(
        3,
        { custom_id: "episode:" + DARKNET.show + ":" + selected.id, component_type: 2 },
        { permissions: "0", bot: "0" },
        env,
      );
      const lookup = calls.shift();
      assert.equal(
        lookup?.line.split(" ")[1],
        "https://itunes.apple.com/lookup?id=1296350485&entity=podcastEpisode&limit=50&country=us",
      );
      assert.equal(lookup.authorization, null);
      assert.deepEqual(lookup.body, {});
      const detail = edited();
      native(detail);
      return JSON.stringify(detail);
    };
    const direct = await open();
    assert.ok(direct.includes(selected.website));
    assert.ok(direct.includes("https://podcasts.apple.com/podcast/id1296350485?i=1000807172576"));
    assert.doesNotMatch(direct, /Show on Apple Podcasts|podcastindex|private|guid/i);
    directory = "{}";
    selected.website = "https://unrelated.org/episodes/184";
    const fallback = await open();
    assert.match(
      fallback,
      /"label":"Show on Apple Podcasts","url":"https:\/\/podcasts\.apple\.com\/podcast\/id1296350485"/,
    );
    assert.match(fallback, /"label":"Website","url":"https:\/\/darknetdiaries\.com\/"/);
    assert.doesNotMatch(fallback, /unrelated|\?i=/);
  });

  it("keeps a direct episode page only for the listed Apple show and falls back to the show site", () => {
    const website = "https://studio.org/show";
    const apple = "https://podcasts.apple.com/podcast/id12345";
    const buttons = (page: string) =>
      podcastPage(DM, 7, ITEM.id, undefined, {
        ok: true,
        value: { ...SHOW, website, selected: { ...ITEM, page } },
      })
        .components.flatMap((row) => row.components)
        .flatMap((button) => ("url" in button ? [[button.label, button.url]] : []));
    assert.deepEqual(buttons(apple + "?i=456"), [
      ["Website", website],
      ["Apple Podcasts", apple + "?i=456"],
    ]);
    assert.deepEqual(buttons(apple + "6?i=456"), [
      ["Website", website],
      ["Show on Apple Podcasts", apple],
    ]);
  });

  it("uses catalog episode art and then the show cover without fetching images", async () => {
    const cover = DARKNET.cover.replace("darknet-diaries-rss", "show");
    const episode = DARKNET.cover.replace("darknet-diaries-rss", "episode");
    const selected = { ...ITEM, cover: episode };
    const card = { ...SHOW, cover };
    const searchPodcasts = vi.fn(async () => ({
      ok: true,
      value: { episodes: [ITEM], previews: [{ ...card, selected }] },
    }));
    const podcast = vi.fn(async (_show: number, id?: string) => ({
      ok: true,
      value: id ? { ...card, selected } : card,
    }));
    const env = testEnv({ CATALOG: { ...CATALOG, searchPodcasts, podcast } });
    const from = { permissions: "0", bot: "0" };
    await type("podcasts", { query: "stars", kind: "episode" }, from, env);
    const list = JSON.stringify(calls.at(-1)?.body);
    assert.ok(list.includes(episode));
    assert.ok(!list.includes(cover));
    for (const [id, image] of [
      ["episode:7:" + ITEM.id, episode],
      ["show:7", cover],
    ] as const) {
      await interact(3, { custom_id: id, component_type: 2 }, from, env);
      const reply = calls.at(-1)?.body;
      assert.equal(reply?.["flags"], V2);
      assert.ok(JSON.stringify(reply).includes(image));
    }
    assert.deepEqual(podcast.mock.calls, [
      [7, ITEM.id, undefined],
      [7, undefined, undefined],
    ]);
    assert.equal(searchPodcasts.mock.calls.length, 1);
    assert.equal(calls.length, 4);
    assert.equal(
      calls[1]?.line.split(" ")[1],
      "https://itunes.apple.com/lookup?id=12345&entity=podcastEpisode&limit=50&country=us",
    );
    assert.equal(calls.filter(({ line }) => line.startsWith("PATCH /webhooks/")).length, 3);
  });

  it("preserves dotted names in the menu and private card but excludes addresses", () => {
    const value = {
      show: 7,
      title: "Node.js",
      author: "Vue.js example.com feeds.invalid/a mentions@example.net https://pod.example",
    };
    const results = podcastResults(DM, "show", { ok: true, value: { podcasts: [value] } });
    const page = podcastPage(DM, 7, undefined, undefined, { ok: true, value });
    const menu = results.components[0]?.components[0];
    assert.ok(menu?.type === 3 && menu.options[0]?.label.includes("Node.js"));
    for (const card of [results, page]) {
      const body = JSON.stringify(wireMessage(card)).replaceAll("\\", "");
      assert.match(body, /Node\.js/);
      assert.match(body, /Vue\.js/);
      assert.doesNotMatch(body, /example|feeds\.invalid|mentions@/);
    }
  });

  it("falls back to the correct show's art for missing or unsafe episode art", () => {
    const episode = DARKNET.cover.replace("darknet-diaries-rss", "episode");
    const rejected = [
      undefined,
      null,
      episode + "?sig=private",
      "https://is1-ssl.mzstatic.com/cover.jpg",
    ];
    for (const cover of [episode, ...rejected]) {
      const selected = { ...ITEM, cover };
      const value = { ...SHOW, cover: DARKNET.cover, selected };
      const expected = cover === episode ? episode : DARKNET.cover;
      const detail = podcastPage(DM, 7, ITEM.id, undefined, { ok: true, value });
      assert.equal(detail.embeds?.[0]?.thumbnail?.url, expected);
      assert.match(readable(detail).content, /Exploring Venus/);
      const list = podcastResults(DM, "episode", {
        ok: true,
        value: {
          episodes: [ITEM, { ...ITEM, id: "f".repeat(16) }, { ...ITEM, show: 8 }],
          previews: [value],
        },
      });
      assert.deepEqual(
        list.embeds?.map((e) => e.thumbnail?.url),
        [expected, DARKNET.cover, undefined],
      );
    }
    const other = { ...ITEM, show: 8, cover: episode };
    const value = { ...SHOW, cover: DARKNET.cover, selected: other };
    const list = podcastResults(DM, "episode", {
      ok: true,
      value: { episodes: [ITEM], previews: [value] },
    });
    assert.equal(list.embeds?.[0]?.thumbnail?.url, DARKNET.cover);
    assert.deepEqual(podcastPage(DM, 7, ITEM.id, undefined, { ok: true, value }).embeds, []);
  });

  it("searches episodes separately and keeps controls without Embed Links", async () => {
    const first = await type(
      "podcasts",
      { query: "stars", kind: "episode" },
      { permissions: "0", bot: "0" },
      testEnv({ CATALOG }),
    );
    assert.equal(first.data?.flags, 0);
    const answer = edited();
    assert.equal(answer.flags, V2);
    assert.equal(answer.embeds, undefined);
    assert.match(native(answer), /Exploring Venus.*Night skies.*1 h 1 min.*trip to Venus/);
    assert.ok(JSON.stringify(answer.components).includes("episode:7:" + ITEM.id));
  });

  it("keeps a feed page ahead of a stale directory choice and never selects by position", async () => {
    const feed = {
      ...SHOW,
      total: undefined,
      episodes: [{ ...ITEM, show: 9, title: "Wrong show" }, ITEM, ITEM],
    };
    const env = testEnv({
      CATALOG: { ...CATALOG, podcast: async () => ({ ok: true, value: feed }) },
    });
    const from = {
      permissions: "0",
      message: { application_id: ID.application, flags: V2 | 64, components: [] },
    };
    const choose = async (value: string) => {
      assert.deepEqual(
        await interact(3, { custom_id: "podcast", component_type: 3, values: [value] }, from, env),
        { type: 6 },
      );
      return edited();
    };
    const page = await choose("show:7");
    assert.doesNotMatch(native(page), /Wrong show|indexed|Latest episodes · Apple/);
    const menu = page.components[1]?.components[0];
    assert.ok(menu?.type === 3);
    assert.deepEqual(
      menu.options.map((option) => option.value),
      ["episode:7:" + ITEM.id],
    );
    const stale = native(await choose("episode:7:a-1234567"));
    assert.match(stale, /Refresh the show.*show:7/);
    assert.doesNotMatch(stale, /Exploring Venus|a-1234567/);
  });

  it("keeps controls on permission errors, retaining the permanent V2 flag on private repaints", async () => {
    const env = testEnv({ CATALOG });
    const denyFirst = () => {
      let first = true;
      calls = fakeDiscord(() => {
        const status = first ? 403 : 200;
        first = false;
        return new Response("{}", { status });
      });
    };
    denyFirst();
    await type("podcasts", { query: "stars" }, { permissions: "0", bot: "0" }, env);
    assert.equal(calls.length, 2);
    const original = calls[1]!.body;
    assert.match(original.content, /Night skies.*[\s\S]*About stars/);
    assert.match(JSON.stringify(original["components"]), /show:7/);
    assert.ok(!("embeds" in original));
    denyFirst();
    const reply = await interact(
      3,
      { custom_id: "show:7", component_type: 2 },
      {
        permissions: "0",
        bot: "0",
        message: { application_id: ID.application, flags: V2 | 64, components: [] },
      },
      env,
    );
    assert.deepEqual(reply, { type: 6 });
    assert.equal(calls.length, 2);
    const second = calls[1]!.body as unknown as Message;
    assert.match(native(second), /Night skies.*Latest episodes.*Exploring Venus.*episode:7:/);
    assert.doesNotMatch(native(second), /"type":17/);
    assert.deepEqual(second.allowed_mentions, { parse: [] });
  });

  it("separates long notes from the card header and keeps the episode selector outside the disclosure", () => {
    const description =
      "Opening words. " + "Quiet stars fill the midnight sky. ".repeat(12) + "Final thought.";
    const feed = {
      ...SHOW,
      cover: DARKNET.cover,
      description,
      episodes: Array.from({ length: 10 }, (_, i) => ({
        ...ITEM,
        id: String(i).repeat(16),
        title: "Story " + String(i + 1),
      })),
    };
    const show = wireMessage(podcastPage(DM, 7, undefined, undefined, { ok: true, value: feed }));
    const output = native(show);
    assert.match(
      output,
      /## Night skies.*"content":"The stars".*"content":"-# Science · English.*"type":11/,
    );
    assert.match(
      output,
      /About this show.*Opening words.*"type":24.*Read more.*Final thought.*Latest episodes/,
    );
    assert.equal(output.match(/Opening words/g)?.length, 1);
    assert.equal(output.match(/Quiet stars/g)?.length, 12);
    const heading = JSON.stringify(show.components[0]);
    assert.match(heading, /Story 1.*Story 2.*Story 3/);
    assert.doesNotMatch(heading, /Story 4|Choose an episode/);
    const select = JSON.stringify(show.components[1]);
    assert.match(select, /Choose an episode.*10 options/);
    assert.ok(select.includes("Story 10") && select.includes("episode:7:9999999999999999"));
    const episode = wireMessage(
      podcastPage(DM, 7, ITEM.id, undefined, {
        ok: true,
        value: { ...feed, selected: { ...ITEM, notes: description } },
      }),
    );
    const opened = native(episode);
    assert.match(
      opened,
      /## Exploring Venus.*Night skies.*1 h 1 min.*About this episode.*Opening words.*"type":24.*Final thought/,
    );
    assert.ok(opened.includes(DARKNET.cover));
    assert.doesNotMatch(opened, /Choose an episode|Story 1/);
  });

  it("opens shows privately even when a public source is legacy or missing", async () => {
    for (const message of [
      undefined,
      { application_id: ID.application, flags: 0, components: [] },
    ]) {
      const first = await interact(
        3,
        { custom_id: "show:7", component_type: 2 },
        { permissions: "0", message },
        testEnv({ CATALOG }),
      );
      assert.deepEqual(first, { type: 5, data: { flags: 64 } });
      assert.match(native(edited()), /## Night skies/);
    }
  });

  it("opens an episode from a native list in a fresh private reply and leaves the list in place", async () => {
    const env = testEnv({ CATALOG });
    await type("podcasts", { query: "stars", kind: "episode" }, { permissions: "0" }, env);
    const list = edited();
    const episode = "episode:7:" + ITEM.id;
    for (const data of [
      { custom_id: episode, component_type: 2 },
      { custom_id: "podcast", component_type: 3, values: [episode] },
    ]) {
      const user = { id: ID.user, username: "reader" };
      const body = JSON.stringify({
        type: 3,
        application_id: ID.application,
        token: "interaction-token",
        data,
        guild_id: ID.guild,
        channel_id: ID.channel,
        member: { user, permissions: "0" },
        app_permissions: "562949953440768",
        authorizing_integration_owners: { 0: ID.guild },
        message: {
          ...list,
          flags: V2,
          application_id: ID.application,
          interaction_metadata: { user },
        },
      });
      const response = await call(
        "/v1/interactions",
        { method: "POST", body, headers: await sign(body) },
        env,
      );
      assert.deepEqual(await response.json(), { type: 5, data: { flags: 64 } });
      const detail = edited(true);
      assert.match(native(detail), /## Exploring Venus.*About this episode/);
    }
  });

  it("charges the global budget first and handles absent, failing or older catalogs", async () => {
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
    assert.match(bare.embeds?.[0]?.description ?? "", /Browse this show on Podcast Index/);
  });

  it("shows the directory artwork, readable language and listening options even without a local episode page", () => {
    const page = podcastPage(DM, DARKNET.show, undefined, undefined, { ok: true, value: DARKNET });
    assert.deepEqual(page.embeds?.[0]?.thumbnail, { url: DARKNET.cover });
    const lines = page.embeds?.[0]?.description ?? "";
    assert.match(
      lines,
      /Jack Rhysider\nTechnology · English\n\n\*\*About this show\*\*\nExplore true stories/,
    );
    assert.match(
      lines,
      /cyber crime.*\n\n\*\*Listen to episodes\*\*\nBrowse this show on Apple Podcasts/,
    );
    assert.doesNotMatch(lines, /¿|➔|\beng\b/);
    const controls = JSON.stringify(page.components);
    assert.match(controls, /podcasts\.apple\.com\/podcast\/id1296350485/);
    assert.match(controls, /form:podcasts/);
    assert.doesNotMatch(controls, /episodes:|episode:/);
  });

  it("attaches metadata by id, renders three visible cards, and retains all ten selections", () => {
    const more = Array.from({ length: 9 }, (_, i) => ({
      show: i + 1,
      title: "Extra show " + String(i),
    }));
    const reply = {
      ok: true,
      value: {
        podcasts: [{ show: DARKNET.show, title: DARKNET.title }, ...more],
        previews: [{ ...SHOW, show: 1 }, DARKNET, { ...DARKNET, show: 999 }],
      },
    };
    const list = podcastResults(DM, "show", reply, "Darknet Diaries");
    assert.equal(list.embeds?.length, 3);
    assert.match(list.content, /Darknet Diaries.*\n.*Top 3 of 10/);
    assert.equal(list.embeds?.[0]?.thumbnail?.url, DARKNET.cover);
    assert.match(list.embeds?.[0]?.description ?? "", /Jack Rhysider\nTechnology · English/);
    assert.match(list.embeds?.[1]?.description ?? "", /The stars/);
    assert.equal(list.embeds?.[2]?.description, undefined);
    const menu = list.components[0]?.components[0];
    assert.ok(menu?.type === 3 && menu.options.length === 10);
    const sent = wireMessage(list);
    const panel = native(sent);
    assert.equal(sent.components.filter((row) => row.type === 17).length, 3);
    assert.equal(sent.flags, V2);
    assert.ok(panel.includes(DARKNET.cover));
    assert.match(panel, /"custom_id":"show:577105"/);
    assert.equal(panel.match(/"label":"Details"/gu)?.length, 3);
    assert.doesNotMatch(panel, /private\.invalid|➔/);
  });

  it("uses episode notes only for their exact show and id, with a readable UTC date", () => {
    const other = {
      ...ITEM,
      id: "0123456789abcdef",
      title: "Another episode",
      notes: "Different story",
    };
    const result = podcastResults(DM, "episode", {
      ok: true,
      value: {
        episodes: [
          { ...ITEM, notes: undefined },
          { ...other, notes: undefined },
          { ...other, show: 8, notes: undefined },
        ],
        previews: [
          { ...SHOW, selected: other },
          { ...SHOW, selected: ITEM },
        ],
      },
    });
    const cards = result.embeds;
    assert.match(cards?.[0]?.description ?? "", /Nov 14.*2023.*1 h 1 min[\s\S]*A trip to Venus/);
    assert.match(cards?.[1]?.description ?? "", /Different story/);
    assert.doesNotMatch(cards?.[2]?.description ?? "", /Different story|Venus/);
  });

  it("admits only the public static image folders of known podcast providers", () => {
    const id = "18744d5d-8091-4bb8-b41a-1ed06efcd508";
    for (const folder of [
      "image.simplecastcdn.com/images/" + id + "/" + id + "/3000x3000",
      "megaphone-images.spotifycdn.com/podcasts/" + id + "/image",
      "d3t3ozftmdmh3i.cloudfront.net/staging/podcast_uploaded_nologo/13",
      "d3t3ozftmdmh3i.cloudfront.net/production/podcast_uploaded/13",
      "assets.pippa.io/shows/" + "1".repeat(24),
      "pbcdn1.podbean.com/imglogo/image-logo/22",
      "artwork.captivate.fm/" + id,
      "substackcdn.com/feed/podcast/10",
    ]) {
      const url = "https://" + folder + "/img.png";
      assert.deepEqual(podcastThumbnail(url), { thumbnail: { url } });
    }
    for (const image of [
      DARKNET.cover + "?token=x",
      DARKNET.cover + "#img",
      DARKNET.cover.replace("images/", "/../"),
      DARKNET.cover.replace("prxu.org", "prxu.org.example"),
      DARKNET.cover.replace("https:", "http:"),
      DARKNET.cover.replace("images/", "rss/"),
      DARKNET.cover.replace("jpg", "svg"),
      undefined,
    ]) {
      assert.deepEqual(podcastThumbnail(image), {});
    }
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
