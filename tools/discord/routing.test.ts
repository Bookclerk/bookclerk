// The routing database's rules, over the Workers runtime's own D1.

import assert from "node:assert/strict";
import { env as bindings } from "cloudflare:test";
import { beforeEach, describe, it } from "vitest";

import {
  ABANDONED_MS,
  BLOCK_MS,
  CODE_TTL_MS,
  MAX_CODES,
  MAX_LINKS,
  MAX_SERVERS,
  RESERVE_MS,
  UNUSED_MS,
  type Destination,
  type Routing,
} from "./routing.ts";
import { emptyRouting, ID, link, pair } from "./test-support/bot.ts";

/** The clock. */
let now = 0;

/** The store under test. */
let routing: Routing;

/** Return the confirmed route selected for the test user. */
async function confirmed(guild?: string): Promise<Destination> {
  const selected = await routing.destination(ID.user, guild);
  assert.ok(selected && selected !== "pending" && selected.agreement);
  return selected;
}

/**
 * Asks for a pairing the library has room for.
 *
 * @param guild - Server id.
 * @param library - Library id.
 * @param channel - Channel id.
 * @returns The request's id.
 */
async function asked(guild: string, library: string, channel: string): Promise<string> {
  const request = await routing.requestPair(guild, library, channel);
  assert.ok(request !== undefined);
  return request;
}

beforeEach(async () => {
  now = 1_000_000_000_000;
  routing = await emptyRouting(() => now);
  await routing.addLibrary("a", { name: "Library A", secretHash: "ha" });
  await routing.addLibrary("b", { name: "Library B", secretHash: "hb" });
});

