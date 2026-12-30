// Hubs that announce a podcast's changes, over WebSub
// (docs/adr/global-catalog.md#hubs).
//
// A feed may name a hub, which its host tells of every new episode. The
// catalog asks the hub to call an address made for that one feed, and a
// call has the feed checked in the next hourly run. The address holds a
// signature, so nothing is stored to know it again, and only the hub is
// told it. A call says no more than "check this feed": what it carries is
// not read, so a forged one could only cause a check that the feed allows.
//
// Many feeds name a hub that their host never tells anything. So a hub
// whose feed has new episodes without a call is not asked again for half a
// year. Everything the hub or the feed says is untrusted.

import { isOpenAddress, USER_AGENT } from "./open-address.ts";
import { base64Url, fixedBytes } from "./session.ts";

/** One day in seconds. */
const DAY = 86_400;

/** Longest hub or topic address, in characters. */
export const MAX_HUB_ADDRESS = 2048;

/** Seconds a hub is asked to call for; hubs may choose another time. */
export const LEASE_SECONDS = 10 * DAY;

/** Longest lease believed, in seconds. */
const MAX_LEASE = 90 * DAY;

/** Episodes in a row that a hub may keep silent about before it is left alone. */
export const MAX_MISSED = 3;

/** Seconds a silent or refusing hub is left alone. */
export const LEFT_ALONE = 180 * DAY;

/** Longest wait after an asking that came to nothing. */
const MAX_RETRY = 32 * DAY;

/** Milliseconds a hub has to answer. */
const TIMEOUT_MS = 10_000;

/** Most redirects to another hub that are followed. */
const MAX_REDIRECTS = 3;

/** Bytes of a topic's hash in a callback address. */
const TOPIC_BYTES = 16;

/** What a feed says of its hub. */
export interface FeedLinks {
  /** The hub's address. */
  readonly hub?: string;
  /** The address the hub knows the feed by. */
  readonly self?: string;
}

/** What is remembered of a feed's hub. */
export interface Push {
  /** The hub, always over https. */
  readonly hub: string;
  /** The address the hub knows the feed by. */
  readonly topic: string;
  /** When to ask the hub to call, seconds since the Unix epoch. */
  readonly next: number;
  /** Askings in a row that the hub has not confirmed. */
  readonly tries: number;
  /** New episodes in a row that no announcement told of while the hub should have. */
  readonly missed: number;
  /** Until when the hub said it calls. */
  readonly until?: number;
}

/** One link of a `Link` header: its address and its parameters. */
const HEADER_LINK = /<([^<>]*)>((?:\s*;\s*[\w!#$&+.^`|~*-]+(?:\s*=\s*(?:"[^"]*"|[^\s",;]*))?)*)/g;

/** The `rel` of a link's parameters. */
const HEADER_REL = /;\s*rel\s*=\s*(?:"([^"]*)"|([^\s",;]*))/i;

/**
 * Reads the hub links of a `Link` header (RFC 8288).
 *
 * @param header - The header, untrusted.
 * @param base - The address that answered, which a link may be relative to.
 * @returns The first hub and the first address of the feed itself.
 */
export function headerLinks(header: string | null, base: string): FeedLinks {
  let links: FeedLinks = {};
  for (const [, address = "", parameters = ""] of (header ?? "")
    .slice(0, 4 * MAX_HUB_ADDRESS)
    .matchAll(HEADER_LINK)) {
    const [, quoted, plain] = HEADER_REL.exec(parameters) ?? [];
    links = withLink(links, quoted ?? plain ?? "", URL.parse(address.trim(), base)?.href);
  }
  return links;
}

/**
 * Adds a link when it is the first of its kind.
 *
 * @param links - The links so far.
 * @param rel - What the link says it is: words separated by spaces.
 * @param href - Its address; nothing is added without one.
 * @returns The links.
 */
export function withLink(links: FeedLinks, rel: string, href: string | undefined): FeedLinks {
  if (href === undefined || href.length > MAX_HUB_ADDRESS) return links;
  const kinds = rel.toLowerCase().split(/\s+/);
  return {
    ...(kinds.includes("hub") ? { hub: href } : {}),
    ...(kinds.includes("self") ? { self: href } : {}),
    ...links,
  };
}

/**
 * What to remember of a feed's hub once the feed was read. The header's
 * links go before the document's, as WebSub has it.
 *
 * @param before - What was remembered.
 * @param feed - The feed's address, which stands in for a missing `self`.
 * @param header - The links of the answer's header.
 * @param document - The links in the feed.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns It, or undefined when the feed names no hub that may be asked.
 */
