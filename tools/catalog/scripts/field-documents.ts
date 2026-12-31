/** Project only released catalog records and podcast metadata onto public filters. */
import { fieldTerms, type Collection, type PublicField } from "../field-search.ts";
import type { RecordAnswer } from "../records.ts";
import type { PublishedEpisode } from "../feed-check.ts";
import type { EpisodeTags, ShowTags } from "../podcast-tags.ts";
import { episodeKey } from "../episode-embed.ts";

/** A result and its deduplicated posting keys. Never serialize the keys as result fields. */
export class FieldDocument {
  /** One independently versioned collection. */
  readonly collection: Collection;
  /** Stable catalog key. */
  readonly id: string;
  /** Result label. */
  readonly title: string;
  /** Unique search terms for this row. */
  readonly keys = new Set<string>();
  /** Construct a visible result. */
  constructor(collection: Collection, id: string, title: string) {
    this.collection = collection;
    this.id = id;
    this.title = title;
  }
  /** Add words or an exact filter from a published value. */
  add(field: PublicField, ...values: readonly (string | number | boolean | undefined)[]) {
    for (const value of values)
      if (value !== undefined)
        for (const key of fieldTerms(field, String(value))) this.keys.add(key);
  }
  /** Keep both the supplied date and any explicit four digit year. */
  date(value?: string) {
    this.add("published", value);
    this.add("year", value?.match(/\b[0-9]{4}\b/)?.[0]);
  }
  /** Shared feed metadata. Exclude addresses, payment links and location coordinates. */
  tags(tags?: ShowTags | EpisodeTags) {
    this.add("license", tags?.license?.name);
    this.add("generated", tags?.generated);
    for (const p of tags?.people ?? []) {
      this.add("person", p.name);
      this.add("role", p.role, p.group);
      if (p.role === "host" || p.role === "guest") this.add(p.role, p.name);
    }
    for (const p of tags?.places ?? []) {
      this.add("place", p.name);
      this.add("country", p.country);
    }
  }
}

/** Optional names resolved from the same public snapshot as the record. */
export interface PublicNames {
  /** Credited authors, resolved from person IDs. */
  readonly authors?: readonly string[];
  /** Translator names resolved from IDs. */
  readonly translators?: readonly string[];
  /** Series statements from the definitively linked work. */
  readonly series?: readonly string[];
  /** Titles of editions directly linked to a work. */
  readonly editionTitles?: readonly string[];
  /** Feed metadata for a published show. */
  readonly tags?: ShowTags;
}

