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
