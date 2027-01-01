/** Static show images only. No publisher URL, proxy destination, tracking or redirects supplied by a feed. */
const COVERS = new Map<string, RegExp>([
  ["f.prxu.org", /^[0-9]+\/images\/[a-f0-9-]{36}$/],
  ["image.simplecastcdn.com", /^images\/[a-f0-9-]{36}\/[a-f0-9-]{36}\/[0-9]{2,4}x[0-9]{2,4}$/],
  ["megaphone-images.spotifycdn.com", /^podcasts\/[a-f0-9-]{36}\/image$/],
  ["d3t3ozftmdmh3i.cloudfront.net", /^(?:staging|production)\/podcast_uploaded_nologo\/[0-9]+$/],
  ["assets.pippa.io", /^shows\/[a-f0-9]{24}$/],
  ["pbcdn1.podbean.com", /^imglogo\/image-logo\/[0-9]+$/],
  ["artwork.captivate.fm", /^[a-f0-9-]{36}$/],
  ["substackcdn.com", /^feed\/podcast\/[0-9]+$/],
]);

/** TWiT uses escaped spaces in some show folders. Allow no other escapes. */
const TWIT_ALBUM =
  /^https:\/\/elroy\.twit\.tv\/sites\/default\/files\/styles\/twit_album_art_2048x2048\/public\/images\/shows\/[a-zA-Z0-9_-]+(?:%20[a-zA-Z0-9_-]+)*\/album_art\/(?:audio|hd)\/[a-zA-Z0-9_-]+\.jpg$/;

/** A Discord thumbnail from the catalog's limited CDN field. Never request the image from this Worker. */
export function podcastThumbnail(value: unknown) {
  if (typeof value !== "string" || value.length > 384) return {};
  if (TWIT_ALBUM.test(value)) return { thumbnail: { url: value } };
  const match =
    /^https:\/\/([a-z0-9.-]+)\/([a-zA-Z0-9_/-]+)\/[a-zA-Z0-9_-]+\.(?:jpg|jpeg|png)$/.exec(value);
  const host = match?.[1],
    folder = match?.[2];
  return host && folder && COVERS.get(host)?.test(folder) ? { thumbnail: { url: value } } : {};
}
