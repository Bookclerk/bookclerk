// Use the same static image hosts and paths that the catalog accepts. The
// bot never fetches a publisher's image or forwards a feed URL to Discord.
import { podcastCover } from "../catalog/podcast-cover.ts";

/**
 * Try episode art before show art. The catalog already removed tracking
 * parameters, so accept only canonical URLs on this side of the binding.
 */
export function podcastThumbnail(...candidates: unknown[]) {
  for (const value of candidates) {
    const url = podcastCover(value);
    if (url && url === value) return { thumbnail: { url } };
  }
  return {};
}