export function pushOf(
  before: Push | undefined,
  feed: string,
  header: FeedLinks,
  document: FeedLinks,
  now: number,
): Push | undefined {
  const links = header.hub === undefined ? document : header;
  const hub = URL.parse(links.hub ?? "");
  const topic = URL.parse(links.self ?? "") === null ? feed : (links.self ?? feed);
  // Over http the callback's address would be there for anyone to read.
  if (hub?.protocol === "http:") hub.protocol = "https:";
  if (hub === null || !isPushAddress(hub.href) || !/^https?:\/\//i.test(topic)) return undefined;
  if (before?.hub === hub.href && before.topic === topic) return before;
  return { hub: hub.href, topic, next: now, tries: 0, missed: 0 };
}

/**
 * Whether an address may be asked as a hub: https, on the open internet and
 * short enough to keep.
 *
 * @param address - The address, untrusted.
 * @returns True when it may.
 */
function isPushAddress(address: string): boolean {
  const url = URL.parse(address);
  return (
    url !== null &&
    url.protocol === "https:" &&
    address.length <= MAX_HUB_ADDRESS &&
    isOpenAddress(url)
  );
}

/**
 * Reads what was remembered of a hub.
 *
 * @param value - Untrusted value.
 * @returns It, or undefined when malformed.
 */
export function parsePush(value: unknown): Push | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { hub, topic, next, tries, missed, until } = value as Record<string, unknown>;
  const whole = (n: unknown): n is number => Number.isSafeInteger(n) && (n as number) >= 0;
  if (typeof hub !== "string" || !isPushAddress(hub)) return undefined;
  if (typeof topic !== "string" || topic.length > MAX_HUB_ADDRESS || !URL.canParse(topic))
    return undefined;
  if (!whole(next) || !whole(tries) || !whole(missed)) return undefined;
  if (until !== undefined && !whole(until)) return undefined;
  return { hub, topic, next, tries, missed, ...(until === undefined ? {} : { until }) };
}

/**
 * Takes in what a hub said to an asking.
 *
 * @param push - What is remembered.
 * @param until - Until when it calls; 0 when it refused.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns What to remember. A lease is renewed when a fifth of it is left.
 */
export function confirmed(push: Push, until: number, now: number): Push {
  const { until: _until, ...rest } = push;
  if (until <= now)
    return until === 0 ? { ...rest, tries: 0, next: Math.max(rest.next, now + LEFT_ALONE) } : push;
  const next = now + Math.max(Math.floor((until - now) * 0.8), DAY);
  return { ...rest, tries: 0, next, until };
}

/** What came of asking a hub. */
export type HubAnswer =
  /** It took the request and will confirm it with a call. */
  | "accepted"
  /** It will not call for this feed. */
  | "refused"
  /** It did not answer, or has no time: its other feeds can wait. */
  | "busy";

/**
 * Asks a hub to call an address when a feed changes.
 *
 * @param push - The hub and the feed.
 * @param callback - The address to call.
 * @param fetcher - Sends one request; it must not follow redirects itself.
 * @returns What came of it; a network error is `busy`, never thrown.
 */
export async function askHub(
  push: Pick<Push, "hub" | "topic">,
  callback: string,
  fetcher: typeof fetch,
): Promise<HubAnswer> {
  const body = new URLSearchParams({
    "hub.mode": "subscribe",
    "hub.topic": push.topic,
    "hub.callback": callback,
    "hub.lease_seconds": String(LEASE_SECONDS),
  }).toString();
  const headers = {
    "user-agent": USER_AGENT,
    "content-type": "application/x-www-form-urlencoded",
  };
  const signal = AbortSignal.timeout(TIMEOUT_MS);
  let hub = push.hub;
  try {
    for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
      if (!isPushAddress(hub)) return "refused";
      const sent = { method: "POST", headers, body, redirect: "manual", signal } as const;
      const response = await fetcher(hub, sent);
      const { status } = response;
      await response.body?.cancel();
      if (status >= 200 && status < 300) return "accepted";
      if (status === 429 || status >= 500) return "busy";
      const next = response.headers.get("location");
      if ((status !== 307 && status !== 308) || next === null) return "refused";
      hub = URL.parse(next, hub)?.href ?? "";
    }
  } catch {
    return "busy";
  }
  return "refused";
}

/**
 * Whether it is time to ask a feed's hub.
 *
 * @param push - What is remembered of it.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns True when it is.
 */
export function isAskDue(push: Push, now: number): boolean {
  return push.next <= now;
}

/**
 * Whether a hub has kept silent too often to be asked again. It is given
 * up only when its lease is up for renewal, so a call that comes just after
 * a check found the episode still counts.
 *
 * @param push - What is remembered.
 * @returns True when it has.
 */
export function isSilent(push: Push): boolean {
  return push.missed >= MAX_MISSED;
}

/**
 * What to remember of a silent hub: it is left alone and may prove itself later.
 *
 * @param push - What is remembered.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns What to remember.
 */
export function leftAlone(push: Push, now: number): Push {
  const { until: _until, ...rest } = push;
  return { ...rest, tries: 0, missed: 0, next: now + LEFT_ALONE };
}

