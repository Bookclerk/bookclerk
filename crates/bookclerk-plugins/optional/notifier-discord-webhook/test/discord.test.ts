/** Unit tests for the Discord delivery rules. */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { NotificationMessage } from "@bookclerk/plugin-sdk/workerd";
import {
  DiscordFailure,
  MAX_RETRY_AFTER_MS,
  embedLink,
  parseWebhookUrl,
  plain,
  readReply,
  webhookBody,
} from "../src/discord.ts";
import { VERSION } from "../src/version.ts";

/** A link of the right shape that no webhook has. */
const LINK = "https://discord.com/api/webhooks/100000000000000001/not-a-real-webhook-token";

/** The URL `LINK` is posted to. */
const POST_URL =
  "https://discord.com/api/v10/webhooks/100000000000000001/not-a-real-webhook-token?wait=true";

/**
 * A rendered message.
 *
 * @param over - Fields to replace.
 * @returns The message.
 */
function message(over: Partial<NotificationMessage> = {}): NotificationMessage {
  return {
    notificationId: "n-1",
    notificationType: "job_failed",
    severity: "warning",
    title: "A job failed",
    text: "Open Activity to see why.",
    fields: [],
    alertAction: "none",
    sensitive: false,
    ...over,
  };
}

/**
 * The failure a call ends in.
 *
 * @param run - The call.
 * @returns The failure.
 */
function failure(run: () => unknown): DiscordFailure {
  try {
    run();
  } catch (err) {
    if (err instanceof DiscordFailure) return err;
    throw err;
  }
  throw new Error("the call succeeded");
}

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  assert.equal(/^version = "(.+)"$/m.exec(manifest)?.[1], VERSION);
});

test("every host Discord copies links with posts to discord.com", () => {
  for (const host of ["discord.com", "ptb.discord.com", "canary.discord.com", "discordapp.com"]) {
    assert.equal(parseWebhookUrl(LINK.replace("discord.com", host)), POST_URL);
  }
  assert.equal(parseWebhookUrl(` ${LINK.replace("/api/", "/api/v9/")}/ `), POST_URL);
  assert.equal(
    parseWebhookUrl(`${LINK}?thread_id=100000000000000002`),
    `${POST_URL}&thread_id=100000000000000002`,
  );
});

test("other links are refused without quoting them", () => {
  for (const link of [
    undefined,
    " ",
    LINK.replace("https", "http"),
    LINK.replace("discord.com", "discord.com.example.net"),
    LINK.replace("discord.com", "discord.com:8443"),
    LINK.replace("discord.com", "discord.com@example.net"),
    `${LINK}/slack`,
    `${LINK}?wait=false`,
    `${LINK}?thread_id=x`,
    `${LINK}#x`,
    LINK.replace(/\/[^/]+$/, ""),
    `${LINK}${"x".repeat(600)}`,
  ]) {
    const err = failure(() => parseWebhookUrl(link));
    assert.equal(err.code, "invalid_params");
    assert.doesNotMatch(err.message, /not-a-real|1000000/);
  }
});

test("outside text cannot format, link or mention", () => {
  assert.equal(
    plain("@everyone [a](https://b.c)", 256, false),
    "\\@everyone \\[a\\]\\(https\\:\\/\\/b\\.c\\)",
  );
  assert.equal(plain("a\r\nb\u2028c", 256, true), "a\nb\nc");
  assert.equal(plain("a\r\n\u202e b", 256, false), "a b");
  assert.equal(plain("a\ud800b", 256, false), "a b");
});

test("a cut splits neither an escape nor a character", () => {
  assert.equal(plain("ab__", 6, false), "ab\\_\\_");
  assert.equal(plain("ab__", 5, false), "ab\\_…");
  assert.equal(plain("ab__", 4, false), "ab…");
  assert.equal(plain("a𝒳𝒳", 4, false), "a𝒳…");
  assert.equal(plain("ab cd", 4, false), "ab…");
});

test("a message is one embed that pings nobody", () => {
  assert.deepEqual(
    webhookBody(
      message({
        link: "https://books.example.net/activity",
        fields: [
          { name: "Store", value: "Libro.fm" },
          { name: "", value: "dropped" },
          { name: "Long", value: "x".repeat(41) },
        ],
      }),
    ),
    {
      embeds: [
        {
          title: "A job failed",
          url: "https://books.example.net/activity",
          description: "Open Activity to see why\\.",
          color: 0xe0a100,
          fields: [
            { name: "Store", value: "Libro\\.fm", inline: true },
            { name: "Long", value: "x".repeat(41), inline: false },
          ],
        },
      ],
      allowed_mentions: { parse: [] },
    },
  );
});

test("a resolved alert says so, and empty text is left out", () => {
  const [embed] = webhookBody(message({ alertAction: "resolve", text: " " })).embeds;
  assert.equal(embed.title, "Resolved\\: A job failed");
  assert.equal(embed.color, 0x2e9e5b);
  assert.equal("description" in embed, false);
  assert.equal(webhookBody(message({ title: "\n" })).embeds[0].title, "Bookclerk");
});

test("fields past Discord's total are left out", () => {
  const fields = Array.from({ length: 25 }, () => ({ name: "n", value: "v".repeat(1000) }));
  assert.equal(webhookBody(message({ fields })).embeds[0].fields.length, 5);
});

test("a sensitive message is refused", () => {
  const err = failure(() => webhookBody(message({ sensitive: true })));
  assert.equal(err.code, "invalid_params");
});

test("a link Discord might refuse is left out", () => {
  assert.equal(embedLink("http://192.168.1.5:8787/activity"), "http://192.168.1.5:8787/activity");
  assert.equal(embedLink("http://nas:8787/activity"), undefined);
  assert.equal(embedLink("bookclerk://localhost/activity"), undefined);
  assert.equal(embedLink("not a link"), undefined);
  assert.equal(embedLink(`https://a.example/${"x".repeat(2048)}`), undefined);
  assert.equal(embedLink(`https://a.example/${"é".repeat(1000)}`), undefined);
  assert.equal(embedLink(undefined), undefined);
});

test("each answer maps to its outcome", () => {
  const read = (status: number, body = "", retryAfter: string | null = null) =>
    readReply({ status, body, retryAfter });
  assert.deepEqual(read(200, '{"id":"100000000000000009","channel_id":"200000000000000001"}'), {
    state: "delivered",
    providerId: "100000000000000009",
    place: "discord:channel:200000000000000001",
  });
  assert.deepEqual(read(200, '{"id":"100000000000000009","channel_id":"general"}'), {
    state: "delivered",
    providerId: "100000000000000009",
  });
  assert.deepEqual(read(204), { state: "delivered" });
  assert.deepEqual(read(200, "[]"), { state: "delivered" });
  for (const [status, code] of [
    [301, "invalid_params"],
    [400, "invalid_params"],
    [401, "forbidden"],
    [403, "forbidden"],
    [404, "not_found"],
    [408, "unavailable"],
    [503, "unavailable"],
  ] as const) {
    assert.equal(failure(() => read(status)).code, code);
  }
  assert.match(failure(() => read(400, '{"code":50035}')).message, /400, code 50035/);
  const wait = (body: string, header: string | null) =>
    failure(() => read(429, body, header)).retryAfterMs;
  assert.equal(wait('{"retry_after":64.57}', "65"), 65_000);
  assert.equal(wait('{"retry_after":0.3}', null), 300);
  assert.equal(wait("", "soon"), undefined);
  assert.equal(wait('{"retry_after":1e300}', null), MAX_RETRY_AFTER_MS);
});
