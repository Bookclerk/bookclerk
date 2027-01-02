// Setting the Discord application up (scripts/setup.ts), against a stand-in
// for Discord's API.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { COMMANDS } from "./commands.ts";
import {
  main,
  apply,
  BIO,
  installBanner,
  check,
  describe as describeApp,
  type FetchFn,
  readCredentials,
  run,
} from "./scripts/setup.ts";

/** The application's values, as the environment holds them. */
const ENV = {
  DISCORD_BOT_ID: "123456789012345678",
  DISCORD_BOT_KEY: "ab".repeat(32),
  DISCORD_BOT_TOKEN: "test-token.".repeat(6),
};

/** A request the stand-in took. */
interface Sent {
  /** HTTP method. */
  readonly method: string;
  /** Address. */
  readonly url: string;
  /** The Authorization header. */
  readonly authorization: string | null;
  /** Parsed body, if there was one. */
  readonly body: unknown;
}

/**
 * A stand-in for Discord that knows one application.
 *
 * @param refuse - Method answered with 400, if any.
 * @param key - The application's public key.
 * @returns The fetch function and what it was sent.
 */
function discord(
  refuse?: string,
  key = ENV.DISCORD_BOT_KEY,
): { /** Sends. */ fetchFn: FetchFn; /** What came. */ sent: Sent[] } {
  const sent: Sent[] = [];
  const fetchFn: FetchFn = async (url, init) => {
    const method = init.method ?? "GET";
    const body: unknown = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    sent.push({ method, url, authorization: new Headers(init.headers).get("Authorization"), body });
    if (method === refuse) return new Response("secret detail", { status: 400 });
    if (url.endsWith("/users/@me"))
      return Response.json({ id: ENV.DISCORD_BOT_ID, bot: true, banner: "a".repeat(32) });
    return Response.json({ id: ENV.DISCORD_BOT_ID, verify_key: key });
  };
  return { fetchFn, sent };
}