/**
 * What to remember once a hub was asked. Its confirmation comes as a call
 * of its own (confirmed); until then the next asking is a day away, and
 * twice as long after each one that is not confirmed.
 *
 * @param push - What is remembered.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns What to remember.
 */
export function asked(push: Push, now: number): Push {
  const wait = Math.min(DAY * 2 ** Math.min(push.tries, 10), MAX_RETRY);
  return { ...push, tries: push.tries + 1, next: now + wait };
}

/** A callback address's parts. */
export interface NoticeAddress {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** Hash of the topic it was made for, 22 base64url characters. */
  readonly topic: string;
}

/** Path of every callback address, before the show's number. */
export const NOTICE_PATH = "/catalog/v1/podcasts/notices/";

/** What follows NOTICE_PATH: the show, the topic's hash and the signature. */
const NOTICE_REST = /^([1-9]\d{0,14})\/([A-Za-z0-9_-]{22})\/([A-Za-z0-9_-]{43})$/;

/** UTF-8 encoder shared by this module. */
const encoder = new TextEncoder();

/**
 * The text a callback address is signed over. Its start sets it apart from
 * the access tokens that the same key signs (access.ts).
 *
 * @param address - The address's parts.
 * @returns The bytes.
 */
function signedText({ show, topic }: NoticeAddress): Uint8Array<ArrayBuffer> {
  return encoder.encode(`podcast-notice:v1:${show}:${topic}`);
}

/**
 * The hash of a topic that a callback address holds.
 *
 * @param topic - The feed's address as the hub knows it.
 * @returns 22 base64url characters.
 */
export async function topicHash(topic: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", encoder.encode(topic));
  return base64Url(new Uint8Array(digest, 0, TOPIC_BYTES));
}

/**
 * The path a hub is to call for a feed.
 *
 * @param key - The signing key (access.ts importSecret).
 * @param show - The show's Podcast Index number.
 * @param topic - The feed's address as the hub knows it.
 * @returns The path, the same each time.
 */
export async function noticePath(key: CryptoKey, show: number, topic: string): Promise<string> {
  const address = { show, topic: await topicHash(topic) };
  const mac = await crypto.subtle.sign("HMAC", key, signedText(address));
  return `${NOTICE_PATH}${show}/${address.topic}/${base64Url(new Uint8Array(mac))}`;
}

/**
 * Reads the path of a hub's call.
 *
 * @param key - The signing key.
 * @param path - The path, untrusted.
 * @returns What the address was made for, or undefined when it is not one of ours.
 */
export async function readNotice(key: CryptoKey, path: string): Promise<NoticeAddress | undefined> {
  if (!path.startsWith(NOTICE_PATH)) return undefined;
  const [, number = "", topic = "", signature = ""] =
    NOTICE_REST.exec(path.slice(NOTICE_PATH.length)) ?? [];
  const show = Number(number);
  const mac = fixedBytes(signature, 32);
  if (mac === undefined || !Number.isSafeInteger(show)) return undefined;
  const address = { show, topic };
  return (await crypto.subtle.verify("HMAC", key, mac, signedText(address))) ? address : undefined;
}

/** What a hub asks or tells with a GET. */
export type HubCall =
  /** Whether we asked for its calls, and until when it will make them. */
  | {
      /** Tells the calls apart. */
      readonly kind: "confirm";
      /** The feed's address as the hub knows it. */
      readonly topic: string;
      /** What to answer with. */
      readonly challenge: string;
      /** Seconds it will call for. */
      readonly lease: number;
    }
  /** That it will not call. */
  | {
      /** Tells the calls apart. */
      readonly kind: "denied";
      /** The feed's address as the hub knows it. */
      readonly topic: string;
    };

/** A challenge: the characters WebSub allows, and a length that holds nothing worth serving. */
const CHALLENGE = /^[+\-./0-9=A-Z_a-z]{1,512}$/;

/**
 * Reads the query of a hub's GET.
 *
 * @param query - The query, untrusted.
 * @returns What it says, or undefined for anything else, such as a question
 *   whether to stop the calls: that is never asked for.
 */
export function parseHubCall(query: URLSearchParams): HubCall | undefined {
  const [mode, topic] = [query.get("hub.mode"), query.get("hub.topic")];
  if (topic === null || topic.length > MAX_HUB_ADDRESS) return undefined;
  if (mode === "denied") return { kind: "denied", topic };
  const challenge = query.get("hub.challenge") ?? "";
  if (mode !== "subscribe" || !CHALLENGE.test(challenge)) return undefined;
  const seconds = query.get("hub.lease_seconds") ?? "";
  const lease = /^\d{1,12}$/.test(seconds) ? Math.min(Number(seconds), MAX_LEASE) : LEASE_SECONDS;
  return lease === 0 ? undefined : { kind: "confirm", topic, challenge, lease };
}
