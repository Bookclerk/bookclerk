import assert from "node:assert/strict";
import { describe, it } from "vitest";
import {
  ALERT_TIMEOUT_MS,
  alertBody,
  alertsPerHour,
  countryLabel,
  DEFAULT_ALERTS_PER_HOUR,
  isDiscordWebhook,
  languageLabel,
  sendAlert,
  type SessionAlert,
} from "../src/alerts.ts";
import { sent, type Sent } from "../test-support/requests.ts";

/** A webhook URL of Discord's shape (not a real one). */
const WEBHOOK = "https://discord.com/api/webhooks/123456789012345678/abc_DEF-123";

/** An alert's fields. */
const ALERT: Omit<SessionAlert, "last"> = {
  country: "DE",
  languages: ["de-DE", "en"],
  endsAt: 1_792_845_000,
  live: 3,
  maxLive: 20,
  version: "0e336e04b30c88db9b96952e",
};

/**
 * The content of an alert body.
 *
 * @param body - JSON body.
 * @returns The `content` field.
 */
function content(body: string): string {
  const v = JSON.parse(body) as { content: string };
  return v.content;
}

/**
 * A fake Discord and hourly counter.
 *
 * @param status - What Discord answers.
 * @param start - The hour's count before the first alert.
 * @returns Deps, the requests sent and the count.
 */
function fakes(status = 204, start = 0) {
  const requests: Sent[] = [];
  let count = start;
  return {
    requests,
    deps: {
      fetch: async (url: string, init: RequestInit) => {
        requests.push(sent(`POST ${url}`, init));
        assert.ok(init.signal instanceof AbortSignal);
        return new Response(null, { status });
      },
      countAlert: async () => ++count,
    },
  };
}

describe("new-session alert", () => {
  it("says the country, languages, live count and version, and pings no one", () => {
    const body = JSON.parse(alertBody({ ...ALERT, last: false })) as Record<string, unknown>;
    assert.deepEqual(body.allowed_mentions, { parse: [] });
    assert.equal(body.username, "Bookclerk demo");
    assert.equal(
      body.content,
      [
        "**New demo session** · 🇩🇪 Germany",
        "Languages: German (Germany) (de-DE), English (en)",
        "Running now: 3 of 20 · ends <t:1792845000:R>",
        "Version: `0e336e04b30c`",
      ].join("\n"),
    );
  });

  it("handles a missing country, no languages, an odd version and the hour's last alert", () => {
    const text = content(
      alertBody({ ...ALERT, country: null, languages: [], version: "v 1", last: true }),
    );
    assert.match(text, /Unknown country/);
    assert.match(text, /Languages: not sent/);
    assert.doesNotMatch(text, /Version/);
    assert.match(text, /last alert/);
    assert.equal(countryLabel("XX"), "Unknown country");
    assert.equal(countryLabel("T1"), "Tor network");
    assert.equal(languageLabel("x-klingon"), "x-klingon");
  });

  it("accepts only Discord webhook URLs", () => {
    assert.ok(isDiscordWebhook(WEBHOOK));
    assert.ok(isDiscordWebhook("https://discordapp.com/api/webhooks/1/tok"));
    for (const bad of [
      undefined,
      "",
      "not a url",
      "http://discord.com/api/webhooks/1/tok",
      "https://discord.com.evil.test/api/webhooks/1/tok",
      "https://user:pw@discord.com/api/webhooks/1/tok",
      "https://discord.com:8443/api/webhooks/1/tok",
      "https://discord.com/api/webhooks/1",
      "https://discord.com/api/channels/1/messages",
    ]) {
      assert.equal(isDiscordWebhook(bad), false, String(bad));
    }
  });

  it("reads the hourly cap", () => {
    assert.equal(alertsPerHour(undefined), DEFAULT_ALERTS_PER_HOUR);
    assert.equal(alertsPerHour("0"), 0);
    assert.equal(alertsPerHour("12"), 12);
    assert.equal(alertsPerHour("-1"), DEFAULT_ALERTS_PER_HOUR);
    assert.equal(alertsPerHour("9999"), DEFAULT_ALERTS_PER_HOUR);
  });

  it("sends nothing without a webhook, with a bad one, or with the cap at 0", async () => {
    for (const env of [
      {},
      { DISCORD_WEBHOOK_URL: "https://example.test/hook" },
      { DISCORD_WEBHOOK_URL: WEBHOOK, DISCORD_ALERTS_PER_HOUR: "0" },
    ]) {
      const f = fakes();
      assert.equal(await sendAlert(env, ALERT, f.deps), false);
      assert.equal(f.requests.length, 0);
    }
  });

  it("posts the alert as JSON, and stops at the hour's cap", async () => {
    const env = { DISCORD_WEBHOOK_URL: WEBHOOK, DISCORD_ALERTS_PER_HOUR: "2" };
    const f = fakes();
    assert.equal(await sendAlert(env, ALERT, f.deps), true);
    assert.equal(await sendAlert(env, ALERT, f.deps), true);
    assert.equal(await sendAlert(env, ALERT, f.deps), false);
    assert.equal(f.requests.length, 2);
    assert.equal(f.requests[0]!.key, `POST ${WEBHOOK}`);
    assert.equal(f.requests[0]!.init.headers["Content-Type"], "application/json");
    assert.doesNotMatch(content(f.requests[0]!.init.body), /last alert/);
    assert.match(content(f.requests[1]!.init.body), /last alert/);
  });

  it("drops a refused or failed alert without throwing", async () => {
    const env = { DISCORD_WEBHOOK_URL: WEBHOOK };
    assert.equal(await sendAlert(env, ALERT, fakes(429).deps), false);
    const failing = {
      fetch: async (): Promise<Response> => {
        throw new Error(`fetch to ${WEBHOOK} failed`);
      },
      countAlert: async () => 1,
    };
    assert.equal(await sendAlert(env, ALERT, failing), false);
    assert.ok(ALERT_TIMEOUT_MS <= 10_000);
  });
});
