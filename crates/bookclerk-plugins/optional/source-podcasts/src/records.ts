/**
 * Shows and episodes as the host's records.
 */

import {
  credit,
  normalizeLanguage,
  type Credit,
  type Episode,
  type GenreLabel,
  type ScanBook,
} from "@bookclerk/plugin-sdk/workerd";

import { publicLink } from "./address.ts";
import type { Feed, FeedEpisode } from "./feed.ts";
import { episodeId, uuid5 } from "./ids.ts";

/** Milliseconds in a minute. */
const MINUTE_MS = 60_000;

/**
 * What a show and an episode have in common.
 *
 * @param productId - Its id.
 * @param title - Its title.
 * @returns A record with nothing else said.
 */
function record(productId: string, title: string): ScanBook {
  return {
    accountId: "",
    productId,
    title,
    workKind: "podcast",
    expressionKind: "originalAudio",
    mediaKind: "audio",
    identifiers: [{ scheme: "sourceEdition", value: `podcasts:${productId}` }],
    credits: [],
    seriesEntries: [],
    abridgement: "unknown",
    genres: [],
    explicitness: "unknown",
    entitlement: "free",
    access: "available",
  };
}

/**
 * Who makes a show and who is on it. Everyone gets an id within the show,
 * so its episodes share them and nobody is taken for a namesake elsewhere.
 *
 * @param feed - The show.
 * @param show - Its id.
 * @param people - The people of the show or of the episode.
 * @returns The credits, each name once per role.
 */
function credits(feed: Feed, show: string, people: Feed["people"]): Credit[] {
  const seen = new Set<string>();
  const out: Credit[] = [];
  const add = (name: string, role: "author" | "host"): void => {
    const key = `${role} ${name.toLowerCase()}`;
    const made = seen.has(key) ? undefined : credit(name, role);
    if (made === undefined) return;
    seen.add(key);
    made.storeContributorId = uuid5(show, name.toLowerCase());
    out.push(made);
  };
  if (feed.author !== undefined) add(feed.author, "author");
  for (const person of people) if (person.host) add(person.name, "host");
  return out;
}

/**
 * A show's categories.
 *
 * @param feed - The show.
 * @returns One label per category, broadest part first.
 */
function genres(feed: Feed): GenreLabel[] {
  return feed.categories.map((path) => ({ path: path.map((name) => ({ name })) }));
}

/**
 * A show's record.
 *
 * @param feed - The show.
 * @param id - Its id.
 * @returns The record.
 */
export function showRecord(feed: Feed, id: string): ScanBook {
  const show = record(id, feed.title);
  show.credits = credits(feed, id, feed.people);
  show.genres = genres(feed);
  if (feed.description !== undefined) show.description = feed.description;
  const language = feed.language === undefined ? undefined : normalizeLanguage(feed.language);
  if (language !== undefined) show.language = language;
  if (feed.explicit !== undefined) show.explicitness = feed.explicit ? "explicit" : "clean";
  const cover = publicLink(feed.image?.href);
  if (cover !== undefined) show.coverUrl = cover;
  return show;
}

/**
 * An episode's record.
 *
 * @param feed - Its show.
 * @param show - The show's id.
 * @param episode - The episode.
 * @returns The record.
 */
export function episodeRecord(feed: Feed, show: string, episode: FeedEpisode): Episode {
  const book = record(episodeId(show, episode.guid), episode.title);
  book.parentProductId = show;
  book.credits = credits(feed, show, episode.people.length > 0 ? episode.people : feed.people);
  if (episode.description !== undefined) book.description = episode.description;
  const language = feed.language === undefined ? undefined : normalizeLanguage(feed.language);
  if (language !== undefined) book.language = language;
  const explicit = episode.explicit ?? feed.explicit;
  if (explicit !== undefined) book.explicitness = explicit ? "explicit" : "clean";
  if (episode.publishedMs !== undefined) {
    book.publishedAt = new Date(episode.publishedMs).toISOString();
  }
  if (episode.durationMs !== undefined) {
    book.lengthMinutes = BigInt(Math.ceil(episode.durationMs / MINUTE_MS));
  }
  const cover = publicLink(episode.image?.href);
  if (cover !== undefined) book.coverUrl = cover;
  const made: Episode = {
    record: book,
    kind: episode.kind,
    season: episode.season ?? 0,
    number: episode.number ?? 0,
    durationMs: episode.durationMs ?? 0,
  };
  const url = publicLink(episode.page);
  if (url !== undefined) made.url = url;
  return made;
}
