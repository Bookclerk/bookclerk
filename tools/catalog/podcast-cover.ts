/** Static show and episode images only. No publisher URL or proxy destination supplied by a feed. */
const COVERS = new Map<string, RegExp>([
  ["f.prxu.org", /^[0-9]+\/(?:[a-f0-9-]{36}\/)?images\/[a-f0-9-]{36}$/],
  ["image.simplecastcdn.com", /^images\/[a-f0-9-]{36}\/[a-f0-9-]{36}\/[0-9]{2,4}x[0-9]{2,4}$/],
  ["megaphone-images.spotifycdn.com", /^podcasts\/[a-f0-9-]{36}\/image$/],
  [
    "d3t3ozftmdmh3i.cloudfront.net",
    /^(?:staging|production)\/podcast_uploaded(?:_nologo)?\/[0-9]+$/,
  ],
  ["assets.pippa.io", /^shows\/[a-f0-9]{24}$/],
  ["pbcdn1.podbean.com", /^imglogo\/image-logo\/[0-9]+$/],
  ["artwork.captivate.fm", /^[a-f0-9-]{36}$/],
  ["substackcdn.com", /^feed\/podcast\/[0-9]+$/],
  [
    "elroy.twit.tv",
    /^sites\/default\/files\/styles\/(?:twit_thumb_720x405|twit_slideshow_400x300)\/public\/images\/episodes\/[0-9]{4}\/(?:0[1-9]|1[0-2])\/[0-9]+\/hero$/,
  ],
]);

/** TWiT uses escaped spaces in some show folders. Allow no other escapes. */
const TWIT_ALBUM =
  /^https:\/\/elroy\.twit\.tv\/sites\/default\/files\/styles\/twit_album_art_2048x2048\/public\/images\/shows\/[a-zA-Z0-9_-]+(?:%20[a-zA-Z0-9_-]+)*\/album_art\/(?:audio|hd)\/[a-zA-Z0-9_-]+\.jpg$/;

/** RSS.com publishes dated artwork beside the feed. Episode images have a separate prefix. */
const RSS_IMAGE =
  /^https:\/\/media\.rss\.com\/[A-Za-z0-9_-]+\/(?:ep_cover_)?\d{8}_\d{6}_[0-9a-f]{32}\.(?:jpg|jpeg|png)$/;

/** A Podigee thumbnail can wrap a static upload. Only return the upload itself. */
const PODIGEE_IMAGE =
  /^(?:https:\/\/images\.podigee-cdn\.net\/0x,s[A-Za-z0-9_-]{43}=\/)?(https:\/\/main\.podigee-cdn\.net\/uploads\/u[1-9]\d{0,9}\/[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}\.(?:jpg|jpeg|png))$/;

/**
 * Return only known public CDN shapes. Drop query strings and fragments before
 * storage. Readers can require exact equality to reject unstripped inputs.
 *
 * @param value - A catalog or RSS image candidate.
 * @returns The plain image URL or undefined.
 */
export function podcastCover(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 2048) return undefined;
  const path = value.split(/[?#]/, 1)[0] ?? "";
  if (path.length > 384) return undefined;
  if (TWIT_ALBUM.test(path) || RSS_IMAGE.test(path)) return path;
  const upload = PODIGEE_IMAGE.exec(path)?.[1];
  if (upload) return upload;
  const match =
    /^https:\/\/([a-z0-9.-]+)\/([a-zA-Z0-9_/-]+)\/[a-zA-Z0-9_-]+\.(?:jpg|jpeg|png)$/.exec(path);
  const host = match?.[1],
    folder = match?.[2];
  return host && folder && COVERS.get(host)?.test(folder) ? path : undefined;
}