describe("Routing", () => {
  it("keeps a library's name and secret hash", async () => {
    assert.equal(await routing.secretHash("a"), "ha");
    assert.equal(await routing.secretHash("x"), undefined);
    await routing.rename("a", "New name");
    assert.equal(await routing.libraryName("a"), "New name");
    assert.equal(await routing.libraryName("x"), undefined);
  });

  it("gives a code out once, to its own kind, until it runs out", async () => {
    assert.equal(await routing.addCode("a", "patron", "h1"), true);
    assert.equal(await routing.addCode("b", "patron", "h1"), false);
    assert.deepEqual(await routing.peekCode("h1"), {
      library: "a",
      name: "Library A",
      kind: "patron",
    });
    assert.equal(await routing.takeCode("h1", "server"), undefined);
    assert.equal(await routing.takeCode("h1", "patron"), "a");
    assert.equal(await routing.takeCode("h1", "patron"), undefined);

    await routing.addCode("a", "patron", "h2");
    now += CODE_TTL_MS;
    assert.equal(await routing.peekCode("h2"), undefined);
    assert.equal(await routing.takeCode("h2", "patron"), undefined);
    assert.equal(await routing.addCode("b", "server", "h2"), true);
  });

  it("limits the codes a library has waiting", async () => {
    for (let i = 0; i < MAX_CODES; i++)
      assert.equal(await routing.addCode("a", "patron", `c${String(i)}`), true);
    assert.equal(await routing.addCode("a", "patron", "one-more"), false);
    assert.equal(await routing.addCode("b", "patron", "one-more"), true);
    now += CODE_TTL_MS;
    assert.equal(await routing.addCode("a", "patron", "later"), true);
    await routing.purge();
    assert.notEqual(await routing.peekCode("later"), undefined);
  });

  it("lists a person's default library first", async () => {
    await link(routing, ID.user, "a");
    now += 1;
    await link(routing, ID.user, "b");
    await link(routing, ID.user, "missing");
    const ids = async (): Promise<string[]> =>
      (await routing.librariesOf(ID.user)).map((row) => row.id);
    assert.deepEqual(await ids(), ["a", "b"]);
    await routing.choose(ID.user, "b");
    assert.deepEqual(await ids(), ["b", "a"]);
    await link(routing, ID.user, "b");
    assert.deepEqual(await ids(), ["b", "a"]);
    await routing.unlink(ID.user, "b");
    assert.deepEqual(await ids(), ["a"]);
    assert.deepEqual(await routing.forget(ID.user), ["a"]);
    assert.deepEqual(await ids(), []);
  });

  it("pairs a server with one library at a time", async () => {
    assert.equal(await pair(routing, ID.guild, "a", "c1"), true);
    assert.equal(await pair(routing, ID.guild, "b", "c2"), false);
    await routing.block(ID.guild, "c1");
    assert.equal((await routing.pairing(ID.guild))?.blockedUntil, now + BLOCK_MS);
    assert.equal(await pair(routing, ID.guild, "a", "c3"), true);
    assert.deepEqual(await routing.pairing(ID.guild), {
      library: "a",
      name: "Library A",
      channel: "c3",
      blockedUntil: 0,
    });
    assert.equal(await routing.unpair(ID.guild, "b"), false);
    assert.equal(await routing.unpair(ID.guild, "a"), true);
    assert.equal(await routing.pairing(ID.guild), undefined);
  });

  it("distinguishes a link being confirmed from no links and respects the selected library", async () => {
    assert.equal(await routing.destination(ID.user), undefined);
    await routing.reserveLink(ID.user, "a");
    assert.equal(await routing.destination(ID.user), "pending");
    now += RESERVE_MS;
    assert.equal(await routing.destination(ID.user), undefined);
    await pair(routing, ID.guild, "a", ID.channel);
    await link(routing, ID.user, "b");
    await routing.reserveLink(ID.user, "a");
    const b = await confirmed();
    assert.deepEqual([b.id, b.name], ["b", "Library B"]);
    assert.deepEqual(await routing.destination(ID.user, ID.guild), b);
    await link(routing, ID.user, "a");
    await routing.choose(ID.user, "b");
    assert.deepEqual(await routing.destination(ID.user), b);
    const a = await confirmed(ID.guild);
    assert.deepEqual([a.id, a.name], ["a", "Library A"]);
    assert.notEqual(a.agreement, b.agreement);
  });

  it("versions existing confirmed links once and ignores pre-upgrade questions", async () => {
    await link(routing, ID.user, "a");
    await bindings.ROUTING.prepare(
      "UPDATE links SET request_id = NULL WHERE waits_until = 0",
    ).run();
    const { agreement } = await confirmed();
    assert.equal((await confirmed()).agreement, agreement);
    assert.equal(await routing.linkedName(ID.user, "a", agreement), "Library A");
    assert.equal(await routing.linkedName(ID.user, "a", undefined), undefined);
  });

  it("distinguishes same-millisecond confirmations even when a stale refusal races the new one", async () => {
    await link(routing, ID.user, "a");
    const first = await confirmed();
    await link(routing, ID.user, "a");
    const second = await confirmed();
    assert.notEqual(first.agreement, second.agreement);
    assert.equal(await routing.linkedName(ID.user, "a", first.agreement), undefined);
    await routing.dropLink(ID.user, "a", now, first.agreement);
    assert.deepEqual(await confirmed(), second);
    await routing.dropLink(ID.user, "a", now, second.agreement);
    assert.equal(await routing.destination(ID.user), undefined);
  });

  it("holds a place while the library decides, within the limit", async () => {
    for (let i = 1; i < MAX_LINKS; i++) {
      await routing.addLibrary(`l${String(i)}`, { name: "L", secretHash: "h" });
      await link(routing, ID.user, `l${String(i)}`);
    }
    assert.equal(await routing.reserveLink(ID.user, "missing"), false);
    assert.equal(await routing.reserveLink(ID.user, "a"), true);
    // The waiting link counts, and can be asked for again.
    assert.equal(await routing.reserveLink(ID.user, "b"), false);
    assert.equal(await routing.reserveLink(ID.user, "a"), true);
    assert.equal((await routing.librariesOf(ID.user)).length, MAX_LINKS - 1);
    now += RESERVE_MS;
    assert.equal(await routing.reserveLink(ID.user, "b"), true);
    assert.equal(await routing.link(ID.user, "a", "r"), "ended");
    await link(routing, ID.user, "b");
    // One that is linked stays linked while it is asked for again.
    assert.equal(await routing.reserveLink(ID.user, "b"), true);
    now += RESERVE_MS;
    await routing.purge();
    assert.ok((await routing.librariesOf(ID.user)).some((one) => one.id === "b"));
  });

  it("forgets a link that still waits", async () => {
    await routing.reserveLink(ID.user, "a");
    const older = await routing.requestLink(ID.user, "a");
    assert.deepEqual(await routing.forget(ID.user), ["a"]);
    assert.equal(await routing.link(ID.user, "a", older), "ended");
    // The answer to the forgotten request does not settle a newer one.
    await routing.reserveLink(ID.user, "a");
    assert.equal(await routing.link(ID.user, "a", older), "replaced");
    const newer = await routing.requestLink(ID.user, "a");
    assert.equal(await routing.link(ID.user, "a", older), "replaced");
    assert.deepEqual(await routing.librariesOf(ID.user), []);
    assert.equal(await routing.link(ID.user, "a", newer), "done");
    assert.equal((await routing.librariesOf(ID.user)).length, 1);
    await routing.forget(ID.user);
    await routing.reserveLink(ID.user, "a");
    now += RESERVE_MS;
    await routing.purge();
    assert.deepEqual(await routing.forget(ID.user), []);
  });

  it("keeps a link agreed to after the question, and a pairing moved after the post", async () => {
    await link(routing, ID.user, "a");
    const asked = now;
    const { agreement } = await confirmed();
    assert.equal(await routing.linkedName(ID.user, "a", agreement), "Library A");
    assert.equal(await routing.linkedName(ID.other, "a", agreement), undefined);
    now += 1;
    // Linked again while the question waited.
    await link(routing, ID.user, "a");
    assert.equal(await routing.linkedName(ID.user, "a", agreement), undefined);
    assert.equal(
      await routing.linkedName(ID.user, "a", (await confirmed()).agreement),
      "Library A",
    );
    await routing.dropLink(ID.user, "a", asked);
    assert.equal((await routing.librariesOf(ID.user)).length, 1);
    await routing.dropLink(ID.user, "a", now);
    assert.equal((await routing.librariesOf(ID.user)).length, 0);

    await pair(routing, ID.guild, "a", "c1");
    await pair(routing, ID.guild, "a", "c2");
    await routing.block(ID.guild, "c1");
    await routing.dropPairing(ID.guild, "a", "c1");
    assert.equal((await routing.pairing(ID.guild))?.blockedUntil, 0);
    await routing.dropPairing(ID.guild, "a", "c2");
    assert.equal(await routing.pairing(ID.guild), undefined);
  });

  it("deletes everything that belongs to a library with it", async () => {
    await link(routing, ID.user, "a");
    await pair(routing, ID.guild, "a", "c1");
    await routing.addCode("a", "patron", "h");
    await routing.removeLibrary("a");
    assert.deepEqual(await routing.librariesOf(ID.user), []);
    assert.equal(await routing.pairing(ID.guild), undefined);
    assert.equal(await routing.peekCode("h"), undefined);
    assert.equal(await routing.addCode("b", "patron", "h"), true);
  });

  it("pairs only while the request waits", async () => {
    const ended = await asked(ID.guild, "a", "c1");
    assert.equal(await routing.endPairRequest(ID.guild), true);
    assert.equal(await routing.endPairRequest(ID.guild), false);
    assert.equal(await routing.pair(ID.guild, "a", ended), "ended");
    const older = await asked(ID.guild, "a", "c1");
    const newer = await asked(ID.guild, "b", "c1");
    assert.equal(await routing.pair(ID.guild, "a", older), "ended");
    now += RESERVE_MS;
    await routing.purge();
    assert.equal(await routing.pair(ID.guild, "b", newer), "ended");
  });

  it("ends a waiting move with the pairing when the library unpairs", async () => {
    await pair(routing, ID.guild, "a", "c1");
    const move = await asked(ID.guild, "a", "c2");
    assert.equal(await routing.unpair(ID.guild, "b"), false);
    assert.equal(await routing.unpair(ID.guild, "a"), true);
    assert.equal(await routing.pair(ID.guild, "a", move), "ended");
    assert.equal(await routing.pairing(ID.guild), undefined);
  });

  it("pairs the channel of the newest request, whichever answer comes first", async () => {
    const older = await asked(ID.guild, "a", "c1");
    const newer = await asked(ID.guild, "a", "c2");
    assert.equal(await routing.pair(ID.guild, "a", older), "replaced");
    assert.equal(await routing.pairing(ID.guild), undefined);
    assert.equal(await routing.pair(ID.guild, "a", newer), "done");
    assert.equal(await routing.pair(ID.guild, "a", older), "replaced");
    assert.equal((await routing.pairing(ID.guild))?.channel, "c2");
  });

  it("counts servers that wait for their library toward its limit", async () => {
    for (let n = 1; n < MAX_SERVERS; n++) await pair(routing, `g${String(n)}`, "a", "c");
    const first = await asked(ID.guild, "a", "c1");
    assert.equal(await routing.requestPair("late", "a", "c1"), undefined);
    // Another try of the same server, a paired one that moves, and another
    // library take no further place.
    const again = await asked(ID.guild, "a", "c2");
    await asked("g1", "a", "c2");
    await asked("late", "b", "c1");
    assert.equal(await routing.pair(ID.guild, "a", first), "replaced");
    assert.equal(await routing.pair(ID.guild, "a", again), "done");
    assert.equal(await routing.serversOf("a"), MAX_SERVERS);
    // A request that ran out leaves its place.
    await routing.unpair(ID.guild, "a");
    await asked(ID.guild, "a", "c1");
    now += RESERVE_MS;
    await asked("late", "a", "c1");
  });

  it("finds libraries that stayed away", async () => {
    await routing.seen("a");
    await routing.seen("b");
    now += ABANDONED_MS + 1;
    await routing.seen("b");
    assert.deepEqual(await routing.abandoned(10), ["a"]);
  });

  it("deletes a registration that was never used after a day", async () => {
    await routing.seen("a");
    now += UNUSED_MS;
    await routing.purge();
    assert.equal(await routing.libraryName("b"), "Library B");
    now += 1;
    await routing.purge();
    assert.equal(await routing.libraryName("b"), undefined);
    assert.equal(await routing.libraryName("a"), "Library A");
  });
});
