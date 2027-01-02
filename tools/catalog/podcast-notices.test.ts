// The object that keeps hubs' calls, on a real SQLite database.

import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { describe, it, vi } from "vitest";

vi.mock("cloudflare:workers", () => ({
  DurableObject: class {
    readonly ctx: unknown;
    constructor(ctx: unknown) {
      this.ctx = ctx;
    }
  },
}));

const { PodcastNotices } = await import("./podcast-notices.ts");

/**
 * The object over an empty database.
 *
 * @returns It.
 */
function notices(): InstanceType<typeof PodcastNotices> {
  const database = new DatabaseSync(":memory:");
  const exec = (query: string, ...values: (number | string)[]): unknown[] =>
    database.prepare(query).all(...values);
  return new PodcastNotices({ storage: { sql: { exec } } } as unknown as DurableObjectState, {});
}

describe("PodcastNotices", () => {
  it("retains menus through refreshes and resolves a displaced selection only for the same feed", async () => {
    const store = notices();
    const begin = 1_800_000_000_000;
    const clock = vi.spyOn(Date, "now").mockReturnValue(begin);
    const episode = (id: string) => ({ id, title: "Broadcast", explicit: false, notes: "Studio" });
    const old = episode("deadbeef00000001");
    const shared = episode("deadbeef00000002");
    const latest = episode("deadbeef00000003");
    const initial = {
      episodes: {},
      website: "https://radio.org/",
      recent: [shared, { ...old, website: "https://radio.org/episodes/1" }],
    };
    const replacement = { episodes: {}, recent: [latest, shared] };
    try {
      const first = await store.claimArtwork(2, "abc", true);
      assert.ok(first.ticket);
      await store.ingestArtwork(2, first.ticket, initial);
      clock.mockReturnValue(begin + 30 * 60_000 - 1);
      assert.deepEqual(await store.claimArtwork(2, "abc", true), { art: initial });
      clock.mockReturnValue(begin + 30 * 60_000);
      const refresh = await store.claimArtwork(2, "abc", true, old.id);
      assert.ok(refresh.ticket);
      assert.deepEqual(refresh.art, initial);
      assert.deepEqual(await store.claimArtwork(2, "abc", true), { art: initial });
      await store.ingestArtwork(2, refresh.ticket, { episodes: {}, recent: [shared] }, true);
      assert.deepEqual(await store.claimArtwork(2, "abc", true), { art: initial });
      clock.mockReturnValue(begin + 40 * 60_000);
      const empty = await store.claimArtwork(2, "abc", true);
      assert.ok(empty.ticket);
      await store.ingestArtwork(2, empty.ticket, { episodes: {}, author: "New byline" });
      assert.deepEqual(await store.claimArtwork(2, "abc", true), { art: initial });
      clock.mockReturnValue(begin + 50 * 60_000);
      const success = await store.claimArtwork(2, "abc", true);
      assert.ok(success.ticket);
      await store.ingestArtwork(2, success.ticket, replacement);
      assert.deepEqual(await store.claimArtwork(2, "abc", true), { art: replacement });
      for (const id of [old.id, shared.id])
        assert.deepEqual(await store.claimArtwork(2, "abc", true, id), { art: initial });
      assert.deepEqual(await store.claimArtwork(2, "abc", true, latest.id), { art: replacement });
      clock.mockReturnValue(begin + 24 * 60 * 60_000);
      assert.deepEqual((await store.claimArtwork(2, "abc", true, old.id)).art, replacement);
      const changed = await store.claimArtwork(2, "xyz", true, latest.id);
      assert.ok(changed.ticket && !changed.art);
      assert.deepEqual(await store.take(0), { last: 0, changed: [], leases: [] });
    } finally {
      clock.mockRestore();
    }
  });

  it("saves a recovered website across both retained menus without renewing the rows or ticket", async () => {
    const store = notices();
    const begin = 1_800_000_000_000;
    const clock = vi.spyOn(Date, "now").mockReturnValue(begin);
    const row = (id: string) => ({ id, title: "Broadcast", notes: "", explicit: false });
    const older = row("0000000000000001"),
      shared = row("0000000000000002"),
      latest = row("0000000000000003");
    const first = { episodes: {}, recent: [shared, older] },
      second = { episodes: {}, recent: [latest, shared] };
    const website = "https://twit.tv/shows/security-now";
    try {
      for (const [index, page] of [first, second].entries()) {
        clock.mockReturnValue(begin + index * 30 * 60_000);
        const claim = await store.claimArtwork(2, "abc", true);
        assert.ok(claim.ticket);
        await store.ingestArtwork(2, claim.ticket, page);
      }
      clock.mockReturnValue(begin + 60 * 60_000);
      const refresh = await store.claimArtwork(2, "abc", true);
      assert.ok(refresh.ticket);
      await store.ingestArtwork(2, refresh.ticket, { website, episodes: {} }, true);
      await store.ingestArtwork(
        2,
        refresh.ticket,
        { website: "https://elsewhere.org/", episodes: {} },
        true,
      );
      assert.deepEqual(await store.claimArtwork(2, "abc", true), { art: { ...second, website } });
      assert.deepEqual(await store.claimArtwork(2, "abc", true, older.id), {
        art: { ...first, website },
      });
      clock.mockReturnValue(begin + 24 * 60 * 60_000);
      assert.deepEqual((await store.claimArtwork(2, "abc", true, older.id)).art, {
        ...second,
        website,
      });
      clock.mockReturnValue(begin + (24 * 60 + 30) * 60_000);
      assert.equal((await store.claimArtwork(2, "abc", true)).art, undefined);
    } finally {
      clock.mockRestore();
    }
  });

  it("fetches episode facts despite reusable artwork and keeps the artwork on an empty pull", async () => {
    const store = notices();
    const begin = 1_800_000_000_000;
    const clock = vi.spyOn(Date, "now").mockReturnValue(begin);
    const images = { cover: "https://substackcdn.com/feed/podcast/12/cover.jpg", episodes: {} };
    try {
      const first = await store.claimArtwork(9, "feed");
      assert.ok(first.ticket);
      await store.ingestArtwork(9, first.ticket, images);
      clock.mockReturnValue(begin + 30 * 60_000);
      assert.deepEqual(await store.claimArtwork(9, "feed"), { art: images });
      const second = await store.claimArtwork(9, "feed", true);
      assert.ok(second.ticket);
      assert.deepEqual(second.art, images);
      await store.ingestArtwork(9, second.ticket, { episodes: {}, description: "Science" });
      assert.deepEqual(await store.claimArtwork(9, "feed", true), {
        art: { ...images, description: "Science" },
      });
    } finally {
      clock.mockRestore();
    }
  });

  it("accepts a newly recovered cover without dropping a menu or replaying its old ticket", async () => {
    const held = notices();
    const clock = vi.spyOn(Date, "now").mockReturnValue(1_800_000_000_000);
    try {
      const first = await held.claimArtwork(4, "feed", true);
      assert.ok(first.ticket);
      const initial = {
        episodes: {},
        recent: [{ id: "deadbeef00000001", title: "Studio", explicit: false, notes: "" }],
      };
      await held.ingestArtwork(4, first.ticket, initial);
      clock.mockReturnValue(1_800_001_800_000);
      const refresh = await held.claimArtwork(4, "feed", true);
      assert.ok(refresh.ticket);
      const cover = "https://substackcdn.com/feed/podcast/12/cover.jpg";
      await held.ingestArtwork(4, refresh.ticket, { cover, episodes: {} }, true);
      await held.ingestArtwork(4, refresh.ticket, {
        cover: cover.replace("12", "13"),
        episodes: {},
      });
      assert.deepEqual(await held.claimArtwork(4, "feed", true), { art: { ...initial, cover } });
    } finally {
      clock.mockRestore();
    }
  });

  it("bounds artwork refreshes, isolates different feed addresses and leaves live notices alone", async () => {
    const held = notices();
    const art = { cover: "https://substackcdn.com/feed/podcast/12/cover.jpg", episodes: {} };
    const clock = vi.spyOn(Date, "now").mockReturnValue(1_800_000_000_000);
    try {
      const [first, other] = await Promise.all([
        held.claimArtwork(7, "abc"),
        held.claimArtwork(7, "abc"),
      ]);
      assert.ok(first.ticket);
      assert.deepEqual(other, {});
      await held.ingestArtwork(7, first.ticket, { episodes: {} });
      clock.mockReturnValue(1_800_000_599_999);
      assert.deepEqual(await held.claimArtwork(7, "abc"), {});
      clock.mockReturnValue(1_800_000_600_000);
      assert.ok((await held.claimArtwork(7, "abc")).ticket);
      const changed = await held.claimArtwork(7, "def");
      assert.ok(changed.ticket);
      await held.ingestArtwork(7, first.ticket, art);
      assert.deepEqual(await held.claimArtwork(7, "def"), {});
      await held.ingestArtwork(7, changed.ticket, art);
      clock.mockReturnValue(1_800_000_600_000 + 7 * 86_400_000 - 1);
      assert.deepEqual(await held.claimArtwork(7, "def"), { art });
      assert.ok((await held.claimArtwork(8, "def")).ticket);
      clock.mockReturnValue(1_800_000_600_000 + 7 * 86_400_000);
      assert.ok((await held.claimArtwork(7, "def")).ticket);
      assert.deepEqual(await held.take(0), { last: 0, changed: [], leases: [] });
    } finally {
      clock.mockRestore();
    }
  });

  it("keeps one call of each kind a show until a run has them", async () => {
    const held = notices();
    assert.deepEqual(await held.take(0), { last: 0, changed: [], leases: [] });
    await held.add(7);
    await held.add(9, 500);
    await held.add(7);
    await held.add(9, 0);
    await held.add(9);
    const first = await held.take(0);
    assert.deepEqual(first, { last: 5, changed: [7, 9], leases: [{ show: 9, until: 0 }] });
    // A run that lost the answer asks again, and hears what came since.
    await held.add(3);
    const again = await held.take(0);
    assert.deepEqual([again.last, again.changed], [6, [7, 9, 3]]);
    assert.deepEqual((await held.take(first.last)).changed, [3]);
  });

  it("numbers calls on after all were taken", async () => {
    const held = notices();
    await held.add(1);
    const { last } = await held.take(0);
    assert.deepEqual((await held.take(last)).changed, []);
    await held.add(1);
    assert.deepEqual(await held.take(last), { last: last + 1, changed: [1], leases: [] });
  });
});
