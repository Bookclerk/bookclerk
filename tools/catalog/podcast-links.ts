// Shared by the catalog and Discord. These are links a reader can choose.
// Neither Worker follows a publisher's web links or uses them as RSS endpoints.

/** Reject local names, member services, media delivery and directory hosts. */
const RESERVED =
  /(?:^|\.)(?:local|localhost|internal|intranet|lan|home|corp|private|test|invalid|example|onion|arpa|memberful\.com|memberfulcontent\.com|supercast\.com|supportingcast\.fm|glow\.fm|podcasts\.apple\.com|itunes\.apple\.com|spotify\.com|podcastindex\.org|podigee-cdn\.net|media\.rss\.com)$/;

/** A publisher page has no user information, feed path, redirect, tracking query or media file. */
export function podcastWebsite(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 384 || !value.startsWith("https://"))
    return undefined;
  const url = URL.parse(value);
  if (!url || url.href !== value || url.origin + url.pathname !== value || url.port)
    return undefined;
  const host = url.hostname;
  if (
    !/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}$/.test(host) ||
    RESERVED.test(host) ||
    /^(?:feeds?|api|cdn|media|redirect|private|auth|login|members?)\./.test(host) ||
    (host.startsWith("rss.") && host !== "rss.com") ||
    host === "podcast.darknetdiaries.com" ||
    host.includes("xn--")
  )
    return undefined;
  const parts = url.pathname.slice(1).replace(/\/$/, "").split("/");
  if (url.pathname === "/") return value;
  if (
    parts.length > 10 ||
    parts.some(
      (part) =>
        !/^[a-zA-Z0-9_-]{1,140}(?:\.html?)?$/.test(part) ||
        /^(?:private|auth|login|secret|key|token|redirect|go|feed|rss|atom|download|enclosure|transcript|mp3)$/i.test(
          part,
        ),
    )
  )
    return undefined;
  return value;
}

/** An item must stay on its publisher's site or use an explicit episode route of a public host. */
export function episodeWebsite(value: unknown, site: string | undefined): string | undefined {
  const page = podcastWebsite(value);
  if (!page || page === site) return undefined;
  const url = new URL(page);
  if (url.pathname === "/") return undefined;
  if (
    url.hostname === "rss.com" &&
    /^\/podcasts\/[a-zA-Z0-9_-]+\/[1-9]\d{0,14}\/?$/.test(url.pathname)
  )
    return page;
  const show = podcastWebsite(site);
  if (!show || url.hostname.replace(/^www\./, "") !== new URL(show).hostname.replace(/^www\./, ""))
    return undefined;
  return page;
}