describe("setup", () => {
  it("names a missing or malformed value without showing it", () => {
    assert.deepEqual(readCredentials(ENV), {
      id: ENV.DISCORD_BOT_ID,
      key: ENV.DISCORD_BOT_KEY,
      token: ENV.DISCORD_BOT_TOKEN,
    });
    for (const name of Object.keys(ENV)) {
      assert.throws(() => readCredentials({ ...ENV, [name]: "" }), {
        message: `${name} is not set`,
      });
      for (const bad of ["wrong value", `${ENV[name as keyof typeof ENV]}\n`])
        assert.throws(() => readCredentials({ ...ENV, [name]: bad }), {
          message: `${name} does not look like one`,
        });
    }
  });

  it("checks that the values are one application's and changes nothing", async () => {
    const { fetchFn, sent } = discord();
    await run(["check"], ENV, fetchFn);
    assert.deepEqual(
      sent.map(({ method, url }) => `${method} ${url}`),
      ["GET https://discord.com/api/v10/applications/@me"],
    );
    assert.equal(sent[0]?.authorization, `Bot ${ENV.DISCORD_BOT_TOKEN}`);
    const other = readCredentials({ ...ENV, DISCORD_BOT_ID: "999999999999999999" });
    await assert.rejects(check(other, fetchFn), /DISCORD_BOT_ID is not/);
    const wrongKey = discord(undefined, "cd".repeat(32));
    await assert.rejects(check(readCredentials(ENV), wrongKey.fetchFn), /DISCORD_BOT_KEY is not/);
    await assert.rejects(
      check(readCredentials(ENV), async () => new Response("{}")),
      /names no application/,
    );
  });

  it("registers the commands, then hands Discord the address", async () => {
    const { fetchFn, sent } = discord();
    await run(["apply", "https://discord.example.org"], ENV, fetchFn);
    assert.deepEqual(
      sent.map(({ method }) => method),
      ["GET", "PATCH", "PUT", "PATCH", "GET"],
    );
    assert.deepEqual(sent[1]?.body, {
      description: BIO,
      integration_types_config: {
        "0": {
          oauth2_install_params: {
            scopes: ["applications.commands", "bot"],
            // Include Attach Files for catalog covers on server installs only.
            permissions: "562949953539072",
          },
        },
        "1": { oauth2_install_params: { scopes: ["applications.commands"], permissions: "0" } },
      },
    });
    assert.equal(
      sent[2]?.url,
      `https://discord.com/api/v10/applications/${ENV.DISCORD_BOT_ID}/commands`,
    );
    assert.deepEqual(sent[2]?.body, JSON.parse(JSON.stringify(COMMANDS)));
    // Discord calls the address before it accepts it, so it goes last.
    assert.deepEqual(sent[3]?.body, {
      interactions_endpoint_url: "https://discord.example.org/v1/interactions",
    });
  });

  it("sets only a missing banner once and verifies the returned bot and hash", async () => {
    const credentials = readCredentials(ENV);
    const data = "data:image/png;base64,iVBORw0KGgo=";
    let banner: string | null = null;
    const sent: string[] = [];
    const reply: FetchFn = async (url, init) => {
      assert.equal(url, "https://discord.com/api/v10/users/@me");
      assert.equal(init.redirect, "manual");
      assert.equal(new Headers(init.headers).get("Authorization"), "Bot " + credentials.token);
      sent.push(init.method!);
      if (init.method === "PATCH") {
        assert.deepEqual(JSON.parse(String(init.body)), { banner: data });
        banner = "d".repeat(32);
      }
      return Response.json({ id: credentials.id, bot: true, banner });
    };
    assert.equal(await installBanner(credentials, reply, async () => data), true);
    assert.equal(await installBanner(credentials, reply), false);
    assert.deepEqual(sent, ["GET", "PATCH", "GET"]);
  });

  it("never changes a different identity or logs a profile reply", async () => {
    const c = readCredentials(ENV);
    for (const body of [
      { id: c.id, bot: true },
      { id: "2".repeat(18), bot: true, banner: null },
      { id: c.id, bot: false, banner: null },
    ]) {
      const methods: string[] = [];
      await assert.rejects(
        installBanner(c, async (_url, init) => {
          methods.push(init.method!);
          return Response.json(body);
        }),
        /did not confirm/,
      );
      assert.deepEqual(methods, ["GET"]);
    }
    await assert.rejects(
      installBanner(
        c,
        async () => Response.json({ id: c.id, bot: true, banner: null }),
        async () => "sample",
      ),
      /did not confirm the new banner/,
    );
  });

  it("adds the website to a description and keeps its words", () => {
    const after = (description: unknown) => describeApp(JSON.stringify({ description }));
    assert.equal(after("Our bot. "), "Our bot.\n\nhttps://bookclerk.app");
    assert.equal(after(null), BIO);
    assert.equal(
      after(
        "Search your Bookclerk library, get recommendations and hear about new books in Discord.\n\nhttps://bookclerk.app/",
      ),
      BIO,
    );
    assert.equal(after(BIO), undefined);
    assert.ok(BIO.length <= 400 && BIO.split("\n")[0]!.length <= 80);
    for (const cmd of ["/book", "/podcasts", "/series", "/recommend", "/help"])
      assert.ok(BIO.includes(cmd));
    assert.equal(after("See https://bookclerk.app/docs"), undefined);
    assert.equal(after("See https://bookclerk.app."), undefined);
    // Another site that only starts like it.
    assert.match(after("See https://bookclerk.app.example") ?? "", /\n\nhttps:\/\/bookclerk\.app$/);
    assert.equal(after("x".repeat(390)), undefined);
  });

  it("stops at the first refusal and repeats nothing Discord said", async () => {
    const { fetchFn, sent } = discord("PUT");
    await assert.rejects(apply(readCredentials(ENV), "https://discord.example.org", fetchFn), {
      message: "PUT the slash commands: Discord answered 400",
    });
    assert.equal(sent.length, 3);
    const offline: FetchFn = async () => {
      throw new Error(ENV.DISCORD_BOT_TOKEN);
    };
    const broken: FetchFn = async () =>
      new Response(
        new ReadableStream({ pull: (stream) => stream.error(new Error(ENV.DISCORD_BOT_TOKEN)) }),
      );
    for (const fails of [offline, broken])
      await assert.rejects(check(readCredentials(ENV), fails), {
        message: "GET the application: Discord could not be reached",
      });
  });

  it("takes only its two commands and an https origin", async () => {
    const { fetchFn, sent } = discord();
    for (const args of [[], ["check", "more"], ["apply"], ["remove"]])
      await assert.rejects(run(args, ENV, fetchFn), /usage/);
    for (const origin of [
      "http://discord.example.org",
      "https://discord.example.org/",
      "https://discord.example.org\n",
      "https://user@discord.example.org",
    ])
      await assert.rejects(run(["apply", origin], ENV, fetchFn), /not an https origin/);
    assert.equal(sent.length, 0);
  });

  it("prints the outcome and tells it by the exit code", async () => {
    const log: unknown[] = [];
    const errors: unknown[] = [];
    const output = {
      log: (text: unknown) => log.push(text),
      error: (text: unknown) => errors.push(text),
    };
    assert.equal(await main(["check"], ENV, discord().fetchFn, output), 0);
    assert.deepEqual(log, ["The Discord id, public key and token belong together"]);
    assert.deepEqual(errors, []);
    assert.equal(await main(["check"], ENV, discord("GET").fetchFn, output), 1);
    assert.deepEqual(errors, ["GET the application: Discord answered 400"]);
    assert.equal(log.length, 1);
  });
});
