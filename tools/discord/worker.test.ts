// The bot end to end: signed commands in, a library on a real WebSocket,
// and a stand-in for Discord's API.

import assert from "node:assert/strict";
import { env as bindings, runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { afterEach, beforeEach, describe, it, vi } from "vitest";

import { inTime } from "./answers.ts";
import { pickLibrary } from "./bot.ts";
import { COMMANDS } from "./commands.ts";
import { PING } from "./frames.ts";
import { MAX_INTERACTION, parseInteraction } from "./interactions.ts";
import { sha256 } from "./library-key.ts";
import { MAX_NOTICES, MAX_SOCKETS, MAX_WAITING, type Exchange } from "./library.ts";
import { EPHEMERAL, refusedMessage, SUPPRESS_EMBEDS, TEXT } from "./render.ts";
import { ABANDONED_MS, MAX_LINKS, MAX_SERVERS, Routing } from "./routing.ts";
import {
  call,
  emptyRouting,
  fakeDiscord,
  FakeLibrary,
  ID,
  interact,
  link,
  pair,
  SHUT,
  sign,
  testEnv,
  type,
  typeCode,
  type DiscordCall,
} from "./test-support/bot.ts";
import worker, { purge } from "./worker.ts";

/** Permission bits of someone who manages the server. */
const MANAGER = { permissions: "32" };

/** Permission bits of anyone else. */
const MEMBER = { permissions: "2048" };

/** The routing database. */
let routing: Routing;

/** What the bot sent Discord. */
let discord: DiscordCall[];

beforeEach(async () => {
  routing = await emptyRouting();
  discord = fakeDiscord();
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/**
 * Waits for the bot's next call to Discord.
 *
 * @returns The call.
 */
function sent(): Promise<DiscordCall> {
  return vi.waitFor(() => {
    const next = discord.shift();
    if (next === undefined) throw new Error("no call to Discord");
    return next;
  });
}

/**
 * A connected library that a person has linked.
 *
 * @param name - Library name.
 * @returns The library.
 */
async function linked(name?: string): Promise<FakeLibrary> {
  const library = await (await FakeLibrary.register(name)).connect();
  await link(routing, ID.user, library.id);
  return library;
}

describe("routes", () => {
  it("answers only what it serves", async () => {
    assert.equal((await call("/")).status, 404);
    assert.equal((await call("/constructor")).status, 404);
    assert.equal((await call("/v1/interactions")).status, 405);
    assert.equal((await call("/v1/libraries")).headers.get("Allow"), "POST, DELETE");
    assert.match(await (await call("/robots.txt")).text(), /Disallow: \//);
    const { ROUTING: _, ...bare } = testEnv();
    assert.equal((await call("/v1/connect", {}, bare)).status, 503);
    await purge(bare);
    const response = await worker.fetch(
      new Request("https://bot.example/robots.txt") as Parameters<typeof worker.fetch>[0],
      testEnv(),
      {} as ExecutionContext,
    );
    assert.equal(response.status, 200);
    assert.equal(response.headers.get("X-Content-Type-Options"), "nosniff");
  });

  it("answers 503 to Discord until the application is registered", async () => {
    for (const missing of [{ DISCORD_BOT_KEY: "" }, { DISCORD_BOT_ID: "" }]) {
      const response = await call("/v1/interactions", { method: "POST" }, testEnv(missing));
      assert.equal(response.status, 503);
    }
  });
});

describe("interactions", () => {
  it("answers Discord's ping only when it is signed", async () => {
    const body = '{"type":1}';
    const post = (headers: Record<string, string>): Promise<Response> =>
      call("/v1/interactions", { method: "POST", body, headers });
    const good = await post(await sign(body));
    assert.deepEqual(await good.json(), { type: 1 });
    assert.equal((await post(await sign(body + " "))).status, 401);
    assert.equal((await post({})).status, 401);
    assert.equal((await call("/v1/interactions", { method: "POST" })).status, 401);
    const long = "x".repeat(MAX_INTERACTION + 1);
    assert.equal((await call("/v1/interactions", { method: "POST", body: long })).status, 413);
  });

  it("does not act on commands it does not know or that are for another bot", async () => {
    assert.equal((await type("dance")).data?.content, TEXT.unknown);
    const env = testEnv({ DISCORD_BOT_ID: "999999999999999999" });
    assert.equal((await type("help", {}, {}, env)).data?.content, TEXT.unknown);
  });

  it("requires the caller's identity but no member permission bits on a signed command", async () => {
    const body = JSON.stringify({
      type: 2,
      application_id: ID.application,
      token: "t",
      guild_id: ID.guild,
      channel_id: ID.channel,
      member: { user: { id: ID.user, username: "reader" } },
      authorizing_integration_owners: { 0: ID.guild },
      data: { name: "unpair" },
    });
    const response = await call("/v1/interactions", {
      method: "POST",
      body,
      headers: await sign(body),
    });
    assert.equal(response.status, 200);
    const answer = await response.json<{ data: { content: string } }>();
    assert.equal(answer.data.content, TEXT.notPaired);
    assert.equal(parseInteraction(body.replace(ID.user, "missing")), undefined);
  });

  it("limits how fast one person can use it", async () => {
    const slow = testEnv({ LIMIT_COMMANDS: SHUT });
    assert.equal((await type("help", {}, {}, slow)).data?.content, TEXT.tooManyTries);
    const codes = testEnv({ LIMIT_CODES: SHUT });
    const tried = await type("link", { code: "ABCD2345" }, {}, codes);
    assert.equal(tried.data?.content, TEXT.tooManyTries);
    const pressed = await interact(3, { custom_id: `link:${await sha256("x")}` }, {}, codes);
    assert.equal(pressed.data?.content, TEXT.tooManyTries);
  });

  it("answers privately before searching when the command limit cannot be checked", async () => {
    const env = testEnv({
      LIMIT_COMMANDS: {
        limit: async () => {
          throw new Error("unavailable");
        },
      },
    });
    const answer = await type("book", { private: true, query: "private" }, {}, env);
    assert.equal(answer.type, 4);
    assert.equal(answer.data?.flags, EPHEMERAL | SUPPRESS_EMBEDS);
    assert.equal(answer.data?.content, TEXT.commandUnavailable);
  });

  it("defines each command so that Discord's own form of it is understood", () => {
    for (const command of COMMANDS) {
      assert.ok(command.description.length <= 100, command.name);
      const options = (command.options ?? []).map(({ type: kind, name, choices }) => ({
        type: kind,
        name,
        value: kind === 5 ? true : kind === 4 ? 2 : (choices?.[0]?.value ?? "abc"),
      }));
      const parsed = parseInteraction(
        JSON.stringify({
          type: 2,
          application_id: ID.application,
          token: "t",
          user: { id: ID.user, username: "u" },
          data: { name: command.name, options },
        }),
      );
      assert.equal(parsed?.kind, "command", command.name);
    }
    assert.equal(new Set(COMMANDS.map((c) => c.name)).size, COMMANDS.length);
    // The rest also works for someone who added the bot to their own
    // account, in any conversation.
    const servers = /^(un)?pair$|^(nominat|withdraw|vote|picks?$|clearclub)/;
    for (const { name, contexts, integration_types: installs } of COMMANDS) {
      assert.deepEqual(contexts, servers.test(name) ? [0] : [0, 1, 2], name);
      assert.deepEqual(installs, servers.test(name) ? [0] : [0, 1], name);
    }
    const managed = COMMANDS.filter((c) => c.default_member_permissions !== undefined);
    const names = ["pair", "unpair", "vote", "pick", "clearclub"];
    assert.deepEqual(
      managed.map((c) => c.name),
      names,
    );
  });

  it("hands out the page that adds the bot", async () => {
    const { data } = await type("addbot");
    assert.equal(data?.flags, EPHEMERAL | SUPPRESS_EMBEDS);
    assert.deepEqual(data?.components?.[0]?.components, [
      {
        type: 2,
        style: 5,
        label: "Add Bookclerk",
        url: "https://discord.com/oauth2/authorize?client_id=123456789012345678",
      },
    ]);
  });
});

describe("registration", () => {
  it("refuses what is not a registration", async () => {
    const post = (body: string, contentType = "application/json"): Promise<Response> =>
      call("/v1/libraries", { method: "POST", body, headers: { "Content-Type": contentType } });
    assert.equal((await post("{}", "text/plain")).status, 415);
    assert.equal((await post("{")).status, 400);
    assert.equal((await post(" ".repeat(2000))).status, 413);
    const shut = testEnv({ LIMIT_REGISTER: SHUT });
    assert.equal((await call("/v1/libraries", { method: "POST" }, shut)).status, 429);
    const shutIp = testEnv({ LIMIT_LIBRARY: SHUT });
    assert.equal((await call("/v1/connect", {}, shutIp)).status, 429);
  });

  it("connects only the library that knows the secret", async () => {
    const library = await FakeLibrary.register();
    const connect = (headers: Record<string, string>): Promise<Response> =>
      call("/v1/connect", { headers });
    const good = {
      Upgrade: "websocket",
      "Sec-WebSocket-Protocol": "bookclerk-discord.v1",
      Authorization: library.authorization,
    };
    assert.equal((await connect({ ...good, Upgrade: "h2c" })).status, 426);
    assert.equal((await connect({ ...good, "Sec-WebSocket-Protocol": "other" })).status, 400);
    const other = await FakeLibrary.register();
    const mixed = `Bearer ${library.id}.${other.authorization.split(".")[1] ?? ""}`;
    assert.equal((await connect({ ...good, Authorization: mixed })).status, 401);
    const { Authorization: _, ...anonymous } = good;
    assert.equal((await connect(anonymous)).status, 401);
    assert.equal((await call("/v1/libraries", { method: "DELETE" })).status, 401);
    await library.connect();
  });

  it("deletes a library with its links and closes its socket", async () => {
    const library = await linked();
    await type("book", { private: true, query: "private" });
    await library.next();
    const headers = { Authorization: library.authorization };
    assert.equal((await call("/v1/libraries", { method: "DELETE", headers })).status, 204);
    await vi.waitFor(() => assert.equal(library.closed?.reason, "library removed"));
    assert.equal((await sent()).body.content, TEXT.offline);
    await type("book", { private: true, query: "dune", scope: "library" });
    assert.equal((await sent()).body.content, TEXT.noLink);
    assert.equal((await call("/v1/libraries", { method: "DELETE", headers })).status, 401);
  });

  it("deletes libraries that stayed away, but not one still connected", async () => {
    const away = await FakeLibrary.register("Away");
    const here = await (await FakeLibrary.register("Here")).connect();
    await bindings.ROUTING.prepare("UPDATE libraries SET seen_at = ?")
      .bind(Date.now() - ABANDONED_MS - 1000)
      .run();
    await worker.scheduled({} as ScheduledController, testEnv());
    assert.equal(await routing.libraryName(away.id), undefined);
    assert.equal(await routing.libraryName(here.id), "Here");
    assert.deepEqual(await routing.abandoned(10), []);
  });
});

describe("linking", () => {
  it("links a person once they confirm and the library agrees", async () => {
    const library = await (await FakeLibrary.register("Maple *Street*")).connect();
    const hash = await sha256("ABCD2345");
    const done = await library.request({ type: "code", id: "1", kind: "patron", hash });
    assert.deepEqual(done, { type: "done", id: "1" });
    const again = await library.request({ type: "code", id: "2", kind: "patron", hash });
    assert.deepEqual(again, { type: "refused", id: "2", reason: "code" });

    const shown = await type("link", { code: "abcd-2345" });
    assert.equal(shown.data?.flags, 64 | 4);
    assert.ok(shown.data?.content?.includes(String.raw`Maple \*Street\*`));
    assert.deepEqual(await routing.librariesOf(ID.user), []);

    const [confirm] = shown.data?.components?.[0]?.components ?? [];
    const press = (): ReturnType<typeof interact> =>
      interact(3, { custom_id: confirm?.custom_id ?? "" });
    // The buttons go away at once, so nobody cancels what is under way.
    const asking = await press();
    assert.equal(asking.data?.content, TEXT.asking);
    assert.deepEqual(asking.data.components, []);
    const ask = await library.answer({ kind: "done" });
    assert.equal(ask.user, ID.user);
    assert.deepEqual(ask.question, { kind: "link", code: hash, name: "A Reader" });
    const edit = await sent();
    assert.equal(
      edit.line,
      `PATCH /webhooks/${ID.application}/interaction-token/messages/@original`,
    );
    assert.equal(edit.authorization, null);
    assert.match(edit.body.content, /is linked to/);
    assert.deepEqual(edit.body["allowed_mentions"], { parse: [] });
    assert.deepEqual(edit.body["components"], []);
    assert.equal((await routing.librariesOf(ID.user))[0]?.id, library.id);
    assert.equal((await press()).data?.content, TEXT.badCode);
  });

  it("links nobody when the library refuses, or answers with something else", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await interact(3, { custom_id: await typeCode(library, "link") });
    await library.answer({ kind: "refused", reason: "expired" });
    assert.equal((await sent()).body.content, TEXT.badCode);
    await interact(3, { custom_id: await typeCode(library, "link") });
    await library.answer({ kind: "books", books: [], more: 0 });
    assert.match((await sent()).body.content, /went wrong/);
    assert.deepEqual(await routing.librariesOf(ID.user), []);
  });

  it("changes nothing on Cancel, or for a code that is wrong or for a server", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await typeCode(library, "link");
    assert.equal((await interact(3, { custom_id: "cancel" })).data?.content, TEXT.cancelled);
    assert.equal((await type("link", { code: "nope" })).data?.content, TEXT.badCode);
    assert.equal((await type("link", { code: "ZZZZ9999" })).data?.content, TEXT.badCode);
    const asServer = await type("pair", { code: "ABCD2345" }, MANAGER);
    assert.equal(asServer.data?.content, TEXT.patronCode);
    const hash = await sha256("SERV2345");
    await library.request({ type: "code", id: "s", kind: "server", hash });
    assert.equal((await type("link", { code: "SERV2345" })).data?.content, TEXT.serverCode);
    // A made-up button cannot turn one kind of code into the other.
    assert.equal((await interact(3, { custom_id: `link:${hash}` })).data?.content, TEXT.badCode);
  });

  it("keeps the code when the library is offline", async () => {
    const library = await (await FakeLibrary.register()).connect();
    const button = await typeCode(library, "link");
    library.close();
    const stub = bindings.LIBRARIES.getByName(library.id);
    await vi.waitFor(async () => assert.equal(await stub.connected(), false));
    assert.equal((await interact(3, { custom_id: button })).data?.content, TEXT.offline);
    await library.connect();
    assert.equal((await interact(3, { custom_id: button })).data?.content, TEXT.asking);
    await library.answer({ kind: "done" });
    assert.match((await sent()).body.content, /is linked to/);
  });

  it("limits how many libraries one person links", async () => {
    const library = await (await FakeLibrary.register()).connect();
    for (let i = 0; i < MAX_LINKS; i++) {
      await routing.addLibrary(`l${String(i)}`, { name: "L", secretHash: "h" });
      await link(routing, ID.user, `l${String(i)}`);
    }
    const button = await typeCode(library, "link");
    const pressed = await interact(3, { custom_id: button });
    assert.equal(pressed.data?.content, TEXT.tooManyLibraries);
  });

  it("links nobody who asked to be forgotten before the library agreed", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await interact(3, { custom_id: await typeCode(library, "link") });
    const ask = await library.next();
    assert.equal(ask["type"], "ask");
    assert.equal((await type("forget")).data?.content, TEXT.forgotten);
    assert.deepEqual(await library.next(), { type: "unlinked", user: ID.user });
    library.send({ type: "answer", nonce: ask["nonce"], answer: { kind: "done" } });
    assert.equal((await sent()).body.content, TEXT.cancelled);
    assert.deepEqual(await library.next(), { type: "unlinked", user: ID.user });
    assert.deepEqual(await routing.librariesOf(ID.user), []);
  });

  it("links by the answer to the newest code only", async () => {
    const library = await (await FakeLibrary.register()).connect();
    const press = async (): Promise<Record<string, unknown>> => {
      await interact(3, { custom_id: await typeCode(library, "link") });
      return library.next();
    };
    const older = await press();
    await type("forget");
    assert.deepEqual(await library.next(), { type: "unlinked", user: ID.user });
    const newer = await press();
    library.send({ type: "answer", nonce: older["nonce"], answer: { kind: "done" } });
    assert.equal((await sent()).body.content, TEXT.replaced);
    const refused = { kind: "refused", reason: "expired" };
    library.send({ type: "answer", nonce: newer["nonce"], answer: refused });
    await sent();
    assert.deepEqual(await routing.librariesOf(ID.user), []);
  });

  it("does not link by an answer past its time, also before the alarm ran", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await interact(3, { custom_id: await typeCode(library, "link") });
    const ask = await library.next();
    await runInDurableObject(bindings.LIBRARIES.getByName(library.id), async (_object, state) => {
      const waiting = await state.storage.list<{ until: number }>({ prefix: "waiting:" });
      for (const [key, one] of waiting) await state.storage.put(key, { ...one, until: 0 });
    });
    library.send({ type: "answer", nonce: ask["nonce"], answer: { kind: "done" } });
    assert.deepEqual(await library.next(), { type: "late", nonce: ask["nonce"] });
    assert.equal((await sent()).body.content, TEXT.silent);
    assert.deepEqual(await routing.librariesOf(ID.user), []);
  });

  it("lists, chooses and ends links, and tells the library", async () => {
    assert.equal((await type("libraries")).data?.content, TEXT.noLink);
    assert.equal((await type("unlink")).data?.content, TEXT.noLink);
    const one = await linked("One");
    await new Promise((done) => setTimeout(done, 2));
    const two = await linked("Two");
    assert.match((await type("libraries")).data?.content ?? "", /1\. One \(default\)\n2\. Two$/);
    assert.match((await type("default", { library: "2" })).data?.content ?? "", /1\. Two \(def/);
    assert.equal((await type("default", { library: "9" })).data?.content, TEXT.whichLibrary);
    assert.match((await type("unlink")).data?.content ?? "", /1\. Two/);
    assert.equal((await type("unlink", { library: "x" })).data?.content, TEXT.whichLibrary);
    assert.match((await type("unlink", { library: "two" })).data?.content ?? "", /1\. One/);
    assert.deepEqual(await two.next(), { type: "unlinked", user: ID.user });
    assert.equal((await type("forget")).data?.content, TEXT.forgotten);
    assert.deepEqual(await one.next(), { type: "unlinked", user: ID.user });
    assert.deepEqual(await routing.librariesOf(ID.user), []);
  });

  it("keeps an unlink for a library that is offline", async () => {
    const library = await FakeLibrary.register();
    await link(routing, ID.user, library.id);
    await type("unlink");
    await library.connect();
    assert.deepEqual(await library.next(), { type: "unlinked", user: ID.user });
    library.close();
  });

  it("keeps a bounded number of notices", async () => {
    const stub = bindings.LIBRARIES.getByName("full");
    for (let i = 0; i <= MAX_NOTICES; i++)
      await stub.tell("full", { type: "unlinked", user: String(i) });
    await runInDurableObject(stub, async (_object, state) => {
      assert.equal((await state.storage.list({ prefix: "notice:" })).size, MAX_NOTICES);
    });
  });

  it("finds a library by name before number", () => {
    const list = [
      { id: "a", name: "2" },
      { id: "b", name: "Same" },
      { id: "c", name: "same" },
    ];
    assert.equal(pickLibrary(list, "2")?.id, "a");
    assert.equal(pickLibrary(list, "3")?.id, "c");
    assert.equal(pickLibrary(list, "same"), undefined);
    assert.equal(pickLibrary(list, "0"), undefined);
  });
});

describe("asking a library", () => {
  it("never sends a private question after the Worker has stopped waiting for the handoff", async () => {
    const library = await linked();
    const stub = bindings.LIBRARIES.getByName(library.id);
    const question = { kind: "search", query: "expired" } as const;
    assert.equal(
      await stub.ask({ application: ID.application, token: "gone", user: ID.user, question }, 0),
      "offline",
    );
    assert.equal(await runDurableObjectAlarm(stub), false);
    await type("book", { private: true, query: "current" });
    const next = await library.answer({ kind: "books", books: [], more: 0 });
    assert.deepEqual(next.question, { kind: "search", query: "current", withAccess: true });
    await sent();
    assert.equal(discord.length, 0);
  });

  it("clears the pending note if the agreement still matches but the socket is gone", async () => {
    const library = await linked();
    const stub = bindings.LIBRARIES.getByName(library.id);
    library.close();
    await vi.waitFor(async () => assert.equal(await stub.connected(), false));
    await type("book", { private: true, query: "private" });
    assert.equal((await sent()).body.content, TEXT.offline);
    assert.equal(await runDurableObjectAlarm(stub), false);
    assert.equal(discord.length, 0);
  });

  it("defers a personal recommendation before looking up the library and fails privately", async () => {
    vi.spyOn(Routing.prototype, "destination").mockRejectedValueOnce(new Error("private details"));
    assert.deepEqual(await interact(3, { custom_id: "personal" }, MEMBER), {
      type: 5,
      data: { flags: EPHEMERAL },
    });
    assert.equal((await sent()).body.content, TEXT.searchUnavailable);
    await interact(3, { custom_id: "personal" }, MEMBER);
    assert.equal((await sent()).body.content, TEXT.noLink);
  });

  it("hides books from an answer arriving after /forget", async () => {
    const library = await linked();
    await type("book", { private: true, query: "private" }, MEMBER);
    const ask = await library.next();
    await type("forget");
    assert.deepEqual(await library.next(), { type: "unlinked", user: ID.user });
    library.send({
      type: "answer",
      nonce: ask["nonce"],
      answer: { kind: "books", books: [{ title: "Secret", authors: [] }], more: 0 },
    });
    assert.equal((await sent()).body.content, TEXT.linkChanged);
    assert.equal(discord.length, 0);
  });

  it("rejects a handoff selected before an unlink and relink in the same millisecond", async () => {
    const instant = Date.now();
    routing = new Routing(bindings.ROUTING, () => instant);
    const library = await linked();
    const original = await routing.destination(ID.user);
    assert.ok(original && original !== "pending");
    vi.spyOn(Routing.prototype, "destination").mockImplementationOnce(async () => {
      await routing.unlink(ID.user, library.id);
      await link(routing, ID.user, library.id);
      return original;
    });
    const first = await type("book", { private: true, query: "before relink" }, MEMBER);
    assert.deepEqual(first, { type: 5, data: { flags: EPHEMERAL } });
    assert.equal((await sent()).body.content, TEXT.linkChanged);
    assert.equal(await runDurableObjectAlarm(bindings.LIBRARIES.getByName(library.id)), false);
    // Only the new request reached the library, without the routing UUID.
    await type("book", { private: true, query: "after relink" }, MEMBER);
    const ask = await library.next();
    assert.deepEqual(ask["question"], { kind: "search", query: "after relink", withAccess: true });
    assert.ok(!("agreement" in ask));
    library.send({
      type: "answer",
      nonce: ask["nonce"],
      answer: { kind: "books", books: [], more: 0 },
    });
    assert.match((await sent()).body.content, /Nothing in/);
    assert.equal(discord.length, 0);
  });

  it("refuses private results on a replaced agreement and unversioned in-flight notes", async () => {
    const instant = Date.now();
    routing = new Routing(bindings.ROUTING, () => instant);
    const library = await linked();
    const stub = bindings.LIBRARIES.getByName(library.id);
    for (const action of ["replace", "upgrade"] as const) {
      await interact(3, { custom_id: "personal" }, MEMBER);
      if (action === "replace") {
        await routing.unlink(ID.user, library.id);
        await link(routing, ID.user, library.id);
      } else {
        await runInDurableObject(stub, async (_object, state) => {
          const notes = await state.storage.list<{ agreement: string }>({ prefix: "waiting:" });
          assert.equal(notes.size, 1);
          for (const [key, { agreement, ...old }] of notes) {
            assert.ok(agreement);
            await state.storage.put(key, old);
          }
        });
      }
      await library.answer({ kind: "books", books: [{ title: "Secret", authors: [] }], more: 0 });
      assert.equal((await sent()).body.content, TEXT.linkChanged);
      assert.equal(await runDurableObjectAlarm(stub), false);
    }
    assert.equal(discord.length, 0);
  });

  it("settles claimed private notes if checking or dropping a link fails", async () => {
    const library = await linked();
    const failed = refusedMessage("failed").content;
    const stub = bindings.LIBRARIES.getByName(library.id);
    await type("book", { private: true, query: "private" });
    vi.spyOn(Routing.prototype, "linkedName").mockRejectedValueOnce(new Error("secret"));
    await library.answer({ kind: "books", books: [{ title: "Private", authors: [] }], more: 0 });
    assert.equal((await sent()).body.content, failed);
    await type("recommend", { private: true });
    vi.spyOn(Routing.prototype, "dropLink").mockRejectedValueOnce(new Error("secret"));
    await library.answer({ kind: "refused", reason: "not_linked" });
    assert.equal((await sent()).body.content, failed);
    assert.equal(await runDurableObjectAlarm(stub), false);
    assert.equal(discord.length, 0);
  });

  it("releases the price slot without sending a question after a stalled link check", async () => {
    const library = await linked();
    const stub = bindings.LIBRARIES.getByName(library.id);
    const destination = await routing.destination(ID.user);
    assert.ok(destination && destination !== "pending");
    const question = (title: string) => ({ kind: "suits", book: { title } }) as const;
    let finish!: (name: string) => void;
    const delayed = vi.spyOn(Routing.prototype, "linkedName").mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const expired = stub.exchange(ID.user, question("Expired"), 50, destination.agreement);
    try {
      await vi.waitFor(() => assert.equal(delayed.mock.calls.length, 1));
      assert.equal(await inTime<Exchange>(expired, 1000), "silent");
    } finally {
      finish("Home");
    }
    const current = stub.exchange(ID.user, question("Current"), 2000, destination.agreement);
    const ask = await library.answer({ kind: "suits", held: false });
    assert.deepEqual(ask.question, question("Current"));
    assert.deepEqual(await current, { kind: "suits", held: false });
    assert.equal(discord.length, 0);
  });

  it("discards a late link check without replacing the timeout or losing the next alarm", async () => {
    const library = await linked();
    const stub = bindings.LIBRARIES.getByName(library.id);
    await type("book", { private: true, query: "one" });
    await type("book", { private: true, query: "two" });
    let finish!: (name: string) => void;
    vi.spyOn(Routing.prototype, "linkedName").mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    await library.answer({ kind: "books", books: [{ title: "Private", authors: [] }], more: 0 });
    await vi.waitFor(() => assert.equal(discord.length, 1), { timeout: 6000 });
    assert.equal((await sent()).body.content, refusedMessage("failed").content);
    finish("Secret");
    await runInDurableObject(stub, async (_object, state) => {
      const waiting = await state.storage.list<{ until: number }>({ prefix: "waiting:" });
      assert.equal(waiting.size, 1);
      for (const [key, one] of waiting) await state.storage.put(key, { ...one, until: 0 });
    });
    assert.equal(await runDurableObjectAlarm(stub), true);
    assert.equal((await sent()).body.content, TEXT.silent);
    assert.equal(discord.length, 0);
  });

  it("keeps its answers in a direct message with the bot, and nowhere else", async () => {
    await linked();
    const flags = async (from: { direct?: boolean; permissions?: string }) => [
      (await type("book", { private: true, query: "dune" }, from)).data?.flags,
      (await type("libraries", {}, from)).data?.flags,
    ];
    assert.deepEqual(await flags({ direct: true }), [0, 4]);
    assert.deepEqual(await flags({ direct: false }), [64, 64 | 4]);
    assert.deepEqual(await flags({ permissions: "0" }), [64, 64 | 4]);
  });

  it("shows only the strongest library result with escaped mentions", async () => {
    const library = await linked();
    const first = await type("book", { private: true, query: "dune" });
    assert.deepEqual(first, { type: 5, data: { flags: 64 } });
    const books = [{ title: "Dune @everyone", authors: ["Frank Herbert"] }];
    const ask = await library.answer({ kind: "books", books, more: 3 });
    assert.deepEqual(ask.question, { kind: "search", query: "dune", withAccess: true });
    const wire = JSON.stringify((await sent()).body);
    assert.match(wire, /Dune .*everyone/);
    assert.match(wire, /Frank Herbert/);
    assert.match(wire, /Maple Street/);
    assert.doesNotMatch(wire, /and 3 more/);
    await type("recommend", { private: true });
    await library.answer({ kind: "books", books: [], more: 0 });
    assert.match((await sent()).body.content, /no recommendations/);
  });

  it("never stores what was searched for", async () => {
    const library = await linked();
    await type("book", { private: true, query: "a private wish" });
    const ask = await library.next();
    assert.deepEqual(ask["question"], {
      kind: "search",
      query: "a private wish",
      withAccess: true,
    });
    await runInDurableObject(bindings.LIBRARIES.getByName(library.id), async (_object, state) => {
      const kept = JSON.stringify([...(await state.storage.list())]);
      assert.match(kept, /"kind":"search"/);
      assert.doesNotMatch(kept, /private wish/);
    });
  });

  it("tries again when the answer comes before Discord has the note", async () => {
    const library = await linked();
    let tries = 0;
    discord = fakeDiscord(() => {
      tries += 1;
      return new Response('{"code":10008}', { status: tries < 3 ? 404 : 200 });
    });
    await type("recommend", { private: true });
    await library.answer({ kind: "books", books: [], more: 0 });
    await vi.waitFor(() => assert.equal(tries, 3), { timeout: 5000 });
    assert.equal(new Set(discord.map((one) => one.body.content)).size, 1);
  });

  it("drops a link the library no longer has", async () => {
    const library = await linked();
    await type("recommend", { private: true });
    await library.answer({ kind: "refused", reason: "not_linked" });
    assert.equal((await sent()).body.content, TEXT.noLink);
    assert.deepEqual(await routing.librariesOf(ID.user), []);
  });

  it("asks the library paired with the server, if the person linked it", async () => {
    await linked("One");
    await new Promise((done) => setTimeout(done, 2));
    const two = await linked("Two");
    await pair(routing, ID.guild, two.id, ID.channel);
    await interact(3, { custom_id: "personal" }, MEMBER);
    await two.answer({ kind: "refused", reason: "not_allowed" });
    assert.match((await sent()).body.content, /may not do this/);
  });

  it("says when the library is offline, busy or silent", async () => {
    const library = await linked();
    const stub = bindings.LIBRARIES.getByName(library.id);
    await type("recommend", { private: true });
    const ask = await library.next();
    // Not yet: the alarm only gives up on what has run out.
    assert.equal(await runDurableObjectAlarm(stub), true);
    assert.equal(discord.length, 0);
    await runInDurableObject(stub, async (_object, state) => {
      for (const [key, one] of await state.storage.list<{ until: number }>({ prefix: "waiting:" }))
        await state.storage.put(key, { ...one, until: 0 });
    });
    assert.equal(await runDurableObjectAlarm(stub), true);
    assert.equal((await sent()).body.content, TEXT.silent);
    library.send({ type: "answer", nonce: ask["nonce"], answer: { kind: "done" } });
    assert.deepEqual(await library.next(), { type: "late", nonce: ask["nonce"] });

    for (let i = 0; i < MAX_WAITING; i++) await type("recommend", { private: true });
    await type("recommend", { private: true });
    assert.equal((await sent()).body.content, TEXT.busy);
    await runInDurableObject(stub, (_object, state) => state.storage.deleteAll());

    library.close();
    await vi.waitFor(async () => assert.equal(await stub.connected(), false));
    await type("recommend", { private: true });
    assert.equal((await sent()).body.content, TEXT.offline);
  });

  it("answers the heartbeat, a message it cannot read, and too many of them", async () => {
    const library = await linked();
    assert.deepEqual(await library.request(PING), { type: "pong" });
    assert.deepEqual(await library.request("{"), { type: "unreadable" });
    library.send(new ArrayBuffer(4));
    assert.deepEqual(await library.next(), { type: "unreadable" });
    library.send({ type: "hello", name: "Renamed" });
    await vi.waitFor(async () => assert.equal(await routing.libraryName(library.id), "Renamed"));
    // The limit is 300 a clock minute. If a new minute starts during the burst,
    // one of the two still gets more than that.
    for (let i = 0; i < 602; i++) library.send("x");
    await vi.waitFor(() => assert.equal(library.closed?.reason, "too many messages"), {
      timeout: 10_000,
    });
  });

  it("closes the oldest sockets of a library that opens many", async () => {
    const library = await FakeLibrary.register();
    const [, secret = ""] = library.authorization.split(".");
    const nodes: FakeLibrary[] = [];
    for (let i = 0; i <= MAX_SOCKETS; i++)
      nodes.push(await new FakeLibrary(library.id, secret).connect());
    await vi.waitFor(() => assert.equal(nodes[0]?.closed?.reason, "too many connections"), {
      timeout: 10_000,
    });
    assert.equal(nodes[1]?.closed, undefined);
    // The newest one is asked.
    await link(routing, ID.user, library.id);
    await type("recommend", { private: true });
    await nodes.at(-1)?.answer({ kind: "books", books: [], more: 0 });
    await sent();
  });
});

describe("a paired server", () => {
  /** A post of one book. */
  const ADDED = {
    type: "added",
    id: "p1",
    guild: ID.guild,
    books: [
      {
        title: "Dune",
        authors: ["Frank Herbert"],
        narrators: ["Scott Brick"],
        minutes: 1262,
        cover: "https://m.media-amazon.com/images/I/dune.jpg",
      },
    ],
    more: 2,
  };

  it("honors Discord's pairing permissions while still requiring the server install and library code", async () => {
    const library = await (await FakeLibrary.register()).connect();
    // View Channel, Send Messages and Embed Links suffice without Attach Files.
    const minimum = { ...MEMBER, bot: "19456" };
    const button = await typeCode(library, "pair", minimum);
    for (const outside of [{}, { ...MANAGER, personal: true }]) {
      assert.equal((await type("pair", { code: "x" }, outside)).data?.content, TEXT.serverOnly);
      const denied = await interact(3, { custom_id: button }, outside);
      assert.equal(denied.data?.content, TEXT.serverOnly);
    }
    // Cards would be left out of the posts without a word.
    const mute = { ...MEMBER, bot: "3072" };
    assert.equal((await type("pair", { code: "x" }, mute)).data?.content, TEXT.cannotPost);
    const muted = await interact(3, { custom_id: button }, mute);
    assert.equal(muted.data?.content, TEXT.cannotPost);
    assert.equal((await interact(3, { custom_id: button }, minimum)).data?.content, TEXT.asking);
    const { question } = await library.answer({ kind: "done" });
    assert.equal(question.kind === "pair" && question.guild, ID.guild);
    assert.match((await sent()).body.content, /is paired with/);
    assert.equal((await routing.pairing(ID.guild))?.channel, ID.channel);

    // The same button again, and another library's code.
    const reused = await interact(3, { custom_id: button }, MANAGER);
    assert.equal(reused.data?.content, TEXT.badCode);
    const other = await (await FakeLibrary.register("Other")).connect();
    const theirs = await typeCode(other, "pair", MANAGER);
    const taken = await interact(3, { custom_id: theirs }, MANAGER);
    assert.equal(taken.data?.content, TEXT.alreadyPaired);

    for (const outside of [{}, { ...MANAGER, personal: true }])
      assert.equal((await type("unpair", {}, outside)).data?.content, TEXT.serverOnly);
    assert.equal((await type("unpair", {}, MEMBER)).data?.content, TEXT.unpaired);
    assert.deepEqual(await library.next(), { type: "unpaired", guild: ID.guild });
    assert.equal((await type("unpair", {}, MANAGER)).data?.content, TEXT.notPaired);
  });

  it("posts for a library in no more servers than it can post to in a minute", async () => {
    const library = await (await FakeLibrary.register()).connect();
    for (let n = 0; n < MAX_SERVERS; n++) await pair(routing, `g${String(n)}`, library.id, "c");
    const button = await typeCode(library, "pair", MANAGER);
    const refused = await interact(3, { custom_id: button }, MANAGER);
    assert.equal(refused.data?.content, TEXT.tooManyServers);
    // The code still works once there is room.
    await routing.unpair("g0", library.id);
    assert.equal((await interact(3, { custom_id: button }, MANAGER)).data?.content, TEXT.asking);
  });

  it("stays unpaired when that was asked before the library agreed", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await pair(routing, ID.guild, library.id, "old");
    const press = async (): Promise<string> => {
      await interact(3, { custom_id: await typeCode(library, "pair", MANAGER) }, MANAGER);
      return String((await library.next())["nonce"]);
    };
    const agree = async (nonce: string): Promise<string> => {
      library.send({ type: "answer", nonce, answer: { kind: "done" } });
      return (await sent()).body.content;
    };
    const unpaired = { type: "unpaired", guild: ID.guild };
    const move = await press();
    assert.equal((await type("unpair", {}, MANAGER)).data?.content, TEXT.unpaired);
    assert.deepEqual(await library.next(), unpaired);
    assert.equal(await agree(move), TEXT.cancelled);
    assert.deepEqual(await library.next(), unpaired);
    // The same with nothing paired yet.
    const first = await press();
    assert.equal((await type("unpair", {}, MANAGER)).data?.content, TEXT.unpaired);
    assert.equal(await agree(first), TEXT.cancelled);
    assert.deepEqual(await library.next(), unpaired);
    assert.equal(await routing.pairing(ID.guild), undefined);
    // Of two requests for the same library, the newer one counts, and the
    // library is not told that the older one ended.
    const [one, two] = [await press(), await press()];
    assert.equal(await agree(one), TEXT.replaced);
    assert.match(await agree(two), /is paired with/);
  });

  it("stays with the first of two libraries that race for it", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await routing.addLibrary("first", { name: "First", secretHash: "h" });
    await interact(3, { custom_id: await typeCode(library, "pair", MANAGER) }, MANAGER);
    await pair(routing, ID.guild, "first", "c");
    await library.answer({ kind: "done" });
    assert.equal((await sent()).body.content, TEXT.alreadyPaired);
    assert.deepEqual(await library.next(), { type: "unpaired", guild: ID.guild });
    await interact(3, { custom_id: await typeCode(library, "link") });
    await library.answer({ kind: "refused", reason: "failed" });
    assert.match((await sent()).body.content, /went wrong/);
  });

  it("gets new books from its own library only", async () => {
    const library = await (await FakeLibrary.register()).connect();
    const refused = { type: "refused", id: "p1", reason: "not_paired" };
    assert.deepEqual(await library.request(ADDED), refused);
    await pair(routing, ID.guild, library.id, ID.channel);
    assert.deepEqual(await library.request(ADDED), { type: "done", id: "p1" });
    const post = await sent();
    assert.equal(post.line, `POST /channels/${ID.channel}/messages`);
    assert.equal(post.authorization, "Bot test-bot-token");
    assert.equal(post.body.content, "New in **Maple Street**, and 2 more");
    assert.deepEqual(post.body["embeds"], [
      {
        title: "Dune",
        description: "by Frank Herbert · read by Scott Brick\n21 h 2 min",
        color: 0xb4_53_09,
        thumbnail: { url: "https://m.media-amazon.com/images/I/dune.jpg" },
      },
    ]);
    assert.equal(post.body["enforce_nonce"], true);
    assert.equal(String(post.body["nonce"]).length, 25);
    const other = await (await FakeLibrary.register("Other")).connect();
    assert.deepEqual(await other.request(ADDED), refused);

    assert.deepEqual(await library.request({ type: "unpair", id: "u", guild: ID.guild }), {
      type: "done",
      id: "u",
    });
    assert.deepEqual(await library.request({ type: "unpair", id: "u", guild: ID.guild }), {
      type: "refused",
      id: "u",
      reason: "not_paired",
    });
    await link(routing, ID.user, library.id);
    await library.request({ type: "unlink", id: "k", user: ID.user });
    assert.deepEqual(await routing.librariesOf(ID.user), []);
  });

  it("limits how often one library posts", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await pair(routing, ID.guild, library.id, ID.channel);
    const ends = new Set<unknown>();
    // More than 10 in one clock minute, also when a new minute starts meanwhile.
    for (let i = 0; i < 22; i++)
      ends.add((await library.request({ ...ADDED, id: `n${String(i)}` }))["reason"]);
    assert.deepEqual(ends, new Set([undefined, "later"]));
  });

  it("posts once, however often and however late the library sends it", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await pair(routing, ID.guild, library.id, ID.channel);
    for (let i = 0; i < 15; i++)
      assert.deepEqual(await library.request(ADDED), { type: "done", id: "p1" });
    assert.equal(discord.length, 1);
    await library.request({ ...ADDED, id: "p2" });
    // What stops a repeat outlives the pairing, so it names no server.
    await runInDurableObject(bindings.LIBRARIES.getByName(library.id), async (_object, state) => {
      const kept = JSON.stringify([...(await state.storage.list())]);
      assert.match(kept, /"posted"/);
      assert.ok(!kept.includes(ADDED.guild));
    });
    assert.equal(discord.length, 2);
  });

  it("remembers every post of a round, although they are on their way together", async () => {
    const library = await (await FakeLibrary.register()).connect();
    const guilds = [ID.guild, "300000000000000002", "300000000000000003"];
    for (const guild of guilds) await pair(routing, guild, library.id, ID.channel);
    let answer = (): void => undefined;
    const answered = new Promise<void>((done) => {
      answer = done;
    });
    discord = fakeDiscord(() => answered.then(() => new Response("{}")));
    for (const guild of guilds) library.send({ ...ADDED, guild, id: `r${guild}` });
    await vi.waitFor(() => assert.equal(discord.length, guilds.length));
    answer();
    for (const _ of guilds) assert.equal((await library.next())["type"], "done");
    for (const guild of guilds) await library.request({ ...ADDED, guild, id: `r${guild}` });
    assert.equal(discord.length, guilds.length);
  });

  it("stops trying a channel that refuses it, and unpairs one that is gone", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await pair(routing, ID.guild, library.id, ID.channel);
    const reason = async (): Promise<unknown> => (await library.request(ADDED))["reason"];
    discord = fakeDiscord(() => new Response("{}", { status: 429 }));
    assert.equal(await reason(), "later");
    discord = fakeDiscord(() => new Response('{"code":50001}', { status: 403 }));
    assert.equal(await reason(), "forbidden");
    assert.equal(await reason(), "forbidden");
    assert.equal(discord.length, 1);
    await pair(routing, ID.guild, library.id, ID.channel);
    discord = fakeDiscord(() => new Response('{"code":10003}', { status: 404 }));
    assert.equal(await reason(), "not_paired");
    assert.equal(await routing.pairing(ID.guild), undefined);
  });
});