/** The input must be a public record answer, never an intake statement. */
export function recordDocument(record: RecordAnswer, names: PublicNames = {}) {
  const { data, resolved, wikidata } = record;
  const podcast = data && "podcast" in data ? data.podcast : undefined;
  const title =
    (data && ("title" in data ? data.title : data.name)) ??
    resolved?.title?.value ??
    wikidata?.label ??
    record.id;
  const doc = new FieldDocument(
    podcast ? "show" : record.type,
    podcast ? String(podcast.podcastIndex) : record.id,
    title,
  );
  doc.add("identifier", record.id, wikidata?.qid);
  doc.add("source", record.source, record.description?.source);
  doc.add("title", title, resolved?.title?.value);
  for (const value of names.series ?? []) doc.add("series", value);
  for (const value of names.editionTitles ?? []) doc.add("editionTitle", value);
  doc.add("subtitle", resolved?.subtitle?.value);
  doc.add("description", record.description?.text);
  doc.add("plot", record.plot?.text);
  doc.add("bio", record.bio?.text);
  doc.add("author", ...(names.authors ?? []), ...(resolved?.authors?.map((x) => x.value) ?? []));
  doc.add("translator", ...(names.translators ?? []));
  doc.add("narrator", ...(resolved?.narrators?.map((x) => x.value) ?? []));
  doc.add("pages", resolved?.pages?.value);
  doc.add("publisher", resolved?.publisher?.value);
  doc.add("language", resolved?.language?.value);
  doc.add("seconds", resolved?.seconds?.value);
  doc.add("abridged", resolved?.abridged?.value);
  doc.add("media", resolved?.media?.value);
  doc.date(resolved?.published?.value);
  for (const g of resolved?.genres ?? []) doc.add("genre", g.value);
  for (const { value } of resolved?.series ?? []) {
    doc.add("series", value.name);
    doc.add("position", value.place);
    doc.add("related", value.id);
  }
  for (const [, chapter] of record.chapters?.chapters ?? []) doc.add("chapter", chapter);
  for (const id of [
    ...(record.works ?? []),
    ...(record.editions ?? []),
    ...(record.translations ?? []),
  ])
    doc.add("related", id);
  doc.add("related", record.translationOf?.id, record.contributed?.work);
  const identifier = (pair: readonly [string, string]) => {
    doc.add("scheme", pair[0]);
    for (const scheme of ["isbn", "asin", "olid", "oclc", "librivox", "apple"] as const)
      if (scheme === pair[0]) doc.add(scheme, pair[1]);
    doc.add("identifier", pair[1]);
  };
  for (const pair of record.contributed?.identifiers ?? []) identifier(pair);
  for (const pair of wikidata?.external ?? []) identifier(pair);
  for (const audio of record.audio ?? []) {
    doc.add("related", audio.id);
    for (const pair of audio.identifiers) identifier(pair);
  }
  if (data && "authors" in data) {
    doc.add("author", ...data.authors);
    if ("subjects" in data) doc.add("subject", ...data.subjects);
    else {
      doc.add("subtitle", data.subtitle);
      doc.add("publisher", ...data.publishers);
      doc.date(data.published);
      doc.add("year", data.textYear);
      doc.add("media", data.media);
      doc.add("pages", data.pages);
      doc.add("related", data.work);
      doc.add("language", ...data.languages);
      doc.add("series", ...data.series);
      doc.add("genre", ...(data.genres ?? []));
      doc.add("translation", ...(data.translatedFrom ?? []));
      doc.add("translator", ...(data.translators ?? []));
      for (const pair of data.identifiers) identifier(pair);
      for (const part of data.inSeries) {
        doc.add("series", part.name);
        doc.add("position", part.position);
      }
      doc.add("seconds", data.recording?.seconds);
      doc.add("dramatic", data.recording?.dramatic);
      for (const p of data.recording?.narrators ?? []) doc.add("narrator", p.name, p.id);
    }
  } else if (data && "name" in data) {
    doc.add("name", data.name);
    if ("born" in data || "alternateNames" in data) {
      doc.add("alias", ...data.alternateNames);
      doc.add("born", data.born);
      doc.add("died", data.died);
    } else {
      doc.add("series", data.name);
      doc.add("identifier", data.qid);
    }
  }
  if (wikidata) {
    doc.add("name", wikidata.label);
    if ("viaf" in wikidata) {
      doc.add("identifier", ...wikidata.viaf, ...wikidata.isni);
      doc.add("alias", ...(wikidata.pseudonyms ?? []));
    } else {
      for (const field of [
        "genres",
        "authors",
        "awards",
        "languages",
        "translators",
        "series",
      ] as const) {
        const key = {
          genres: "genre",
          authors: "author",
          awards: "award",
          languages: "language",
          translators: "translator",
          series: "series",
        } as const;
        for (const linked of wikidata[field] ?? []) doc.add(key[field], linked.label, linked.qid);
      }
      for (const part of wikidata.series) {
        doc.add("position", part.ordinal);
        doc.add("related", part.id);
      }
      doc.date(wikidata.published);
      doc.add("pages", wikidata.pages);
      doc.add("media", wikidata.format);
      doc.add("plot", wikidata.plot?.text);
    }
  }
  if (podcast) {
    doc.add("identifier", podcast.guid, podcast.apple, podcast.podcastIndex);
    doc.add("apple", podcast.apple);
    if (data && "subjects" in data) doc.add("category", ...data.subjects);
    doc.add("author", podcast.author);
    doc.add("language", podcast.language);
    // showEntries omits false flags from the wire record.
    doc.add("explicit", podcast.explicit ?? false);
    doc.add("serial", podcast.serial ?? false);
    doc.tags(names.tags);
    doc.add("medium", names.tags?.medium ?? "podcast");
    doc.add("publisher", names.tags?.publisher?.title);
    for (const trailer of names.tags?.trailers ?? []) doc.add("trailer", trailer.title);
  }
  return doc;
}

/** Index feed metadata only. No transcript text, GUID URLs or media URLs. */
export function episodeDocument(show: number, episode: PublishedEpisode, showTitle?: string) {
  const doc = new FieldDocument("episode", episodeKey(show, episode.id), episode.title);
  const { tags } = episode;
  doc.add("title", episode.title, tags?.seasonName, tags?.numberName);
  doc.add("show", show, showTitle);
  doc.add("notes", episode.notes);
  doc.add("seconds", episode.seconds);
  doc.add("number", episode.number);
  doc.add("season", episode.season);
  doc.add("kind", episode.kind);
  doc.add("video", episode.video === true);
  doc.add("explicit", episode.explicit);
  if (episode.at !== undefined) doc.date(new Date(episode.at * 1000).toISOString().slice(0, 10));
  doc.tags(tags);
  doc.add("transcript", !!tags?.transcripts?.length);
  doc.add("captions", tags?.transcripts?.some((item) => item.captions) ?? false);
  for (const item of tags?.transcripts ?? []) doc.add("language", item.language);
  for (const bite of tags?.soundbites ?? []) doc.add("soundbite", bite.title);
  return doc;
}
