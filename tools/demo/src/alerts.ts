// Discord alerts for new demo sessions: when `DISCORD_WEBHOOK_URL` is set,
// each admitted session posts one short message to that Discord webhook
// with the visitor's country and preferred languages, so the maintainers
// see the demo being used as it happens and which translations would help.
//
// The message names no visitor: no address, session, cookie or run ID,
// only the country Cloudflare places the request in, the language tags of
// the browser's `Accept-Language`, the session's hard stop, how many
// sessions run now and the image version. Both inputs come from the
// visitor's request, so they are parsed strictly here (sans-IO, fuzzed in
// test/inputs.fuzz.test.ts) and nothing else from the request reaches
// Discord. At most `DISCORD_ALERTS_PER_HOUR` alerts go out per UTC hour,
// whatever the admission limits allow, and sending never delays the
// visitor: the Worker hands it to `ctx.waitUntil`, and a failure or a slow
// answer is logged and dropped.

import type { Env } from "./env.ts";

/** Default number of alerts per UTC hour. */
export const DEFAULT_ALERTS_PER_HOUR = 30;

/** Most alerts `DISCORD_ALERTS_PER_HOUR` may allow per UTC hour (Discord's own webhook limit is about 30 a minute). */
export const MAX_ALERTS_PER_HOUR = 600;

/** Longest `Accept-Language` header read; a longer one names no languages. */
export const MAX_ACCEPT_LANGUAGE_CHARS = 1024;

/** Most language tags an alert names. */
export const MAX_LANGUAGES = 3;

/** Longest language tag kept, in characters. */
export const MAX_TAG_CHARS = 35;

/** Longest a Discord answer may take before the alert is dropped. */
export const ALERT_TIMEOUT_MS = 5000;

/** Hosts that serve Discord webhooks. */
const WEBHOOK_HOSTS: readonly string[] = [
  "discord.com",
  "discordapp.com",
  "canary.discord.com",
  "ptb.discord.com",
];

/** A language range of `Accept-Language` (RFC 4647 basic range, without `*`). */
const TAG_RE = /^[A-Za-z]{1,8}(?:-[A-Za-z0-9]{1,8})*$/;

/** A weight: `q=` and a qvalue (RFC 9110 section 12.4.2). */
const WEIGHT_RE = /^[qQ]=(0(?:\.[0-9]{0,3})?|1(?:\.0{0,3})?)$/;

/** Optional whitespace in HTTP: spaces and tabs. */
const OWS_RE = /^[ \t]+|[ \t]+$/g;

/** A country code as Cloudflare reports it: ISO 3166-1 alpha-2, `XX` or `T1`. */
const COUNTRY_RE = /^[A-Z][A-Z0-9]$/;

/** An image version as the run events carry it. */
const VERSION_RE = /^[0-9A-Za-z._+-]{1,64}$/;

/**
 * Puts one language tag in its conventional case: the language lowercase,
 * a four-letter script in title case, a two-letter region uppercase and
 * any other subtag lowercase (`zh-hant-tw` becomes `zh-Hant-TW`).
 *
 * @param tag - A tag that matched the tag pattern.
 * @returns The tag in conventional case.
 */
function caseTag(tag: string): string {
  return tag
    .split("-")
    .map((part, i) => {
      if (i === 0) return part.toLowerCase();
      if (part.length === 4 && /^[A-Za-z]{4}$/.test(part))
        return part[0]!.toUpperCase() + part.slice(1).toLowerCase();
      if (part.length === 2 && /^[A-Za-z]{2}$/.test(part)) return part.toUpperCase();
      return part.toLowerCase();
    })
    .join("-");
}

/**
 * The visitor's preferred languages from an `Accept-Language` header.
 *
 * Sans-IO: the header is untrusted visitor input. Each comma-separated
 * entry is a language tag, optionally followed by `;q=` and a weight;
 * an entry that is anything else (including `*`), a weight of 0, a tag
 * longer than {@link MAX_TAG_CHARS} or a repeat of an earlier tag (ignoring
 * case) is skipped. The rest are ordered by weight, highest first (ties
 * keep the header's order).
 *
 * @param header - The header's value, or null when absent.
 * @returns At most {@link MAX_LANGUAGES} tags in conventional case; none
 *   for an absent header or one longer than
 *   {@link MAX_ACCEPT_LANGUAGE_CHARS} characters.
 */
