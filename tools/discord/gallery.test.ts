import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { COMMANDS } from "./commands.ts";
import { V2 } from "./discovery-layout.ts";
import { helpMessage } from "./render-help.ts";
import { checkCommands, gallery } from "./test-support/gallery.ts";
import { readingSamples } from "./test-support/gallery-reading.ts";
import { communitySamples } from "./test-support/gallery-community.ts";

describe("Discord visual coverage", () => {
  it("rejects a missing command, wrong command or duplicate case", async () => {
    const all = [...(await readingSamples()), ...communitySamples()];
    checkCommands(all);
    assert.throws(
      () => checkCommands(all.filter((row) => row.command !== "podcasts")),
      /registered command/,
    );
    assert.throws(
      () => checkCommands([...all, { ...all[0]!, command: "unknown" }]),
      /registered command/,
    );
    assert.throws(() => checkCommands([...all, all[0]!]), /Repeated gallery example/);
  });

  it("renders deterministic wire examples with no public patron details", async () => {
    const samples = await gallery();
    assert.deepEqual(samples, await gallery());
    for (const { id, private: hidden, payload, radar } of samples) {
      const json = JSON.stringify(payload);
      if (payload && typeof payload === "object" && "content" in payload)
        assert.ok(typeof payload.content === "string" && payload.content.length <= 2000, id);
      assert.doesNotMatch(json, /@everyone|@here|<@\d+>|play\.google\.com|books\.google\.com/, id);
      if (!hidden) {
        assert.equal(radar, undefined, id);
        assert.doesNotMatch(
          json,
          /\$\d|\bUSD\b|your taste|wishlist|Open in Discover|Open in my library/i,
          id,
        );
      }
      if (radar) {
        assert.match(radar, /^data:image\/png;base64,iVBOR/);
        assert.match(json, /attachment:\/\/taste\.png/);
      }
    }
  });

  it("covers help sections, prompts, autocomplete, privacy, native cards and delivery fallbacks", async () => {
    const samples = new Map((await gallery()).map((row) => [row.id, row]));
    const get = (id: string) => {
      const entry = samples.get(id);
      assert.ok(entry, "Missing gallery state " + id);
      return entry;
    };
    for (const row of helpMessage().components)
      for (const item of row.components) {
        if (item.type === 3)
          for (const { value } of item.options) {
            get("help-" + value);
            get("help-" + value + "-plain");
          }
        if (item.type === 2 && "custom_id" in item && item.custom_id.startsWith("form:"))
          get(item.custom_id.slice(5) + "-prompt");
      }
    for (const { name, options } of COMMANDS) {
      if (options?.some((option) => option.autocomplete)) get(name + "-suggestions");
      if (options?.some((option) => option.name === "private")) {
        for (const hidden of [true, false])
          assert.ok(
            [...samples.values()].some(
              (row) =>
                row.command === name && row.private === hidden && !row.id.endsWith("-prompt"),
            ),
            name,
          );
      }
    }
    for (const id of [
      "recommend-catalog",
      "recommend-club",
      "series-first",
      "series-library",
      "series-library-private",
      "series-middle",
      "series-last",
      "podcasts-shows",
      "podcasts-indexed",
      "podcasts-recent",
      "podcasts-episode",
      "podcasts-episode-inherited",
      "book-catalog",
      "book-private-member",
      "book-pricing-member",
    ]) {
      const { payload } = get(id);
      assert.ok(
        payload && typeof payload === "object" && "flags" in payload && payload.flags === V2,
        id,
      );
      assert.ok(!("embeds" in payload) && !("content" in payload), id);
      if (id.startsWith("recommend-") || id === "series-first")
        assert.equal(JSON.stringify(payload).split('"label":"Details"').length - 1, 5, id);
    }
    const episode = JSON.stringify(get("podcasts-episode").payload);
    assert.match(episode, /coast\.example\.org\/episodes\/12\//);
    assert.match(episode, /podcasts\.apple\.com\/podcast\/id50123\?i=50719/);
    const inherited = JSON.stringify(get("podcasts-episode-inherited").payload);
    assert.match(inherited, /"https:\/\/coast\.example\.org\/"/);
    assert.ok(get("series-library-private").private);
    assert.ok(get("recommend-global-empty").private);
    assert.match(JSON.stringify(get("book-catalog").payload), /libro\.fm\/audiobooks/);
    const stores = JSON.stringify(get("book-work-stores").payload);
    assert.match(stores, /books\.apple\.com\/us\/audiobook\/id12345/);
    assert.match(stores, /books\.apple\.com\/us\/book\/id23145/);
    assert.doesNotMatch(stores, /\$[0-9]/);
    assert.ok(get("book-pricing-member").radar);
    assert.match(JSON.stringify(get("nominations-long").payload), /and \d+ more/);
    assert.match(JSON.stringify(get("book-pricing-no-link").payload), /JPY/);
    assert.doesNotMatch(JSON.stringify(get("book-pricing-no-link").payload), /"url"/);
    assert.match(JSON.stringify(get("book-pricing-markets").payload), /2 credits.*CAD/);
    assert.doesNotMatch(JSON.stringify(get("book-private-no-uploads")), /attachment:|data:image/);
    assert.match(JSON.stringify(get("book-catalog-no-embeds").payload), /Check pricing/);
    for (const id of [
      "book-wishlist-saved",
      "book-wishlist-expired",
      "book-pricing-owned",
      "podcasts-older",
      "podcasts-repaint-text",
      "podcasts-directory",
    ])
      assert.ok(get(id).private, id);
    for (const id of [
      "podcasts-shows-text",
      "recommend-club-text",
      "series-text",
      "book-catalog-text",
    ])
      assert.match(JSON.stringify(get(id).payload), /"content":".+/);
    assert.match(JSON.stringify(get("vote-poll").payload), /"poll":/);
  });
});