export function acceptedLanguages(header: string | null): string[] {
  if (header === null || header.length > MAX_ACCEPT_LANGUAGE_CHARS) return [];
  const found: Array<{ tag: string; weight: number; at: number }> = [];
  const seen = new Set<string>();
  const entries = header.split(",");
  for (let at = 0; at < entries.length; at++) {
    const parts = entries[at]!.split(";").map((p) => p.replace(OWS_RE, ""));
    if (parts.length > 2) continue;
    const tag = parts[0]!;
    if (tag.length > MAX_TAG_CHARS || !TAG_RE.test(tag)) continue;
    let weight = 1;
    if (parts.length === 2) {
      const m = WEIGHT_RE.exec(parts[1]!);
      if (!m) continue;
      weight = Number(m[1]);
    }
    const key = tag.toLowerCase();
    if (weight === 0 || seen.has(key)) continue;
    seen.add(key);
    found.push({ tag: caseTag(tag), weight, at });
  }
  found.sort((a, b) => b.weight - a.weight || a.at - b.at);
  return found.slice(0, MAX_LANGUAGES).map((f) => f.tag);
}

/**
 * The visitor's country from the request's Cloudflare properties.
 *
 * Sans-IO: Cloudflare sets `request.cf.country`, but the value is checked
 * like any other input.
 *
 * @param cf - The request's `cf` object, or anything else.
 * @returns The two-character code (`XX` when unknown, `T1` for Tor), or
 *   null when there is none.
 */
export function requestCountry(cf: unknown): string | null {
  if (cf === null || typeof cf !== "object" || Array.isArray(cf)) return null;
  const country = (cf as Record<string, unknown>).country;
  return typeof country === "string" && COUNTRY_RE.test(country) ? country : null;
}

/**
 * Whether a webhook URL is a Discord webhook: `https` on a Discord host,
 * under `/api/webhooks/`, with no user name or password.
 *
 * @param raw - The `DISCORD_WEBHOOK_URL` secret.
 * @returns True when alerts may be sent to it.
 */
export function isDiscordWebhook(raw: string | undefined): raw is string {
  if (!raw) return false;
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  return (
    url.protocol === "https:" &&
    url.port === "" &&
    url.username === "" &&
    url.password === "" &&
    WEBHOOK_HOSTS.includes(url.hostname) &&
    /^\/api\/webhooks\/[0-9]+\/[A-Za-z0-9_-]+$/.test(url.pathname)
  );
}

/**
 * Reads `DISCORD_ALERTS_PER_HOUR`.
 *
 * @param raw - The var's value.
 * @returns The value when it is a whole number from 0 to
 *   {@link MAX_ALERTS_PER_HOUR}; otherwise {@link DEFAULT_ALERTS_PER_HOUR}.
 *   0 turns alerts off.
 */
export function alertsPerHour(raw: string | undefined): number {
  const n = typeof raw === "string" && /^[0-9]{1,4}$/.test(raw) ? Number(raw) : NaN;
  return Number.isSafeInteger(n) && n <= MAX_ALERTS_PER_HOUR ? n : DEFAULT_ALERTS_PER_HOUR;
}

/**
 * A display name from `Intl.DisplayNames`, or null when it has none.
 *
 * @param type - `region` or `language`.
 * @param code - The code.
 * @returns The English name.
 */
function displayName(type: "region" | "language", code: string): string | null {
  try {
    const name = new Intl.DisplayNames(["en"], { type, fallback: "none" }).of(code);
    return name && name !== code ? name : null;
  } catch {
    return null;
  }
}

/**
 * How the alert shows a country: its flag and English name.
 *
 * @param country - A code from {@link requestCountry}, or null.
 * @returns For example `🇩🇪 Germany`, `Tor network`, or `Unknown country`.
 */
export function countryLabel(country: string | null): string {
  if (country === null || country === "XX") return "Unknown country";
  if (country === "T1") return "Tor network";
  const name = displayName("region", country) ?? country;
  if (!/^[A-Z]{2}$/.test(country)) return name;
  const flag = String.fromCodePoint(
    ...[...country].map((c) => 0x1f1e6 + c.charCodeAt(0) - "A".charCodeAt(0)),
  );
  return `${flag} ${name}`;
}

/**
 * How the alert shows one language: its English name and the tag.
 *
 * @param tag - A tag from {@link acceptedLanguages}.
 * @returns For example `German (Germany) (de-DE)`, or the tag alone when
 *   it has no name.
 */
export function languageLabel(tag: string): string {
  const name = displayName("language", tag);
  return name ? `${name} (${tag})` : tag;
}

/** What one alert says about a new session. */
export type SessionAlert = {
  /** Country code from {@link requestCountry}, or null. */
  country: string | null;
  /** Tags from {@link acceptedLanguages}. */
  languages: string[];
  /** The session's hard stop, Unix seconds. */
  endsAt: number;
  /** Sessions running now, this one included. */
  live: number;
  /** Most sessions that may run at once. */
  maxLive: number;
  /** The demo image's version (unchecked: the alert omits an odd one). */
  version: string;
  /** Whether this is the last alert the hour allows. */
  last: boolean;
};

/**
 * The webhook body for one alert. Discord is told to parse no mentions, so
 * the message can never ping anyone.
 *
 * @param a - What to say.
 * @returns The JSON body.
 */
export function alertBody(a: SessionAlert): string {
  const lines = [
    `**New demo session** · ${countryLabel(a.country)}`,
    `Languages: ${a.languages.length > 0 ? a.languages.map(languageLabel).join(", ") : "not sent"}`,
    `Running now: ${a.live} of ${a.maxLive} · ends <t:${a.endsAt}:R>`,
  ];
  if (VERSION_RE.test(a.version)) lines.push(`Version: \`${a.version.slice(0, 12)}\``);
  if (a.last) lines.push("_That is this hour's last alert; the next one comes in the next hour._");
  return JSON.stringify({
    username: "Bookclerk demo",
    content: lines.join("\n"),
    allowed_mentions: { parse: [] },
  });
}

/** What {@link sendAlert} needs besides the alert. */
export type AlertDeps = {
  /** Outbound fetch: a string URL with options. */
  fetch: (url: string, init: RequestInit) => Promise<Response>;
  /**
   * Counts one alert in the current UTC hour.
   *
   * @returns The hour's count, this alert included.
   */
  countAlert: () => Promise<number>;
};

/**
 * Sends one alert when a webhook is set and the hour allows it.
 *
 * @param env - Worker env (`DISCORD_WEBHOOK_URL`, `DISCORD_ALERTS_PER_HOUR`).
 * @param alert - What to say, without `last`.
 * @param deps - Fetch and the hourly counter.
 * @returns Whether Discord accepted it; never rejects.
 */
export async function sendAlert(
  env: Pick<Env, "DISCORD_WEBHOOK_URL" | "DISCORD_ALERTS_PER_HOUR">,
  alert: Omit<SessionAlert, "last">,
  deps: AlertDeps,
): Promise<boolean> {
  try {
    const url = env.DISCORD_WEBHOOK_URL;
    if (!url) return false;
    if (!isDiscordWebhook(url)) {
      // Never log the value: it is a secret.
      console.error("DISCORD_WEBHOOK_URL is not a Discord webhook URL; no alert sent");
      return false;
    }
    const cap = alertsPerHour(env.DISCORD_ALERTS_PER_HOUR);
    if (cap === 0) return false;
    const count = await deps.countAlert();
    if (count > cap) return false;
    const res = await deps.fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: alertBody({ ...alert, last: count === cap }),
      signal: AbortSignal.timeout(ALERT_TIMEOUT_MS),
    });
    if (!res.ok) {
      console.error(`demo alert not accepted: HTTP ${res.status}`);
      return false;
    }
    return true;
  } catch (err) {
    console.error(`demo alert failed: ${err instanceof Error ? err.name : "error"}`);
    return false;
  }
}
