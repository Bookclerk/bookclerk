// Bookclerk global catalog Worker (docs/adr/global-catalog.md).
//
// Served under api.bookclerk.app/catalog/ once deployed. Every read goes
// through here: a catalog plugin posts up to 50 key prefixes with its access
// token, the request counts against the token's key under its tier's rate
// limit, and the answer comes from the Parquet files in the private B2
// bucket through Cloudflare's cache.

import { PLOT_ROUTING, searchPlots } from "./plot-search.ts";
import { PRIORITY_GENERATION, editionPriorities } from "./work-editions.ts";
import { COVER_GENERATION, workCover } from "./work-covers.ts";
import { WorkerEntrypoint } from "cloudflare:workers";

import { readTitles, titleChecks, titleRoot, TitleMapCache } from "./title-index.ts";
import type { FieldRelease } from "./field-updates.ts";
import { parseBookRequest } from "./book-query.ts";
import type { BookSearchOptions } from "./recommendation.ts";
import { unifiedSearch, verifiedFields, type BookSources } from "./unified-search.ts";
import { routedSearch } from "./routed-search.ts";
import { FieldMaps, parseFields, type Collection } from "./field-search.ts";
import { capacityGrant, SearchCapacity } from "./capacity.ts";
import { displayRecord } from "./book-display.ts";
import { importSecret, signToken, verifyToken, type Tier } from "./access.ts";
import {
  DEFAULT_SUGGESTIONS,
  findBooks,
  getBooks,
  inTime,
  suggestBooks,
  type Book,
  type BookFiles,
  type BookLine,
  type BookReply,
} from "./book-reads.ts";
import { b2Bucket, bucketConfig, type BucketEnv, type CatalogBucket } from "./bucket.ts";
import { formatPrefix, MAX_BODY, parseLookupRequest } from "./lookup-request.ts";
import { MAX_NAME_BODY, parseNameRequest } from "./name-request.ts";
import {
  LIBRIVOX_MANIFEST_KEY,
  parseLibrivoxManifest,
  type LibrivoxManifest,
} from "./librivox-records.ts";
import type { NameFile } from "./name-files.ts";
import { NAME_KINDS } from "./names.ts";
import {
  parsePodcastManifest,
  PODCAST_MANIFEST_KEY,
  type PodcastManifest,
} from "./podcast-files.ts";
import { keyBytes, type RecordAnswer } from "./records.ts";
import { formatId } from "./ids.ts";
import {
  CenterCache,
  DEFAULT_FOUND,
  MAX_FOUND,
  MAX_SEARCH,
  searchBooks,
  type Found,
  type RangeReader,
  type SearchVector,
} from "./search.ts";
import { parseSearchManifest, SEARCH_MANIFEST_KEY, type SearchManifest } from "./search-files.ts";
import {
  checkSearch,
  MAX_SEARCH_BODY,
  parseSearchRequest,
  type SearchRequest,
} from "./search-request.ts";
import {
  podcastCard,
  podcastPreviews,
  searchPodcastPage,
  validSelection,
  type PodcastCard,
  type PodcastHits,
  type PodcastReply,
} from "./podcast-reads.ts";
import { artworkLookup, type ArtworkLookup } from "./podcast-artwork.ts";
import { pinPodcasts, type PodcastPair } from "./podcast-release.ts";
import { MalformedSets, publishedSets } from "./episode-job.ts";
import { MOMENTS_KEY, parseMomentManifest, searchMoments } from "./moment-search.ts";
import {
  searchEpisodes,
  searchPodcasts,
  SetCache,
  type FoundEpisodes,
  type FoundPodcasts,
} from "./episode-search.ts";
import {
  ALIKE_SET,
  EPISODE_MINUTE,
  ofEpisodes,
  SHOWS_SET,
  type EpisodeSet,
  type EpisodeSets,
} from "./episode-sets.ts";
import {
  episodesPage,
  MAX_EPISODES_BODY,
  parseEpisodesRequest,
  readShowEpisodes,
} from "./show-episodes.ts";
import { parseVectorManifest, VECTOR_MANIFEST_KEY, type VectorManifest } from "./vector-files.ts";
import { MAX_VECTOR_BODY, parseVectorRequest } from "./vector-request.ts";
import {
  FACTS_MANIFEST_KEY,
  parseFactManifest,
  type FactAnswer,
  type FactManifest,
} from "./wikidata-facts.ts";
import {
  MAX_SESSION_BODY,
  parseSessionRequest,
  SESSION_SECONDS,
  base64Url,
  sessionFailure,
  sessionKeyId,
} from "./session.ts";
import {
  KEY_HEADER,
  parseSignedHeaders,
  registrationFailure,
  SIGNATURE_HEADER,
  signedFailure,
  TIME_HEADER,
} from "./contributor.ts";
import { MAX_OFFER_BODY, parseOfferRequest, type Offer } from "./fingerprint-offer.ts";
import { answerOffers, registerKey, registeredDay, takePrint } from "./intake.ts";
import { HASH_MICROS, MAX_CLIP_BODY, MAX_PRINT_BODY, parseClip, parsePrint } from "./prints.ts";
import type { CatalogClaims } from "./claims.ts";
import { cleanUp, cleanupMode } from "./cleanup.ts";
import {
  answerApple,
  MAX_APPLE_BODY,
  parseAppleRequest,
  settleApple,
  type AppleClaim,
} from "./apple-claim.ts";
import { changedAfter, parseChangedRequest } from "./feed-parts.ts";
import { startFeedRun, type FeedRun } from "./feed-runs.ts";
import { NOTICE_PATH, parseHubCall, readNotice, topicHash } from "./podcast-hubs.ts";
import { MAX_SIMILAR_BODY, parseSimilarRequest, similarPodcasts } from "./podcast-similar.ts";
import {
  consumeChanges,
  consumeTranscripts,
  TRANSCRIPT_QUEUE,
  type EmbedMessage,
} from "./embed-queue.ts";
import type { TranscriptMessage } from "./transcript-embed.ts";
import { textEmbedder, type TextEmbedder } from "./text-embedder.ts";
import type { PodcastNotices } from "./podcast-notices.ts";
import { importEnabled, podcastImportEnabled, type ImportSource } from "./import-switch.ts";
import { startEmbedding, type EmbedParams } from "./embed-workflow.ts";
import type { TextVectorsService } from "./episode-embed.ts";
import { startOpenLibrary, type ImportStarter } from "./ol-schedule.ts";
import {
  FINGERPRINT_MANIFEST_KEY,
  parseFingerprintManifest,
  type FingerprintManifest,
} from "./fingerprint-files.ts";
import { mergeFingerprints, type MergeResult } from "./fingerprint-merge.ts";
import { MAX_CLAIM_BODY, parseClaimRequest, type EditionClaim } from "./edition-claim.ts";
import { answerClaims } from "./claim-intake.ts";
import {
  CLAIMS_MANIFEST_KEY,
  lookupIdentifiers,
  parseClaimManifest,
  type ClaimManifest,
} from "./claim-files.ts";
import {
  CLAIM_LEASE,
  CLAIM_LEASE_SECONDS,
  foldClaims,
  type ClaimFoldResult,
} from "./claim-fold.ts";
import {
  FOLD_LEASE,
  FOLD_LEASE_SECONDS,
  foldFingerprints,
  type FoldResult,
} from "./fingerprint-fold.ts";
import { lookupPrints, matchClip } from "./fingerprint-match.ts";
import { MAX_MCP_BODY, parseMcpRequest } from "./mcp-request.ts";
import { answerMcp } from "./mcp-server.ts";
import type { EpisodeSearch } from "./episode-import.ts";
import type { LibrivoxImport } from "./librivox-import.ts";
import type { PodcastImport } from "./podcast-import.ts";
import type { WikidataImport } from "./wikidata-import.ts";
import {
  FooterCache,
  lookupFacts,
  lookupNames,
  namesManifest,
  lookupRecords,
  lookupVectors,
  MANIFEST_KEY,
  parseManifest,
  bucketBlocks,
  bucketRanges,
  ReadTimes,
  type BlockReader,
  type Manifest,
  manifestVersion,
} from "./storage.ts";

/** Path prefix the Worker serves under on the shared API host. */
export const BASE_PATH = "/catalog";

/** Path of the sign-in route, the one POST route that takes no token. */
export const SESSION_PATH = `${BASE_PATH}/v1/session`;

/** Path of the batched lookup. */
export const LOOKUP_PATH = `${BASE_PATH}/v1/lookup`;

/** Path of autocomplete requests. */
export const NAMES_PATH = `${BASE_PATH}/v1/names`;

/** Path of the lists of podcasts that changed. */
export const CHANGED_PATH = `${BASE_PATH}/v1/podcasts/changed`;

/** Path of a podcast's episodes. */
export const EPISODES_PATH = `${BASE_PATH}/v1/podcasts/episodes`;

/** Path of the search over podcast episodes. */
export const EPISODE_SEARCH_PATH = `${BASE_PATH}/v1/podcasts/episodes/search`;

/** Path of the opt-in search over released podcast passages. */
export const MOMENT_SEARCH_PATH = `${BASE_PATH}/v1/podcasts/moments/search`;

/** Path of the podcasts most like one. */
export const SIMILAR_PODCASTS_PATH = `${BASE_PATH}/v1/podcasts/similar`;

/** Path of the search over podcasts. */
export const PODCAST_SEARCH_PATH = `${BASE_PATH}/v1/podcasts/search`;

/** Path for explicit public field intersections. */
export const FIELD_PATH = `${BASE_PATH}/v1/fields`;

/** Path of the records route. */
export const RECORDS_PATH = `${BASE_PATH}/v1/records`;

/** Path of the vectors route. */
export const VECTORS_PATH = `${BASE_PATH}/v1/vectors`;

/** Path of the Wikidata facts route. */
export const FACTS_PATH = `${BASE_PATH}/v1/facts`;

/** Path of the search by words and meaning. */
export const SEARCH_PATH = `${BASE_PATH}/v1/search`;

/** Path of the MCP endpoint. */
export const MCP_PATH = `${BASE_PATH}/mcp`;

/** Path of contributor key registration, a POST route that takes no token. */
export const KEYS_PATH = `${BASE_PATH}/v1/keys`;

/** Path of fingerprint offers, signed by a registered key. */
export const OFFER_PATH = `${BASE_PATH}/v1/fingerprints/offer`;

/** Path of fingerprint uploads, signed by a registered key. */
export const PRINTS_PATH = `${BASE_PATH}/v1/fingerprints`;

/** Path of edition claims, signed by a registered key. */
export const CLAIMS_PATH = `${BASE_PATH}/v1/claims`;

/** Path of the route that takes Apple Podcasts numbers (apple-claim.ts). */
export const APPLE_PATH = `${BASE_PATH}/v1/podcasts/apple`;

/** Path of the lookup of published prints by digest prefix. */
export const PRINT_LOOKUP_PATH = `${BASE_PATH}/v1/fingerprints/lookup`;

/** Path of the match of a clip of audio against the published prints. */
export const MATCH_PATH = `${BASE_PATH}/v1/fingerprints/match`;

/** The cron in wrangler.toml that runs the fingerprint fold, every hour. */
export const FOLD_CRON = "17 * * * *";

/**
 * The cron in wrangler.toml that runs the fold of edition claims, every hour
 * in an invocation of its own: either fold may use up what one is given.
 */
export const CLAIM_CRON = "47 * * * *";

/**
 * The cron that merges layers of the published fingerprint set between
 * folds, as wrangler.toml spells it: every ten minutes from 2 past.
 */
export const MERGE_CRON = "2-52/10 * * * *";

/** The daily cron that looks for a new Podcast Index export (podcast-import.ts), as wrangler.toml writes it. */
export const PODCAST_CRON = "20 3 * * *";

/** The daily cron that builds the month's episode search (episode-import.ts), as wrangler.toml writes it. */
export const EPISODE_CRON = `${EPISODE_MINUTE % 60} ${Math.floor(EPISODE_MINUTE / 60)} * * *`;

/** The cron that starts an hour's podcast feed checks (feed-runs.ts), as wrangler.toml writes it. */
export const FEED_CRON = "5 * * * *";

/** wrangler.toml's cron that looks for a new Open Library dump (ol-schedule.ts). */
export const OPEN_LIBRARY_CRON = "41 5 * * *";

/** wrangler.toml's cron that looks for files nothing uses any more (cleanup.ts). */
export const CLEANUP_CRON = "23 3 * * *";

/**
 * The cron that joins Wikidata to newer catalog files and imports LibriVox,
 * when either is due; after OPEN_LIBRARY_CRON, and long before the full
 * Wikidata pass of the next day could start.
 */
export const JOIN_CRON = "11 7 * * *";

/** Seconds a manifest is trusted before it is read again. */
const MANIFEST_TTL = 300;

/** A rate-limiting binding. */
export interface RateLimiter {
  /** Counts one request against a key; success is false once over the limit. */
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

/** The Worker that turns search words into a vector (tools/search-words, `SearchWords`). */
export interface SearchWordsService {
  /** The words' vector and the model that made it, or why there is none. */
  vector(
    text: string,
  ): Promise<
    | { ok: true; model: string; revision: string; vector: Float32Array }
    | { ok: false; reason: string }
  >;
}

/** The Worker's bindings. */
export interface Env extends BucketEnv {
  /** An immutable book set pinned by manifest SHA-256. Unset uses the legacy path. */
  readonly BOOK_SEARCH?: string;
  /** Read-only catalog and episode set pin. Suspends podcast jobs while set. */
  readonly PODCAST_RELEASE?: string;
  /** Optional immutable display pages bound to this release, used only by our private RPC. */
  readonly PODCAST_DETAILS?: string;
  /** Selected public metadata releases, one per collection. */
  readonly FIELD_GENERATIONS?: Partial<Record<Collection, string | FieldRelease>>;
  /** Selected private title index. */
  readonly TITLE_INDEX?: string;
  /** The token signing secret, at least 32 characters. */
  readonly TOKEN_SECRET: string;
  /** Rate limit for basic tokens. */
  readonly LIMIT_BASIC: RateLimiter;
  /** Rate limit for contributor tokens. */
  readonly LIMIT_CONTRIBUTOR: RateLimiter;
  /** Rate limit for steward tokens. */
  readonly LIMIT_STEWARD: RateLimiter;
  /** Makes a search's vector; without it a search compares words only. */
  readonly SEARCH_WORDS?: SearchWordsService;
  /** Verified routing manifest pin. Absent keeps the existing single-generation path. */
  readonly SEARCH_ROUTING?: string;
  /** Opt into bounded whole-cluster cache fills for book search. */
  readonly ALIGN_BOOK_CLUSTERS?: string;
  /** The Wikidata import's object, bound where the import is deployed. */
  readonly WIKIDATA_IMPORT?: DurableObjectNamespace<WikidataImport>;
  /** The LibriVox import's object; likewise. */
  readonly LIBRIVOX_IMPORT?: DurableObjectNamespace<LibrivoxImport>;
  /** The Podcast Index import's object, bound where the import is deployed. */
  readonly PODCAST_IMPORT?: DurableObjectNamespace<PodcastImport>;
  /** The daily build of the episode search, bound where Containers are deployed. */
  readonly EPISODE_SEARCH?: DurableObjectNamespace<EpisodeSearch>;
  /**
   * The sources whose scheduled import may start, separated by commas
   * (import-switch.ts). Unset or empty, none does.
   */
  readonly SCHEDULED_IMPORTS?: string;
  /**
   * `delete` lets the daily cleanup delete the files it finds unused
   * (cleanup.ts). Unset, empty or `report`, it only logs them.
   */
  readonly CLEANUP?: string;
  /** The Open Library import (import-workflow.ts), bound where it is deployed. */
  readonly OL_IMPORT?: Workflow;
  /** The embedding of changed works (embed-workflow.ts), bound where it is deployed. */
  readonly EMBEDDING?: Workflow;
  /** The Worker that embeds texts; without it no embedding starts. */
  readonly TEXT_VECTORS?: TextVectorsService;
  /**
   * The intake database (migrations/), bound where contributions are
   * taken. Without it the contribution routes answer 503.
   */
  readonly INTAKE?: D1Database;
  /** Embeds texts in a Container (text-embedder.ts), bound where it is deployed. */
  readonly TEXT_EMBEDDER?: DurableObjectNamespace<TextEmbedder>;
  /** Files of new shows and episodes to embed (embed-queue.ts), bound where the checks are deployed. */
  readonly EMBED_QUEUE?: Queue<EmbedMessage>;
  /** Files of episodes whose transcripts are to be read, bound likewise. */
  readonly TRANSCRIPT_QUEUE?: Queue<TranscriptMessage>;
  /** The podcast feed checks, bound where they are deployed. */
  readonly PODCAST_FEEDS?: Workflow<FeedRun>;
  /** What the feeds' hubs say between two runs, bound where the checks are deployed. */
  readonly PODCAST_NOTICES?: DurableObjectNamespace<PodcastNotices>;
  /** The claims object, which also keeps the fold's lease; bound where imports or the fold run. */
  readonly CLAIMS?: DurableObjectNamespace<CatalogClaims>;
}

/** The Wikidata dump each scheduled run reads. */
export const WIKIDATA_DUMP_URL =
  "https://dumps.wikimedia.org/wikidatawiki/entities/latest-all.json.gz";

/**
 * The facts generation a scheduled run writes.
 *
 * @param time - The run's scheduled time, milliseconds since the epoch.
 * @returns `wd-YYYY-MM-DD` in UTC.
 */
export function wikidataGeneration(time: number): string {
  return `wd-${new Date(time).toISOString().slice(0, 10)}`;
}

/** What a request handler needs besides the bindings; tests replace it. */
export interface Deps {
  /** Public artwork, missing listing fields and recent episodes for private podcast reads only. */
  readonly artwork?: ArtworkLookup;
  /** Recent title source validations in the private, per-location cache. */
  readonly titles?: ReturnType<typeof titleChecks>;
  /** Both podcast manifests verified together for this request. */
  readonly podcastPair?: () => Promise<PodcastPair | undefined>;
  /** Timings for one HTTP response. Never retained across requests. */
  readonly times?: ReadTimes;
  /** The catalog bucket, for manifests. */
  readonly bucket: CatalogBucket;
  /** Reads file blocks. */
  readonly readBlock: BlockReader;
  /** Reads file ranges, for the search files. */
  readonly readRange: RangeReader;
  /** Current time, whole seconds since the Unix epoch. */
  readonly now: () => number;
}

/** Headers on every response. */
const SECURITY_HEADERS: Readonly<Record<string, string>> = {
  "content-security-policy": "default-src 'none'; frame-ancestors 'none'",
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
  "cache-control": "no-store",
};

/**
 * A plain-text response with the security headers.
 *
 * @param body - Response text.
 * @param status - HTTP status.
 * @param extra - More headers.
 * @returns The response.
 */
function reply(body: string, status: number, extra: Record<string, string> = {}): Response {
  return new Response(body, {
    status,
    headers: { "content-type": "text/plain; charset=utf-8", ...SECURITY_HEADERS, ...extra },
  });
}

/**
 * A JSON response with the security headers.
 *
 * @param value - The body.
 * @param status - HTTP status.
 * @returns The response.
 */
function json(value: unknown, status: number): Response {
  return new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json", ...SECURITY_HEADERS },
  });
}

/**
 * Bytes as lowercase hex.
 *
 * @param bytes - The bytes.
 * @returns The hex text.
 */
function hex(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) out += byte.toString(16).padStart(2, "0");
  return out;
}

/** Search, discovery and the MCP interface share a per-key burst budget. */
const SEARCH_ROUTES = new Set([
  SEARCH_PATH,
  FIELD_PATH,
  PODCAST_SEARCH_PATH,
  EPISODE_SEARCH_PATH,
  MOMENT_SEARCH_PATH,
  SIMILAR_PODCASTS_PATH,
  NAMES_PATH,
  MCP_PATH,
]);
const capacity = new SearchCapacity();

/** The rate limit each tier counts against. */
const LIMITS: Readonly<Record<Tier, (env: Env) => RateLimiter>> = {
  basic: (env) => env.LIMIT_BASIC,
  contributor: (env) => env.LIMIT_CONTRIBUTOR,
  steward: (env) => env.LIMIT_STEWARD,
};

/** Signing keys imported in this isolate, by secret. */
const secrets = new Map<string, Promise<CryptoKey>>();

/**
 * The token signing key, imported once per isolate and secret.
 *
 * @param env - Bindings.
 * @returns The HMAC key.
 * @throws RangeError when the secret is shorter than 32 characters.
 */
function signingKey(env: Env): Promise<CryptoKey> {
  let secret = secrets.get(env.TOKEN_SECRET);
  if (secret === undefined) {
    secret = importSecret(env.TOKEN_SECRET);
    secrets.set(env.TOKEN_SECRET, secret);
  }
  return secret;
}

/** Footers parsed in this isolate. */
const footers = new FooterCache();

/** The LibriVox manifest last read, and when. */
let librivoxCache: { manifest: LibrivoxManifest | undefined; at: number } | undefined;

/**
 * The live LibriVox manifest, read again after MANIFEST_TTL seconds.
 *
 * @param bucket - The catalog bucket.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveLibrivoxManifest(
  bucket: CatalogBucket,
  now: number,
): Promise<LibrivoxManifest | undefined> {
  if (librivoxCache !== undefined && now - librivoxCache.at < MANIFEST_TTL)
    return librivoxCache.manifest;
  let manifest: LibrivoxManifest | undefined;
  const bytes = await bucket.get(LIBRIVOX_MANIFEST_KEY);
  if (bytes !== undefined) {
    try {
      manifest = parseLibrivoxManifest(JSON.parse(new TextDecoder().decode(bytes)));
    } catch {
      manifest = undefined;
    }
  }
  librivoxCache = { manifest, at: now };
  return manifest;
}

/** The manifest last read, and when. */
let manifestCache: { manifest: Manifest | undefined; at: number } | undefined;

/**
 * The live manifest, read again after MANIFEST_TTL seconds.
 *
 * @param bucket - The catalog bucket.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed;
 *   either answer is kept for MANIFEST_TTL seconds, so a missing manifest
 *   does not cost a bucket read per request.
 */
async function liveManifest(bucket: CatalogBucket, now: number): Promise<Manifest | undefined> {
  if (manifestCache !== undefined && now - manifestCache.at < MANIFEST_TTL)
    return manifestCache.manifest;
  const manifest = await readManifest(bucket);
  manifestCache = { manifest, at: now };
  return manifest;
}

/** The vector manifest last read, and when. */
let vectorCache: { manifest: VectorManifest | undefined; at: number } | undefined;

/**
 * The live vector manifest, read again after MANIFEST_TTL seconds.
 *
 * @param bucket - The catalog bucket.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveVectorManifest(
  bucket: CatalogBucket,
  now: number,
): Promise<VectorManifest | undefined> {
  if (vectorCache !== undefined && now - vectorCache.at < MANIFEST_TTL) return vectorCache.manifest;
  let manifest: VectorManifest | undefined;
  const bytes = await bucket.get(VECTOR_MANIFEST_KEY);
  if (bytes !== undefined) {
    try {
      manifest = parseVectorManifest(JSON.parse(new TextDecoder().decode(bytes)));
    } catch {
      manifest = undefined;
    }
  }
  vectorCache = { manifest, at: now };
  return manifest;
}

/** The search manifest last read, and when. */
let searchCache:
  | { root: string; centers: CenterCache; manifest: SearchManifest | undefined; at: number }
  | undefined;

/**
 * The live search manifest, read again after MANIFEST_TTL seconds.
 *
 * @param digest - Optional deployment pin. Clients cannot choose the root.
 *
 * @param bucket - The catalog bucket.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveSearchManifest(bucket: CatalogBucket, now: number, digest: string | undefined) {
  if (digest && !/^[0-9a-f]{64}$/.test(digest)) return undefined;
  const root = digest ? "book-search/v1/" + digest + "/" : "";
  if (searchCache?.root === root && now - searchCache.at < MANIFEST_TTL) return searchCache;
  const bytes = await bucket.get(root + SEARCH_MANIFEST_KEY);
  let manifest: SearchManifest | undefined;
  if (bytes !== undefined && bytes.length <= 16384) {
    if (digest) {
      const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(bytes)));
      if (Array.from(hash, (b) => b.toString(16).padStart(2, "0")).join("") !== digest)
        return undefined;
    }
    try {
      manifest = parseSearchManifest(JSON.parse(new TextDecoder().decode(bytes)));
    } catch {
      manifest = undefined;
    }
  }
  const centers = searchCache?.root === root ? searchCache.centers : new CenterCache();
  searchCache = { root, manifest, centers, at: now };
  return searchCache;
}

/** The facts manifest last read, and when. */
let factCache: { manifest: FactManifest | undefined; at: number } | undefined;

/**
 * The live Wikidata facts manifest, read again after MANIFEST_TTL seconds.
 *
 * @param bucket - The catalog bucket.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveFactManifest(
  bucket: CatalogBucket,
  now: number,
): Promise<FactManifest | undefined> {
  if (factCache !== undefined && now - factCache.at < MANIFEST_TTL) return factCache.manifest;
  let manifest: FactManifest | undefined;
  const bytes = await bucket.get(FACTS_MANIFEST_KEY);
  if (bytes !== undefined) {
    try {
      manifest = parseFactManifest(JSON.parse(new TextDecoder().decode(bytes)));
    } catch {
      manifest = undefined;
    }
  }
  factCache = { manifest, at: now };
  return manifest;
}

/** The fingerprint manifest last read, and when. */
let fingerprintCache: { manifest: FingerprintManifest | undefined; at: number } | undefined;

/**
 * The live fingerprint manifest, read again after MANIFEST_TTL seconds.
 *
 * @param bucket - The catalog bucket.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveFingerprintManifest(
  bucket: CatalogBucket,
  now: number,
): Promise<FingerprintManifest | undefined> {
  if (fingerprintCache !== undefined && now - fingerprintCache.at < MANIFEST_TTL)
    return fingerprintCache.manifest;
  let manifest: FingerprintManifest | undefined;
  const bytes = await bucket.get(FINGERPRINT_MANIFEST_KEY);
  if (bytes !== undefined) {
    try {
      manifest = parseFingerprintManifest(JSON.parse(new TextDecoder().decode(bytes)));
    } catch {
      manifest = undefined;
    }
  }
  fingerprintCache = { manifest, at: now };
  return manifest;
}

/** The manifest of contributed files last read, and when. */
let claimCache: { manifest: ClaimManifest | undefined; at: number } | undefined;

/**
 * The live manifest of contributed files, read again after MANIFEST_TTL
 * seconds.
 *
 * @param bucket - The catalog bucket.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveClaimManifest(
  bucket: CatalogBucket,
  now: number,
): Promise<ClaimManifest | undefined> {
  if (claimCache !== undefined && now - claimCache.at < MANIFEST_TTL) return claimCache.manifest;
  let manifest: ClaimManifest | undefined;
  const bytes = await bucket.get(CLAIMS_MANIFEST_KEY);
  if (bytes !== undefined) {
    try {
      manifest = parseClaimManifest(JSON.parse(new TextDecoder().decode(bytes)));
    } catch {
      manifest = undefined;
    }
  }
  claimCache = { manifest, at: now };
  return manifest;
}

/** The podcast manifest last read, and when. */
let podcastCache: { manifest: PodcastManifest | undefined; at: number } | undefined;

/**
 * The live podcast manifest, read again after MANIFEST_TTL seconds.
 *
 * @param deps - The request readers and optional paired release.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function livePodcastManifest(deps: Deps, now: number): Promise<PodcastManifest | undefined> {
  if (deps.podcastPair) return (await deps.podcastPair())?.catalog;
  const { bucket } = deps;
  if (podcastCache !== undefined && now - podcastCache.at < MANIFEST_TTL)
    return podcastCache.manifest;
  let manifest: PodcastManifest | undefined;
  const bytes = await bucket.get(PODCAST_MANIFEST_KEY);
  if (bytes !== undefined) {
    try {
      manifest = parsePodcastManifest(JSON.parse(new TextDecoder().decode(bytes)));
    } catch {
      manifest = undefined;
    }
  }
  podcastCache = { manifest, at: now };
  return manifest;
}

/**
 * The other sources' record files, read beside Open Library's.
 *
 * @param wikidata - The live Wikidata manifest.
 * @param librivox - The live LibriVox manifest.
 * @param contributed - The live manifest of contributed files.
 * @param podcasts - The live podcast manifest; left out where only books are read.
 * @returns Each source's files.
 */
function recordLayers(
  wikidata: FactManifest | undefined,
  librivox: LibrivoxManifest | undefined,
  contributed: ClaimManifest | undefined,
  podcasts?: PodcastManifest,
): (readonly NameFile[])[] {
  return [wikidata?.records, librivox?.records, contributed?.records, podcasts?.records].filter(
    (files) => files !== undefined,
  );
}

/**
 * Bytes as base64.
 *
 * @param bytes - The bytes.
 * @returns Standard base64 with padding.
 */
function base64(bytes: Uint8Array): string {
  let text = "";
  for (const b of bytes) text += String.fromCharCode(b);
  return btoa(text);
}

/**
 * Reads and validates the manifest.
 *
 * @param bucket - The catalog bucket.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function readManifest(bucket: CatalogBucket): Promise<Manifest | undefined> {
  const bytes = await bucket.get(MANIFEST_KEY);
  if (bytes === undefined) return undefined;
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return undefined;
  }
  return parseManifest(parsed);
}

/** The directory of the most recently used title snapshot in this isolate. */
const titleMaps = new TitleMapCache();

/**
 * Answers a batched lookup.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The response.
 */
async function lookup(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const body = await authorizedBody(request, env, now, MAX_BODY);
  if (body instanceof Response) return body;
  const parsed = parseLookupRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const prefix =
    parsed.request.prefixes.length === 1 &&
    request.headers.get("x-catalog-view") === "titles" &&
    env.TITLE_INDEX
      ? parsed.request.prefixes[0]
      : undefined;
  // Never override a fresher local source with another isolate's earlier validation.
  const cold = [manifestCache, factCache, librivoxCache].every(
    (entry) => !entry || now - entry.at >= MANIFEST_TTL,
  );
  const checked =
    cold && prefix !== undefined && env.TITLE_INDEX
      ? await deps.titles?.match(env.TITLE_INDEX, now)
      : undefined;
  if (checked && prefix !== undefined && env.TITLE_INDEX) {
    const page = await readTitles(
      env.TITLE_INDEX,
      formatPrefix(prefix),
      checked,
      deps.readRange,
      titleMaps,
    );
    if (page !== undefined) return json(page, 200);
  }
  // An absent source is a valid snapshot input. A failed read (null) must bypass the view.
  const [manifest, wikidata, librivox, claims, shows] = await Promise.all([
    liveManifest(deps.bucket, now),
    prefix === undefined || checked ? null : liveFactManifest(deps.bucket, now).catch(() => null),
    prefix === undefined || checked
      ? null
      : liveLibrivoxManifest(deps.bucket, now).catch(() => null),
    prefix === undefined ? liveClaimManifest(deps.bucket, now) : undefined,
    prefix === undefined ? livePodcastManifest(deps, now) : undefined,
  ]);
  if (manifest === undefined) return reply("catalog not loaded\n", 503);
  if (prefix !== undefined && wikidata !== null && librivox !== null) {
    const generation = manifestVersion(manifest);
    const root = await titleRoot(generation, wikidata?.generation, librivox?.generation);
    if (env.TITLE_INDEX === root) {
      if (
        cold &&
        manifestCache?.manifest === manifest &&
        factCache &&
        factCache.manifest === wikidata &&
        librivoxCache &&
        librivoxCache.manifest === librivox
      ) {
        deps.titles?.remember(
          root,
          now,
          Math.min(manifestCache.at, factCache.at, librivoxCache.at),
          generation,
          wikidata?.generation,
          librivox?.generation,
        );
      }
      const page = await readTitles(
        root,
        formatPrefix(prefix),
        generation,
        deps.readRange,
        titleMaps,
      );
      if (page !== undefined) return json(page, 200);
    }
  }
  const [contributed, podcasts] =
    prefix === undefined
      ? [claims, shows]
      : await Promise.all([liveClaimManifest(deps.bucket, now), livePodcastManifest(deps, now)]);
  const results = await lookupIdentifiers(
    parsed.request.prefixes,
    manifest,
    [contributed?.index ?? [], podcasts?.index ?? []],
    deps.readBlock,
    footers,
  );
  const rows: Record<string, [string, number, string][]> = {};
  for (const [prefix, found] of results)
    rows[formatPrefix(prefix)] = found.map((r) => [hex(r.key), r.scheme, hex(r.cid)]);
  return json({ generation: manifestVersion(manifest), rows }, 200);
}

/**
 * Answers a batch of record reads: the body is a lookup body whose
 * prefixes are the first 20 bits of catalog ids.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The response: the records under each prefix.
 */
async function records(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const body = await authorizedBody(request, env, now, MAX_BODY);
  if (body instanceof Response) return body;
  const parsed = parseLookupRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  // Beside the catalog's own, the other sources' rows of the records, when
  // their imports have published any.
  const [manifest, wikidata, librivox, contributed, podcasts] = await Promise.all([
    liveManifest(deps.bucket, now),
    liveFactManifest(deps.bucket, now),
    liveLibrivoxManifest(deps.bucket, now),
    liveClaimManifest(deps.bucket, now),
    livePodcastManifest(deps, now),
  ]);
  if (manifest === undefined) return reply("catalog not loaded\n", 503);
  const sources = {
    ...(wikidata === undefined ? {} : { wikidata: wikidata.generation }),
    ...(librivox === undefined ? {} : { librivox: librivox.generation }),
    ...(contributed === undefined ? {} : { contributed: String(contributed.sequence) }),
    ...(podcasts === undefined ? {} : { podcastindex: podcasts.export }),
  };
  const results = await lookupRecords(
    parsed.request.prefixes,
    manifest,
    deps.readBlock,
    footers,
    recordLayers(wikidata, librivox, contributed, podcasts),
  );
  const out: Record<string, RecordAnswer[]> = {};
  const truncated: string[] = [];
  for (const [prefix, found] of results) {
    out[formatPrefix(prefix)] = found.records.map(displayRecord);
    if (found.truncated) truncated.push(formatPrefix(prefix));
  }
  return json(
    {
      generation: manifestVersion(manifest),
      ...(Object.keys(sources).length === 0 ? {} : { sources }),
      records: out,
      truncated,
    },
    200,
  );
}

/**
 * Answers a batch of Wikidata facts reads: the body is a lookup body, and
 * the prefixes are the same 20-bit index key prefixes the lookup takes.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The response: the facts under each prefix.
 */
async function facts(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const body = await authorizedBody(request, env, now, MAX_BODY);
  if (body instanceof Response) return body;
  const parsed = parseLookupRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const manifest = await liveFactManifest(deps.bucket, now);
  if (manifest === undefined) return reply("facts not loaded\n", 503);
  const results = await lookupFacts(parsed.request.prefixes, manifest, deps.readBlock, footers);
  const out: Record<string, FactAnswer[]> = {};
  const truncated: string[] = [];
  for (const [prefix, found] of results) {
    out[formatPrefix(prefix)] = found.facts;
    if (found.truncated) truncated.push(formatPrefix(prefix));
  }
  return json({ generation: manifest.generation, facts: out, truncated }, 200);
}

/**
 * Answers a batch of vector reads: one model and the first 20 bits of
 * work ids. Each vector comes back as the work's id, its int8 bytes in
 * base64 and the scale that turns them back into floats. The answer states
 * the text format and model revision the manifest gives, or null.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The response: the model's vectors under each prefix.
 */
async function vectors(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const body = await authorizedBody(request, env, now, MAX_VECTOR_BODY);
  if (body instanceof Response) return body;
  const parsed = parseVectorRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const manifest = await liveVectorManifest(deps.bucket, now);
  if (manifest === undefined) return reply("vectors not loaded\n", 503);
  // Own properties only: a model named like an Object member is unknown.
  const model = Object.hasOwn(manifest.models, parsed.request.model)
    ? manifest.models[parsed.request.model]
    : undefined;
  if (model === undefined) return json({ error: "model" }, 404);
  const results = await lookupVectors(parsed.request.prefixes, model, deps.readBlock, footers);
  const out: Record<string, [string, string, number][]> = {};
  const truncated: string[] = [];
  for (const [prefix, found] of results) {
    out[formatPrefix(prefix)] = found.vectors.map((v) => [
      formatId({ kind: "work", bytes: keyBytes(v.key) }),
      base64(new Uint8Array(v.vector.buffer, v.vector.byteOffset, v.vector.length)),
      v.scale,
    ]);
    if (found.truncated) truncated.push(formatPrefix(prefix));
  }
  return json(
    {
      generation: manifest.generation,
      model: parsed.request.model,
      dims: model.dims,
      text_format: model.textFormat ?? null,
      revision: model.revision ?? null,
      vectors: out,
      truncated,
    },
    200,
  );
}

/** Vector deadline for a single search generation and podcast queries, in milliseconds. */
const VECTOR_MS = 1500;
/** Allow a concurrent routed book request to start an additional model isolate. */
const ROUTED_VECTOR_MS = 2500;

/**
 * A search's vector.
 *
 * @param text - The search.
 * @param service - The Worker that makes it, where one is bound.
 * @param deadline - Maximum time for model loading and inference, in milliseconds.
 * @returns The vector, or undefined when there is none in time: a search
 *   by words is better than no answer.
 */
async function searchVector(
  text: string,
  service: SearchWordsService | undefined,
  deadline = VECTOR_MS,
): Promise<SearchVector | undefined> {
  if (service === undefined) return undefined;
  try {
    const made = await inTime(service.vector(text), deadline);
    return made?.ok === true ? { revision: made.revision, vector: made.vector } : undefined;
  } catch {
    // The error could quote the search, so only the fact is logged.
    console.warn("search words: no vector");
    return undefined;
  }
}

/**
 * Searches the live search set.
 *
 * @param text - The search, already checked.
 * @param limit - Most works wanted.
 * @param env - Bindings.
 * @param deps - Bucket, range reader and clock.
 * @param filters - Required field terms, if any.
 * @param options - Optional intent supplied by a service binding.
 * @returns The works found, or undefined while no search set is published.
 */
async function searchLive(
  text: string,
  limit: number,
  env: Pick<
    Env,
    "SEARCH_WORDS" | "ALIGN_BOOK_CLUSTERS" | "BOOK_SEARCH" | "FIELD_GENERATIONS" | "SEARCH_ROUTING"
  >,
  deps: Deps,
  filters: readonly string[] = [],
  options?: BookSearchOptions,
): Promise<Found | undefined> {
  const started = Date.now();
  try {
    const pin = env.SEARCH_ROUTING;
    const live = pin
      ? undefined
      : await liveSearchManifest(deps.bucket, deps.now(), env.BOOK_SEARCH);
    const manifest = live?.manifest;
    const sources: BookSources = {
      fields: env.FIELD_GENERATIONS?.work,
      ...(pin === PLOT_ROUTING && env.FIELD_GENERATIONS?.work === "public-ol-w-1"
        ? { plot: searchPlots }
        : {}),
      read: deps.readRange,
      maps: fieldMaps,
      vector: (words) => {
        const then = Date.now();
        return searchVector(words, env.SEARCH_WORDS, pin ? ROUTED_VECTOR_MS : VECTOR_MS).finally(
          () => {
            if (deps.times) deps.times.embedding = Date.now() - then;
          },
        );
      },
      retrieve: pin
        ? (words, wanted, vector, read) =>
            routedSearch(
              words,
              wanted,
              vector,
              pin,
              read,
              undefined,
              env.ALIGN_BOOK_CLUSTERS === "on",
            )
        : manifest && live
          ? (words, wanted, vector, read) =>
              searchBooks(words, wanted, vector, {
                manifest,
                readRange: (path, offset, length, size) =>
                  read(live.root + path, offset, length, size),
                centers: live.centers,
                alignClusters: env.ALIGN_BOOK_CLUSTERS === "on",
              })
          : undefined,
    };
    return await unifiedSearch(text, limit, filters, sources, options);
  } catch {
    // Missing or damaged evidence must never silently remove a filter.
    return undefined;
  } finally {
    if (deps.times) deps.times.retrieval = Date.now() - started;
  }
}

/**
 * Answers a search.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Bucket, range reader and clock.
 * @returns The response: the works, best first.
 */
async function search(request: Request, env: Env, deps: Deps): Promise<Response> {
  const body = await authorizedBody(request, env, deps.now(), MAX_SEARCH_BODY);
  if (body instanceof Response) return body;
  const parsed = parseBookRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const found = await searchLive(
    parsed.request.text,
    parsed.request.limit,
    env,
    deps,
    parsed.filters,
  );
  return found === undefined ? reply("search not loaded\n", 503) : json({ ...found }, 200);
}

/** Completed immutable directory maps for public metadata. */
const fieldMaps = new FieldMaps();

/** Run only authenticated, explicit searches. No implicit conversion of private lookups. */
async function fields(request: Request, env: Env, deps: Deps): Promise<Response> {
  const body = await authorizedBody(request, env, deps.now(), MAX_SEARCH_BODY);
  if (body instanceof Response) return body;
  const query = parseFields(body);
  if (!query) return json({ error: "invalid_filters" }, 400);
  const generation = env.FIELD_GENERATIONS?.[query.collection];
  if (!generation) return json({ error: "not_loaded" }, 503);
  try {
    if (
      (query.collection === "show" || query.collection === "episode") &&
      deps.podcastPair &&
      !(await deps.podcastPair())
    )
      return json({ error: "not_loaded" }, 503);
    const found = await verifiedFields(query, generation, deps.readRange, fieldMaps);
    return found ? json(found, 200) : json({ error: "invalid_cursor" }, 400);
  } catch {
    return json({ error: "unavailable" }, 503);
  }
}

/** What this isolate keeps of the episodes' sets. */
const episodeCache = new SetCache();

/** What this isolate keeps of the shows' set. */
const showCache = new SetCache();

/** The same of the set of what shows are like. */
const alikeCache = new SetCache();

/** The manifest of the episodes' sets last read, and when. */
let setsCache: { sets: EpisodeSets | undefined; at: number } | undefined;

/**
 * The live sets of episodes, read again after MANIFEST_TTL seconds.
 *
 * @param deps - The request readers and optional paired release.
 * @param now - Current time in seconds.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveEpisodeSets(deps: Deps, now: number): Promise<EpisodeSets | undefined> {
  if (deps.podcastPair) return (await deps.podcastPair())?.search;
  const { bucket } = deps;
  if (setsCache !== undefined && now - setsCache.at < MANIFEST_TTL) return setsCache.sets;
  const sets = await publishedSets(bucket).catch((error: unknown) => {
    // A malformed manifest is no search; a bucket that failed is an error.
    if (error instanceof SyntaxError || error instanceof MalformedSets) return undefined;
    throw error;
  });
  setsCache = { sets, at: now };
  return sets;
}

/**
 * Makes the handler of a search over podcasts or their episodes. What was
 * searched for is never logged.
 *
 * @param find - Searches the live sets; undefined when none of them is what
 *   it searches.
 * @returns The handler: it answers what was found, best first, or 503.
 */
function podcastSearch(
  find: (
    { text, limit }: SearchRequest,
    vector: Promise<SearchVector | undefined>,
    sets: readonly EpisodeSet[],
    readRange: RangeReader,
    pair?: PodcastPair,
  ) => Promise<FoundEpisodes | FoundPodcasts> | undefined,
): (request: Request, env: Env, deps: Deps) => Promise<Response> {
  return async (request, env, deps) => {
    const body = await authorizedBody(request, env, deps.now(), MAX_SEARCH_BODY);
    if (body instanceof Response) return body;
    const parsed = parseSearchRequest(body);
    if (!parsed.ok) return json({ error: parsed.reason }, 400);
    const live = await liveEpisodeSets(deps, deps.now());
    if (!live) return reply("search not loaded\n", 503);
    const started = Date.now();
    const vector = searchVector(parsed.request.text, env.SEARCH_WORDS).finally(() => {
      if (deps.times) deps.times.embedding = Date.now() - started;
    });
    const found = await find(
      parsed.request,
      vector,
      live.sets,
      deps.readRange,
      await deps.podcastPair?.(),
    );
    if (deps.times) deps.times.retrieval = Date.now() - started;
    return found === undefined ? reply("search not loaded\n", 503) : json({ ...found }, 200);
  };
}

/** Answers a search over podcast episodes. */
const findEpisodes: Parameters<typeof podcastSearch>[0] = (
  { text, limit },
  vector,
  sets,
  readRange,
  pair,
) => {
  const episodes = sets.filter(({ name }) => ofEpisodes(name));
  if (episodes.length === 0) return undefined;
  return searchEpisodes(text, limit, vector, episodes, readRange, pair?.episodes ?? episodeCache);
};
const episodeSearch = podcastSearch(findEpisodes);

/**
 * Searches only explicitly released passages. Check both manifests afresh
 * so a withdrawal takes effect without waiting for an isolate's cache.
 *
 * @param request - Same authenticated request as for episodes.
 * @param env - Bindings.
 * @param deps - Bucket, range reader and clock.
 * @returns Public episode keys and authorized cue starts, or 503 when unavailable.
 */
async function momentSearch(request: Request, env: Env, deps: Deps): Promise<Response> {
  const body = await authorizedBody(request, env, deps.now(), MAX_SEARCH_BODY);
  if (body instanceof Response) return body;
  const parsed = parseSearchRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const unavailable = (): Response => reply("search not loaded\n", 503);
  const bytes = await deps.bucket.get(MOMENTS_KEY);
  if (bytes === undefined || bytes.length > 16 * 1024) return unavailable();
  try {
    const sets = deps.podcastPair
      ? (await deps.podcastPair())?.search
      : await publishedSets(deps.bucket);
    if (sets === undefined) return unavailable();
    const manifest = parseMomentManifest(JSON.parse(new TextDecoder().decode(bytes)), sets.sets);
    if (manifest === undefined) return unavailable();
    const { text, limit } = parsed.request;
    const vector = await searchVector(text, env.SEARCH_WORDS);
    const moments = await searchMoments(manifest, vector, limit, deps.readRange);
    return moments === undefined ? unavailable() : json({ moments, meaning: true }, 200);
  } catch (error) {
    if (error instanceof SyntaxError || error instanceof MalformedSets) return unavailable();
    throw error;
  }
}

/** Answers a search over podcasts. */
const findShows: Parameters<typeof podcastSearch>[0] = (
  { text, limit },
  vector,
  sets,
  readRange,
  pair,
) => {
  const set = sets.find(({ name }) => name === SHOWS_SET);
  if (set === undefined) return undefined;
  return searchPodcasts(text, limit, vector, set, readRange, pair?.shows ?? showCache);
};
const showSearch = podcastSearch(findShows);

/**
 * Answers the podcasts most like one. Which one is never logged.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Bucket, readers and clock.
 * @returns The response; 404 for a show the catalog does not list, and 503
 *   for one that is in no search set yet.
 */
async function similarShows(request: Request, env: Env, deps: Deps): Promise<Response> {
  const body = await authorizedBody(request, env, deps.now(), MAX_SIMILAR_BODY);
  if (body instanceof Response) return body;
  const asked = parseSimilarRequest(body);
  if (asked === undefined)
    return json(
      { error: 'expected {"show": <number>} or {"key": <index key>}, "limit"?: 1 to 50' },
      400,
    );
  const { readBlock, readRange } = deps;
  const [podcasts, live] = await Promise.all([
    livePodcastManifest(deps, deps.now()),
    liveEpisodeSets(deps, deps.now()),
  ]);
  const set = live?.sets.find(({ name }) => name === ALIKE_SET);
  if (podcasts === undefined || set === undefined) return reply("search not loaded\n", 503);
  const files = {
    podcasts,
    set,
    cache: (await deps.podcastPair?.())?.alike ?? alikeCache,
    readBlock,
    readRange,
    footers,
  };
  const found = await similarPodcasts(asked, files);
  if (found === "unknown") return reply("not a listed podcast\n", 404);
  if (found === "not_ready") return reply("try again later\n", 503, { "retry-after": "60" });
  return json({ podcasts: found }, 200);
}

/**
 * Checks a POST's token and counts it against the token's rate limit.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param now - Current time in seconds.
 * @returns The refusal to send, or undefined when the request may go on.
 */
async function refusal(request: Request, env: Env, now: number): Promise<Response | undefined> {
  const token = await verifyToken(await signingKey(env), request.headers.get("authorization"), now);
  if (token === undefined)
    return reply("missing or invalid token\n", 401, { "www-authenticate": "Bearer" });
  const { success } = await LIMITS[token.tier](env).limit({ key: token.key });
  if (!success) return reply("rate limit reached\n", 429, { "retry-after": "60" });
  if (SEARCH_ROUTES.has(new URL(request.url).pathname) && !capacity.enter(request, token))
    return reply("too many simultaneous searches\n", 429, { "retry-after": "1" });
  return undefined;
}

/**
 * Checks a POST's token, rate limit and content type, then reads its body.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param now - Current time in seconds.
 * @param cap - Longest body accepted, in bytes.
 * @returns The body, or the refusal to send.
 */
async function authorizedBody(
  request: Request,
  env: Env,
  now: number,
  cap: number,
): Promise<string | Response> {
  return (await refusal(request, env, now)) ?? jsonBody(request, cap);
}

/**
 * Checks a POST's content type and size, then reads its body.
 *
 * @param request - The POST request.
 * @param cap - Longest body accepted, in bytes.
 * @returns The body, or the refusal to send.
 */
async function jsonBody(request: Request, cap: number): Promise<string | Response> {
  if (!(request.headers.get("content-type") ?? "").startsWith("application/json"))
    return reply("expected application/json\n", 415);
  const declared = Number(request.headers.get("content-length") ?? "0");
  if (declared > cap) return reply("body too large\n", 413);
  const body = await readCapped(request, cap);
  if (body === undefined) return reply("body too large\n", 413);
  return body;
}

/** Longest body of a request for changed podcasts, in bytes. */
const MAX_CHANGED_BODY = 64;

/**
 * Answers which podcasts changed in the first hour after the one a library
 * has read up to. The answer is the same for every library, so it says
 * nothing of what one follows.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Bucket and clock.
 * @returns The list, or the refusal.
 */
async function changedPodcasts(request: Request, env: Env, deps: Deps): Promise<Response> {
  const body = await authorizedBody(request, env, deps.now(), MAX_CHANGED_BODY);
  if (body instanceof Response) return body;
  const after = parseChangedRequest(body);
  if (after === undefined) return json({ error: 'expected {"after": <hour>}' }, 400);
  // A frozen snapshot cannot advance a library's hourly feed cursor.
  if (deps.podcastPair) return reply("podcast changes unavailable for this snapshot\n", 503);
  const changed = await changedAfter(deps.bucket, after);
  return changed === undefined ? reply("no podcast was checked yet\n", 503) : json(changed, 200);
}

/**
 * Answers a page of a podcast's episodes. Which show was asked for is never
 * logged.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Bucket and clock.
 * @returns The response; 404 for a show whose feed the catalog has not read.
 */
async function podcastEpisodes(request: Request, env: Env, deps: Deps): Promise<Response> {
  const body = await authorizedBody(request, env, deps.now(), MAX_EPISODES_BODY);
  if (body instanceof Response) return body;
  const asked = parseEpisodesRequest(body);
  if (asked === undefined)
    return json({ error: 'expected {"show": <number>, "after"?: <id>, "limit"?: 1 to 200}' }, 400);
  try {
    const pair = await deps.podcastPair?.();
    if (deps.podcastPair && !pair) return reply("podcast snapshot unavailable\n", 503);
    const held = await readShowEpisodes(deps.bucket, asked.show, pair?.root);
    return held === undefined
      ? json({ error: "no episodes of this show" }, 404)
      : json(episodesPage(held, asked), 200);
  } catch {
    // The bucket key in a read error identifies the show a library asked for.
    return reply("episode page unavailable\n", 503);
  }
}

/**
 * Answers an autocomplete request. The typed text is used and dropped,
 * never logged.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The response: each entry as [name, kind code, catalog id hex].
 */
async function names(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const body = await authorizedBody(request, env, now, MAX_NAME_BODY);
  if (body instanceof Response) return body;
  const parsed = parseNameRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const podcast = parsed.request.kind === NAME_KINDS.podcast;
  const [manifest, podcasts] = await Promise.all([
    liveManifest(deps.bucket, now),
    podcast ? livePodcastManifest(deps, now) : undefined,
  ]);
  if (manifest === undefined || (podcast && deps.podcastPair && !podcasts))
    return reply("catalog not loaded\n", 503);
  const found = await lookupNames(
    parsed.request,
    namesManifest(parsed.request, manifest, podcasts),
    deps.readBlock,
    footers,
  );
  return json(
    {
      generation: manifestVersion(manifest),
      entries: found.map((e) => [e.name === "" ? e.key : e.name, e.kind, hex(e.cid)]),
    },
    200,
  );
}

/**
 * Answers an MCP request: one JSON-RPC request per POST, a plain JSON
 * reply, no session. Browsers are refused (an `Origin` header), so a web
 * page cannot drive it with a visitor's token.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The JSON-RPC reply, 202 for a notification, or an HTTP error.
 */
async function mcp(request: Request, env: Env, deps: Deps): Promise<Response> {
  if (request.headers.get("origin") !== null) return reply("origin not allowed\n", 403);
  const now = deps.now();
  const body = await authorizedBody(request, env, now, MAX_MCP_BODY);
  if (body instanceof Response) return body;
  const parsed = parseMcpRequest(body, {
    method: request.headers.get("mcp-method"),
    name: request.headers.get("mcp-name"),
    version: request.headers.get("mcp-protocol-version"),
  });
  switch (parsed.kind) {
    case "notification":
      return new Response(null, { status: 202 });
    case "error":
      return json({ jsonrpc: "2.0", id: parsed.id, error: parsed.error }, parsed.status);
    case "call": {
      const [manifest, wikidata, librivox, contributed, podcasts, fingerprints] = await Promise.all(
        [
          liveManifest(deps.bucket, now),
          liveFactManifest(deps.bucket, now),
          liveLibrivoxManifest(deps.bucket, now),
          liveClaimManifest(deps.bucket, now),
          livePodcastManifest(deps, now),
          liveFingerprintManifest(deps.bucket, now),
        ],
      );
      const answer = await answerMcp(parsed.id, parsed.method, parsed.tool, parsed.arguments, {
        manifest,
        fingerprints,
        contributed: contributed?.index ?? [],
        podcasts,
        layers: recordLayers(wikidata, librivox, contributed, podcasts),
        search: (text, limit) => searchLive(text, limit, env, deps),
        readBlock: deps.readBlock,
        footers,
      });
      return json(answer, 200);
    }
  }
}

/**
 * Answers a sign-in: an hour's basic token for the key that signed the
 * request (session.ts). The request carries no token, so what holds it back
 * is the work each one needs and the zone's rate limit.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - The clock.
 * @returns The response: the token, its tier and its life in seconds.
 */
async function session(request: Request, env: Env, deps: Deps): Promise<Response> {
  const body = await jsonBody(request, MAX_SESSION_BODY);
  if (body instanceof Response) return body;
  const parsed = parseSessionRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const now = deps.now();
  const { origin, pathname } = new URL(request.url);
  const failure = await sessionFailure(`${origin}${pathname}`, parsed.request, now);
  if (failure !== undefined) return json({ error: failure }, 403);
  const key = await sessionKeyId(parsed.request.publicKey);
  const grant =
    request.headers.get("x-catalog-capacity") === "registered"
      ? await capacityGrant(env.INTAKE, key, now)
      : undefined;
  const tier = grant?.tier ?? "basic";
  const expires = Math.min(now + SESSION_SECONDS, grant?.expires ?? Infinity);
  const token = await signToken(await signingKey(env), { key, tier, expires });
  return json({ token, tier, expires_in: expires - now }, 200);
}

/**
 * Registers a contributor key (contributor.ts). The request carries no
 * token, so what holds it back is the minute of work each one needs and the
 * zone's rate limit.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - The clock.
 * @returns The response: the key's id.
 */
async function registerContributor(request: Request, env: Env, deps: Deps): Promise<Response> {
  if (env.INTAKE === undefined) return json({ error: "closed" }, 503);
  const body = await jsonBody(request, MAX_SESSION_BODY);
  if (body instanceof Response) return body;
  const parsed = parseSessionRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const now = deps.now();
  const { origin, pathname } = new URL(request.url);
  const failure = await registrationFailure(`${origin}${pathname}`, parsed.request, now);
  if (failure !== undefined) return json({ error: failure }, 403);
  const key = await sessionKeyId(parsed.request.publicKey);
  await registerKey(env.INTAKE, key, parsed.request.key, now);
  return json({ key }, 200);
}

/** A contribution whose key is registered and whose signature holds. */
interface Contribution {
  /** The intake database. */
  readonly db: D1Database;
  /** The signing key's id. */
  readonly key: string;
  /** The body's bytes. */
  readonly body: Uint8Array<ArrayBuffer>;
  /** SHA-256 of the body, 43 base64url characters. */
  readonly digest: string;
}

/**
 * Reads a signed contribution: checks its headers, that its key is
 * registered, its size, its signature over the body, and the key's rate
 * limit. The key is looked up before the body is read, so an unregistered
 * sender's bytes are never buffered.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @param type - The content type the route takes.
 * @param cap - Longest body accepted, in bytes.
 * @returns The contribution, or the refusal to send.
 */
async function contribution(
  request: Request,
  env: Env,
  now: number,
  type: string,
  cap: number,
): Promise<Contribution | Response> {
  if (env.INTAKE === undefined) return json({ error: "closed" }, 503);
  if (!(request.headers.get("content-type") ?? "").startsWith(type))
    return reply(`expected ${type}\n`, 415);
  const parsed = parseSignedHeaders({
    key: request.headers.get(KEY_HEADER),
    at: request.headers.get(TIME_HEADER),
    signature: request.headers.get(SIGNATURE_HEADER),
  });
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const key = await sessionKeyId(parsed.request.publicKey);
  if ((await registeredDay(env.INTAKE, key)) === undefined)
    return json({ error: "unregistered" }, 403);
  const declared = Number(request.headers.get("content-length") ?? "0");
  if (declared > cap) return reply("body too large\n", 413);
  const body = await readCappedBytes(request, cap);
  if (body === undefined) return reply("body too large\n", 413);
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", body));
  const { origin, pathname } = new URL(request.url);
  const failure = await signedFailure(`${origin}${pathname}`, parsed.request, digest, now);
  if (failure !== undefined) return json({ error: failure }, 403);
  // Counted only once the signature holds, so nobody else can use up a
  // key's allowance by naming it.
  const { success } = await env.LIMIT_CONTRIBUTOR.limit({ key });
  if (!success) return reply("rate limit reached\n", 429, { "retry-after": "60" });
  return { db: env.INTAKE, key, body, digest: base64Url(digest) };
}

/**
 * Answers fingerprint offers: which prints the catalog wants sent
 * (fingerprint-offer.ts, intake.ts).
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - The clock and the bucket.
 * @returns The response: one answer per offer, in order; `refused` for an
 *   offer that is not valid by itself.
 */
async function offerFingerprints(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const sent = await contribution(request, env, now, "application/json", MAX_OFFER_BODY);
  if (sent instanceof Response) return sent;
  const parsed = parseOfferRequest(new TextDecoder().decode(sent.body));
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const good = parsed.offers.filter((offer): offer is Offer => !("fault" in offer));
  const answered = await answerOffers(sent.db, deps.bucket, sent.key, good, now);
  // An offer refused by itself is answered in its place among the rest.
  let next = 0;
  const answers = parsed.offers.map((offer) => ("fault" in offer ? "refused" : answered[next++]));
  return json({ answers }, 200);
}

/**
 * Takes an uploaded print the catalog asked for (prints.ts, intake.ts).
 *
 * @param request - The POST request, its body the print's bytes.
 * @param env - Bindings.
 * @param deps - The bucket and the clock.
 * @returns The response: 200 once the print is held, 409 when no open ask
 *   of the key names it.
 */
async function uploadFingerprint(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const sent = await contribution(request, env, now, "application/octet-stream", MAX_PRINT_BODY);
  if (sent instanceof Response) return sent;
  const parsed = parsePrint(sent.body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const taken = await takePrint(
    sent.db,
    deps.bucket,
    sent.key,
    sent.digest,
    sent.body,
    parsed.hashes,
    now,
  );
  return taken ? json({ accepted: true }, 200) : json({ error: "not_asked" }, 409);
}

/**
 * Takes what a library's stores say about editions (edition-claim.ts,
 * claim-intake.ts).
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - The clock.
 * @returns The response: one answer per claim, in order; `refused` for a
 *   claim that is not valid by itself.
 */
async function claims(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const sent = await contribution(request, env, now, "application/json", MAX_CLAIM_BODY);
  if (sent instanceof Response) return sent;
  const parsed = parseClaimRequest(new TextDecoder().decode(sent.body));
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const good = parsed.claims.filter((claim): claim is EditionClaim => !("fault" in claim));
  const answered = await answerClaims(sent.db, sent.key, good, now);
  // A claim refused by itself is answered in its place among the rest.
  let next = 0;
  const answers = parsed.claims.map((claim) => ("fault" in claim ? "refused" : answered[next++]));
  return json({ answers }, 200);
}

/**
 * Takes what a library found on Apple about shows. Which shows is never logged.
 *
 * @param request - The POST request.
 * @param env - Bindings.
 * @param deps - The clock.
 * @returns The response: one answer per show, in order; `refused` for one
 *   that is not valid by itself.
 */
async function appleShows(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const sent = await contribution(request, env, now, "application/json", MAX_APPLE_BODY);
  if (sent instanceof Response) return sent;
  const parsed = parseAppleRequest(new TextDecoder().decode(sent.body));
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const good = parsed.claims.filter((claim): claim is AppleClaim => claim !== undefined);
  const answered = await answerApple(sent.db, sent.key, good, now);
  let next = 0;
  const answers = parsed.claims.map((claim) =>
    claim === undefined ? "refused" : answered[next++],
  );
  return json({ answers }, 200);
}

/**
 * Answers which published prints start with some digest prefixes. A node
 * sends the first 20 bits of the digests of files it holds and keeps the
 * rows that are its own, so the Worker learns a group of prints, not the
 * file.
 *
 * @param request - The POST request, its body a lookup's (lookup-request.ts).
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The response: under each prefix, each print as [digest, hashes,
 *   subjects, whether it has more subjects than listed].
 */
async function lookupFingerprints(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const body = await authorizedBody(request, env, now, MAX_BODY);
  if (body instanceof Response) return body;
  const parsed = parseLookupRequest(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const manifest = await liveFingerprintManifest(deps.bucket, now);
  if (manifest === undefined) return reply("fingerprints not loaded\n", 503);
  const results = await lookupPrints(parsed.request.prefixes, manifest, deps.readBlock, footers);
  const prints: Record<string, [string, number, readonly string[], boolean][]> = {};
  const truncated: string[] = [];
  for (const [prefix, found] of results) {
    prints[formatPrefix(prefix)] = found.prints.map((p) => [
      p.digest,
      p.hashes,
      p.subjects,
      p.more,
    ]);
    if (found.truncated) truncated.push(formatPrefix(prefix));
  }
  return json({ sequence: manifest.sequence, prints, truncated }, 200);
}

/**
 * Answers which published prints a clip of audio is from. The clip is
 * used for the one request and never logged or stored.
 *
 * @param request - The POST request, its body the clip's print (prints.ts parseClip).
 * @param env - Bindings.
 * @param deps - Block reader and clock.
 * @returns The response: each match's digest, where in it the clip starts,
 *   how closely it agrees and the subjects the print is vested for.
 */
async function matchFingerprint(request: Request, env: Env, deps: Deps): Promise<Response> {
  const now = deps.now();
  const refused = await refusal(request, env, now);
  if (refused !== undefined) return refused;
  if (!(request.headers.get("content-type") ?? "").startsWith("application/octet-stream"))
    return reply("expected application/octet-stream\n", 415);
  const declared = Number(request.headers.get("content-length") ?? "0");
  if (declared > MAX_CLIP_BODY) return reply("body too large\n", 413);
  const body = await readCappedBytes(request, MAX_CLIP_BODY);
  if (body === undefined) return reply("body too large\n", 413);
  const parsed = parseClip(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const manifest = await liveFingerprintManifest(deps.bucket, now);
  if (manifest === undefined) return reply("fingerprints not loaded\n", 503);
  const found = await matchClip(parsed.hashes, manifest, deps.readBlock, footers);
  return json(
    {
      sequence: manifest.sequence,
      matches: found.matches.map((m) => ({
        digest: m.digest,
        hashes: m.hashes,
        offset_ms: Math.round((m.offset * HASH_MICROS) / 1000),
        error: Math.round(m.error * 1000) / 1000,
        subjects: m.subjects,
        more: m.more,
      })),
      truncated: found.truncated,
    },
    200,
  );
}

/**
 * A lease as one run holds it.
 *
 * @param env - Bindings; the claims object must be bound.
 * @param deps - The clock.
 * @param holder - A name for this run, which no other run uses.
 * @param name - The lease's name.
 * @param seconds - How long a run may hold it.
 * @returns `take`, which takes the lease the first time it is called and
 *   after that only renews it, so a run whose lease ended while another
 *   run came and went does not write over that run's manifest; and
 *   `release`, which gives the lease up so the next run need not wait for
 *   it to end. Undefined when the claims object is not bound.
 */
function runLease(
  env: Env,
  deps: Pick<Deps, "now">,
  holder: string,
  name: string,
  seconds: number,
): { take: () => Promise<boolean>; release: () => Promise<void> } | undefined {
  if (env.CLAIMS === undefined) return undefined;
  const claims = env.CLAIMS.getByName("claims");
  let taken = false;
  return {
    take: async () => {
      if (taken) return claims.renew(name, holder, deps.now(), seconds);
      taken = await claims.lease(name, holder, deps.now(), seconds);
      return taken;
    },
    release: async () => {
      if (taken) await claims.renew(name, holder, deps.now(), 0);
    },
  };
}

/**
 * Runs the fingerprint fold once, under its lease.
 *
 * @param env - Bindings; the intake database and the claims object must be bound.
 * @param deps - The bucket and the clock.
 * @param holder - A name for this run, which no other run uses.
 * @returns What the run did, or undefined when a binding is missing.
 */
export async function runFold(
  env: Env,
  deps: Pick<Deps, "bucket" | "now">,
  holder: string,
): Promise<FoldResult | undefined> {
  const lease = runLease(env, deps, holder, FOLD_LEASE, FOLD_LEASE_SECONDS);
  if (env.INTAKE === undefined || lease === undefined) return undefined;
  try {
    return await foldFingerprints({
      db: env.INTAKE,
      bucket: deps.bucket,
      now: deps.now(),
      lease: lease.take,
    });
  } finally {
    await lease.release();
  }
}

/**
 * Runs the merge of fingerprint layers once, under the fold's lease.
 *
 * @param env - Bindings; the claims object must be bound.
 * @param deps - The bucket and the clock.
 * @param holder - A name for this run, which no other run uses.
 * @returns What the run did, or undefined when the binding is missing.
 */
export async function runMerge(
  env: Env,
  deps: Pick<Deps, "bucket" | "now">,
  holder: string,
): Promise<MergeResult | undefined> {
  const lease = runLease(env, deps, holder, FOLD_LEASE, FOLD_LEASE_SECONDS);
  if (lease === undefined) return undefined;
  try {
    return await mergeFingerprints({ bucket: deps.bucket, now: deps.now(), lease: lease.take });
  } finally {
    await lease.release();
  }
}

/**
 * Runs the fold of edition claims once, under its lease.
 *
 * @param env - Bindings; the intake database and the claims object must be bound.
 * @param deps - The bucket, the block reader and the clock.
 * @param holder - A name for this run, which no other run uses.
 * @returns What the run did, or undefined when a binding is missing.
 */
export async function runClaimFold(
  env: Env,
  deps: Deps,
  holder: string,
): Promise<ClaimFoldResult | undefined> {
  const lease = runLease(env, deps, holder, CLAIM_LEASE, CLAIM_LEASE_SECONDS);
  if (env.INTAKE === undefined || lease === undefined) return undefined;
  try {
    return await foldClaims({
      db: env.INTAKE,
      bucket: deps.bucket,
      now: deps.now(),
      base: await liveManifest(deps.bucket, deps.now()),
      readBlock: deps.readBlock,
      footers,
      lease: lease.take,
    });
  } finally {
    await lease.release();
  }
}

/** The POST routes, by path. */
const POST_ROUTES: ReadonlyMap<
  string,
  (request: Request, env: Env, deps: Deps) => Promise<Response>
> = new Map([
  [SESSION_PATH, session],
  [KEYS_PATH, registerContributor],
  [OFFER_PATH, offerFingerprints],
  [PRINTS_PATH, uploadFingerprint],
  [CLAIMS_PATH, claims],
  [APPLE_PATH, appleShows],
  [PRINT_LOOKUP_PATH, lookupFingerprints],
  [MATCH_PATH, matchFingerprint],
  [LOOKUP_PATH, lookup],
  [NAMES_PATH, names],
  [CHANGED_PATH, changedPodcasts],
  [EPISODES_PATH, podcastEpisodes],
  [SIMILAR_PODCASTS_PATH, similarShows],
  [EPISODE_SEARCH_PATH, episodeSearch],
  [MOMENT_SEARCH_PATH, momentSearch],
  [PODCAST_SEARCH_PATH, showSearch],
  [RECORDS_PATH, records],
  [VECTORS_PATH, vectors],
  [FACTS_PATH, facts],
  [FIELD_PATH, fields],
  [SEARCH_PATH, search],
  [MCP_PATH, mcp],
]);

/**
 * Reads a request body, stopping once it passes a cap, so a body without a
 * Content-Length is never buffered whole.
 *
 * @param request - The request.
 * @param cap - Most bytes read.
 * @returns The body's bytes, or undefined when it is longer than cap.
 */
export async function readCappedBytes(
  request: Request,
  cap: number,
): Promise<Uint8Array<ArrayBuffer> | undefined> {
  if (request.body === null) return new Uint8Array(0);
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > cap) {
      await reader.cancel();
      return undefined;
    }
    chunks.push(value);
  }
  const whole = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    whole.set(chunk, at);
    at += chunk.length;
  }
  return whole;
}

/**
 * Reads a request body as text, stopping once it passes a cap.
 *
 * @param request - The request.
 * @param cap - Most bytes read.
 * @returns The body, or undefined when it is longer than cap.
 */
export async function readCapped(request: Request, cap: number): Promise<string | undefined> {
  const bytes = await readCappedBytes(request, cap);
  return bytes === undefined ? undefined : new TextDecoder().decode(bytes);
}

/** The bucket this isolate reads, by its settings. */
let deployed: { settings: string; bucket: CatalogBucket } | undefined;

/**
 * One request's dependencies: the B2 bucket and Cloudflare's cache. The
 * bucket is built once per isolate, so its B2 session is reused across
 * requests, and again only when its settings change. The readers are the
 * request's own, since requests may not wait for each other's reads.
 *
 * @param env - Bindings.
 * @param ctx - The request's context, which lets a block be written to the
 *   cache after the answer.
 * @param times - Counts the block reads and how long they took.
 * @param cache - Storage for immutable data, isolated per staging run.
 * @returns The dependencies.
 * @throws Error naming a missing or malformed bucket setting.
 */
function deployedDeps(
  env: Env,
  ctx: Pick<ExecutionContext, "waitUntil">,
  times?: ReadTimes,
  cache: Cache = caches.default,
): Deps {
  const config = bucketConfig(env);
  const settings = JSON.stringify([config.bucket, config.keyId, config.key]);
  if (deployed?.settings !== settings) deployed = { settings, bucket: b2Bucket(config) };
  const { bucket } = deployed;
  return {
    bucket,
    ...(times
      ? {
          times,
          titles: titleChecks(
            cache,
            config.bucket,
            (work) => ctx.waitUntil(work),
            MANIFEST_TTL,
            times,
          ),
          // Whole manifests bypass the block and range readers. Meter these separately.
          bucket: {
            ...bucket,
            async get(path: string, range?: { offset: number; length: number }) {
              const start = Date.now();
              const bytes = await bucket.get(path, range);
              times.addBucketRead(Date.now() - start, bytes?.byteLength);
              return bytes;
            },
          },
        }
      : {}),
    readBlock: bucketBlocks(bucket, cache, (work) => ctx.waitUntil(work), times),
    readRange: bucketRanges(bucket, cache, (work) => ctx.waitUntil(work), times),
    now: () => Math.floor(Date.now() / 1000),
  };
}

/**
 * Answers a hub (podcast-hubs.ts): a question whether it was asked to call,
 * or a call that a feed changed. Only an address made here is answered, and
 * the feed a call carries is not read: the next run reads it from its host.
 *
 * @param request - The request.
 * @param url - Its address.
 * @param env - Bindings.
 * @returns The response. While the feed checks are off a call is answered
 *   410, upon which a hub may stop.
 */
async function hubNotice(request: Request, url: URL, env: Env): Promise<Response> {
  if (request.method !== "GET" && request.method !== "POST")
    return reply("method not allowed\n", 405, { allow: "GET, POST" });
  const address = await readNotice(await signingKey(env), url.pathname);
  await request.body?.cancel();
  if (address === undefined) return reply("not found\n", 404);
  if (env.PODCAST_NOTICES === undefined || !podcastImportEnabled(env, "podcast-feeds"))
    return reply("gone\n", 410);
  // A hub may be anyone's, so one that calls without end is not listened to.
  const { success } = await env.LIMIT_BASIC.limit({ key: `podcast-notice:${address.show}` });
  if (!success) return reply("too many requests\n", 429, { "retry-after": "60" });
  const notices = env.PODCAST_NOTICES.getByName("notices");
  if (request.method === "POST") {
    await notices.add(address.show);
    return reply("accepted\n", 202);
  }
  const call = parseHubCall(url.searchParams);
  if (call === undefined || (await topicHash(call.topic)) !== address.topic)
    return reply("not found\n", 404);
  if (call.kind === "denied") {
    await notices.add(address.show, 0);
    return reply("ok\n", 200);
  }
  await notices.add(address.show, Math.floor(Date.now() / 1000) + call.lease);
  return reply(call.challenge, 200, { "content-type": "application/octet-stream" });
}

/**
 * Handles one request.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param deps - Gives the bucket, block reader and clock, or is them; asked
 *   only for routes that read the catalog.
 * @returns The response.
 */
export async function handle(
  request: Request,
  env: Env,
  deps: Deps | (() => Deps),
): Promise<Response> {
  const url = new URL(request.url);
  const post = POST_ROUTES.get(url.pathname);
  if (post !== undefined) {
    if (request.method !== "POST") return reply("method not allowed\n", 405, { allow: "POST" });
    try {
      return await post(
        request,
        env,
        pinPodcasts(typeof deps === "function" ? deps() : deps, env.PODCAST_RELEASE),
      );
    } finally {
      capacity.leave(request);
    }
  }
  if (url.pathname.startsWith(NOTICE_PATH)) return hubNotice(request, url, env);
  if (request.method !== "GET" && request.method !== "HEAD")
    return reply("method not allowed\n", 405, { allow: "GET, HEAD" });
  switch (url.pathname) {
    case `${BASE_PATH}/health`:
      return reply("ok\n", 200);
    case "/robots.txt":
      return reply("User-agent: *\nDisallow: /\n", 200);
    default:
      return reply("not found\n", 404);
  }
}

/**
 * Starts the import of a new Open Library dump, when there is one and
 * SCHEDULED_IMPORTS names the source. What came of it goes to the log.
 *
 * @param env - Bindings.
 * @param bucket - The catalog bucket; the deployed Worker's when left out.
 * @param fetcher - fetch; tests replace it.
 * @param embedded - What scheduleEmbedding answered.
 */
export async function scheduleOpenLibrary(
  env: Pick<Env, "OL_IMPORT" | "SCHEDULED_IMPORTS"> & BucketEnv,
  bucket?: CatalogBucket,
  fetcher: typeof fetch = fetch,
  embedded?: string,
): Promise<void> {
  if (env.OL_IMPORT === undefined) return;
  if (!importEnabled(env.SCHEDULED_IMPORTS, "openlibrary")) {
    console.log(JSON.stringify({ import: "openlibrary", started: false }));
    return;
  }
  // Read anew: a cached manifest could start an import that is done.
  const manifest = await readManifest(bucket ?? b2Bucket(bucketConfig(env)));
  // The first generation is published by hand; there is nothing to update before it.
  if (manifest === undefined) {
    console.error(JSON.stringify({ import: "openlibrary", error: "no manifest" }));
    return;
  }
  const outcome = await startOpenLibrary(
    env.OL_IMPORT as ImportStarter,
    manifest,
    fetcher,
    embedded,
  );
  const log = outcome.state === "failed" ? console.error : console.log;
  log(JSON.stringify({ import: "openlibrary", ...outcome }));
}

/**
 * Starts the embedding of works Open Library changed, when they have no
 * vectors yet and SCHEDULED_IMPORTS names `vectors`. What came of it goes to
 * the log.
 *
 * @param env - Bindings.
 * @param bucket - The catalog bucket; the deployed Worker's when left out.
 * @returns The record changes that have vectors, `none` when none have, or
 *   undefined when vectors are not kept current.
 */
export async function scheduleEmbedding(
  env: Pick<Env, "EMBEDDING" | "TEXT_VECTORS" | "SCHEDULED_IMPORTS"> & BucketEnv,
  bucket?: CatalogBucket,
): Promise<string | undefined> {
  if (env.EMBEDDING === undefined) return undefined;
  const on = importEnabled(env.SCHEDULED_IMPORTS, "vectors");
  if (!on || env.TEXT_VECTORS === undefined) {
    const log = on ? console.error : console.log;
    log(
      JSON.stringify({ import: "vectors", started: false, bound: env.TEXT_VECTORS !== undefined }),
    );
    return undefined;
  }
  let found: Awaited<ReturnType<typeof startEmbedding>>;
  try {
    found = await startEmbedding(
      env.EMBEDDING as ImportStarter<EmbedParams>,
      bucket ?? b2Bucket(bucketConfig(env)),
    );
  } catch (error) {
    // The import of Open Library goes on; only a new base waits.
    console.error(JSON.stringify({ import: "vectors", started: false, error: String(error) }));
    return "none";
  }
  const { outcome, embedded } = found;
  const log = outcome.state === "failed" ? console.error : console.log;
  log(JSON.stringify({ import: "vectors", ...outcome }));
  return embedded;
}

/**
 * Looks for files no generation in use needs, and logs them and what was
 * deleted.
 *
 * @param env - Bindings.
 * @param deps - The bucket and the clock.
 * @throws Error when CLEANUP is set to an unknown word.
 */
export async function runCleanup(
  env: Pick<Env, "CLEANUP">,
  deps: Pick<Deps, "bucket" | "now">,
): Promise<void> {
  const result = await cleanUp(deps.bucket, cleanupMode(env.CLEANUP), deps.now());
  const log = result.unreadable.length > 0 ? console.error : console.log;
  log(JSON.stringify({ cleanup: result }));
}

/** Run one catalog request with a cache chosen only by the entry point. */
export async function catalogRequest(
  request: Request,
  env: Env,
  ctx: ExecutionContext,
  cache: Cache,
): Promise<Response> {
  const times = new ReadTimes();
  const start = Date.now();
  const response = await handle(request, env, () => deployedDeps(env, ctx, times, cache));
  // What a slow answer waited for shows in the answer, not in a log.
  if (times.cache.count + times.bucket.count > 0)
    response.headers.set("server-timing", times.header(Date.now() - start));
  return response;
}

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    return catalogRequest(request, env, ctx, caches.default);
  },
  // The import's cron fires every four months and starts a run only when
  // SCHEDULED_IMPORTS names the source; the object ignores a start while a
  // run is going, apart from giving a run whose ticks stopped a new one.
  async scheduled(controller: ScheduledController, env: Env, ctx: ExecutionContext): Promise<void> {
    // Edition claims two libraries agree on are published by a cron of
    // their own.
    if (controller.cron === CLAIM_CRON) {
      await runClaimFold(env, deployedDeps(env, ctx), crypto.randomUUID());
      return;
    }
    // The hourly cron folds vested fingerprints into the published set,
    // and it and the ten-minute cron merge that set's layers.
    if (controller.cron === FOLD_CRON || controller.cron === MERGE_CRON) {
      const deps = deployedDeps(env, ctx);
      if (controller.cron === FOLD_CRON) await runFold(env, deps, crypto.randomUUID());
      await runMerge(env, deps, crypto.randomUUID());
      return;
    }
    if (controller.cron === FEED_CRON) {
      if (env.PODCAST_FEEDS !== undefined && podcastImportEnabled(env, "podcast-feeds"))
        await startFeedRun({ PODCAST_FEEDS: env.PODCAST_FEEDS }, controller.scheduledTime);
      return;
    }
    if (controller.cron === PODCAST_CRON) {
      if (env.PODCAST_IMPORT === undefined) return;
      // First, so that an import that starts now has the numbers that vested today.
      // They can wait a day if the database fails; the import need not.
      if (env.INTAKE !== undefined)
        await settleApple(env.INTAKE, Math.floor(controller.scheduledTime / 1000)).catch(
          console.error,
        );
      const outcome = podcastImportEnabled(env, "podcast-index")
        ? await env.PODCAST_IMPORT.getByName("podcast-index").check()
        : "off";
      console.log(JSON.stringify({ import: "podcast-index", outcome }));
      return;
    }
    if (controller.cron === EPISODE_CRON) {
      // The feed checks find the episodes, so one switch turns both on.
      if (env.EPISODE_SEARCH === undefined) return;
      const outcome = podcastImportEnabled(env, "podcast-feeds")
        ? await env.EPISODE_SEARCH.getByName("episode-search").check(
            new Date(controller.scheduledTime).toISOString().slice(0, 10),
          )
        : "off";
      console.log(JSON.stringify({ import: "episode-search", outcome }));
      return;
    }
    if (controller.cron === CLEANUP_CRON) {
      await runCleanup(env, deployedDeps(env, ctx));
      return;
    }
    if (controller.cron === OPEN_LIBRARY_CRON) {
      const embedded = await scheduleEmbedding(env);
      await scheduleOpenLibrary(env, undefined, fetch, embedded);
      return;
    }
    if (controller.cron === JOIN_CRON) {
      await scheduleJoins(env, controller.scheduledTime);
      return;
    }
    if (env.WIKIDATA_IMPORT === undefined) return;
    if (!importEnabled(env.SCHEDULED_IMPORTS, "wikidata")) {
      console.log(JSON.stringify({ import: "wikidata", started: false }));
      return;
    }
    await env.WIKIDATA_IMPORT.getByName("wikidata").begin(
      WIKIDATA_DUMP_URL,
      wikidataGeneration(controller.scheduledTime),
    );
  },
  // The feed checks' switch turns embedding off too: messages that are left
  // are dropped, and the files they name wait in the bucket. The transcripts
  // have a switch of their own.
  async queue(batch: MessageBatch<EmbedMessage | TranscriptMessage>, env: Env): Promise<void> {
    const { EMBED_QUEUE: queue } = env;
    const vectors = textEmbedder(env.TEXT_EMBEDDER);
    const on = podcastImportEnabled(env, "podcast-feeds");
    const transcripts = podcastImportEnabled(env, "podcast-transcripts");
    const tools =
      !on || queue === undefined || vectors === undefined
        ? undefined
        : {
            bucket: b2Bucket(bucketConfig(env)),
            queue,
            vectors,
            transcripts,
            clock: () => Date.now(),
          };
    if (batch.queue !== TRANSCRIPT_QUEUE)
      return consumeChanges(batch.messages as readonly Message<EmbedMessage>[], tools);
    await consumeTranscripts(
      batch.messages as readonly Message<TranscriptMessage>[],
      tools && transcripts
        ? {
            ...tools,
            fetcher: (input, init) => fetch(input, init),
            sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
          }
        : undefined,
    );
  },
} satisfies ExportedHandler<Env, EmbedMessage | TranscriptMessage>;

/**
 * Starts the runs that join Wikidata and LibriVox to the live catalog, those
 * that are due and turned on. One that cannot be looked at does not hold up
 * the other.
 *
 * @param env - The Worker's bindings.
 * @param now - The time, milliseconds since the epoch.
 * @throws Error when either could not be looked at, once both were tried.
 */
export async function scheduleJoins(
  env: Pick<Env, "SCHEDULED_IMPORTS" | "WIKIDATA_IMPORT" | "LIBRIVOX_IMPORT">,
  now: number,
): Promise<void> {
  const looks: [ImportSource, () => Promise<string | undefined>][] = [
    ["wikidata", async () => env.WIKIDATA_IMPORT?.getByName("wikidata").rejoin(now)],
    ["librivox", async () => env.LIBRIVOX_IMPORT?.getByName("librivox").check(now)],
  ];
  const errors: unknown[] = [];
  for (const [source, look] of looks) {
    try {
      const outcome = importEnabled(env.SCHEDULED_IMPORTS, source) ? await look() : "off";
      console.log(JSON.stringify({ import: source, join: outcome }));
    } catch (error) {
      errors.push(error);
    }
  }
  if (errors.length > 0) throw errors[0];
}

/**
 * Runs a book read over the live files.
 *
 * @param deps - Bucket, block reader and clock.
 * @param read - The read.
 * @returns Its answer, or `not_loaded` while no generation is published.
 */
export async function withBookFiles<T>(
  deps: Omit<Deps, "readRange"> & Partial<Pick<Deps, "readRange">>,
  read: (files: BookFiles) => Promise<BookReply<T>>,
): Promise<BookReply<T>> {
  const now = deps.now();
  // Side by side: suggestions have to come back while someone types.
  const [manifest, wikidata, librivox, contributed] = await Promise.all([
    liveManifest(deps.bucket, now),
    liveFactManifest(deps.bucket, now),
    liveLibrivoxManifest(deps.bucket, now),
    liveClaimManifest(deps.bucket, now),
  ]);
  if (manifest === undefined) return { ok: false, reason: "not_loaded" };
  const layers = recordLayers(wikidata, librivox, contributed);
  const index = contributed?.index ?? [];
  const { readRange } = deps;
  return read({
    manifest,
    layers,
    contributed: index,
    readBlock: deps.readBlock,
    footers,
    ...(readRange && manifest.generation === PRIORITY_GENERATION
      ? { priority: (id) => editionPriorities(readRange, id) }
      : {}),
    ...(readRange && manifest.generation === COVER_GENERATION
      ? { cover: (id) => workCover(readRange, id) }
      : {}),
  });
}

/**
 * Searches for one of our own Workers.
 *
 * @param text - What someone typed; the start of it when it is too long.
 * @param limit - Most works wanted, held within 1 to MAX_FOUND.
 * @param env - Bindings.
 * @param deps - Bucket, range reader and clock.
 * @param options - The caller's optional recommendation intent.
 * @returns The works found, `invalid` for a text without a letter or digit, or
 *   `not_loaded` while no search set is published.
 */
export async function searchForWorker(
  text: string,
  limit: number,
  env: Pick<
    Env,
    "SEARCH_WORDS" | "ALIGN_BOOK_CLUSTERS" | "BOOK_SEARCH" | "FIELD_GENERATIONS" | "SEARCH_ROUTING"
  >,
  deps: Deps,
  options?: BookSearchOptions,
): Promise<BookReply<Found>> {
  const wanted = Number.isInteger(limit) ? Math.min(Math.max(limit, 1), MAX_FOUND) : undefined;
  const checked = checkSearch(text.slice(0, MAX_SEARCH), wanted);
  if (!checked.ok) return { ok: false, reason: "invalid" };
  const found = await searchLive(
    checked.request.text,
    checked.request.limit,
    env,
    deps,
    [],
    options,
  );
  return found === undefined ? { ok: false, reason: "not_loaded" } : { ok: true, value: found };
}

/** Search exactly one podcast collection with the same pinned sets and budgets as REST. */
export async function searchPodcastsForWorker(
  text: string,
  kind: "show" | "episode",
  limit: number,
  env: Pick<Env, "SEARCH_WORDS" | "PODCAST_RELEASE" | "PODCAST_DETAILS">,
  base: Deps,
): Promise<BookReply<PodcastHits>> {
  // Leave headroom under the bot's 18.5-second deadline even on cold searches.
  const deadline = Date.now() + 17_000;
  const checked = checkSearch(text, limit);
  if (!checked.ok || (kind !== "show" && kind !== "episode"))
    return { ok: false, reason: "invalid" };
  const deps = pinPodcasts(base, env.PODCAST_RELEASE);
  try {
    const live = await liveEpisodeSets(deps, deps.now());
    if (live) {
      const pair = await deps.podcastPair?.();
      const found = await searchPodcastPage(
        checked.request,
        kind,
        searchVector(checked.request.text, env.SEARCH_WORDS),
        live.sets,
        deps.readRange,
        kind === "show" ? (pair?.shows ?? showCache) : (pair?.episodes ?? episodeCache),
        deadline,
      );
      if (found) {
        // Live imports have no pinned manifest pair. Allow the private binding
        // to read the live show record under the same optional preview budget.
        const wait = Math.min(1500, deadline - Date.now());
        const until = Date.now() + wait;
        let catalog = pair?.catalog;
        if (env.PODCAST_RELEASE === undefined && deps.artwork && wait > 0)
          catalog = await inTime(livePodcastManifest(deps, deps.now()), wait).catch(
            () => undefined,
          );
        const value = catalog
          ? await podcastPreviews(
              found,
              catalog,
              footers,
              deps,
              env.PODCAST_DETAILS,
              env.PODCAST_RELEASE,
              until,
            )
          : found;
        return { ok: true, value };
      }
    }
  } catch {
    // Never include a query, bucket path or provider error in a service response.
  }
  return { ok: false, reason: "not_loaded" };
}

/** Resolve a user-selected listing in the same release as podcast search. */
export async function podcastForWorker(
  show: number,
  episode: string | undefined,
  after: string | undefined,
  env: Pick<Env, "PODCAST_RELEASE" | "PODCAST_DETAILS">,
  base: Deps,
): Promise<PodcastReply<PodcastCard>> {
  if (!validSelection(show, episode, after)) return { ok: false, reason: "invalid" };
  const deps = pinPodcasts(base, env.PODCAST_RELEASE);
  try {
    const catalog = await livePodcastManifest(deps, deps.now());
    if (catalog)
      return await podcastCard(
        show,
        episode,
        after,
        catalog,
        footers,
        deps,
        env.PODCAST_DETAILS,
        env.PODCAST_RELEASE,
      );
  } catch {
    // Storage errors may include the requested show number.
  }
  return { ok: false, reason: "not_loaded" };
}

/** Charge the manifest read even when an older caller omits its time budget. */
function readDeadline(cap: number, budgetMs?: number) {
  const valid = budgetMs !== undefined && Number.isSafeInteger(budgetMs) && budgetMs > 0;
  return Date.now() + (valid ? Math.min(cap, budgetMs) : cap);
}

/**
 * Book reads for Bookclerk's own Workers, reached only through a service
 * binding that names this entrypoint; no address leads here. It takes no
 * token and counts against no limit, so a caller limits its own users
 * before it calls (docs/adr/global-catalog.md#reads-by-our-own-workers).
 */
export class CatalogBooks extends WorkerEntrypoint<Env> {
  /** Ranked public podcast shows or episodes, kept separate from book search. */
  searchPodcasts(
    text: string,
    kind: "show" | "episode",
    limit: number,
  ): Promise<BookReply<PodcastHits>> {
    return searchPodcastsForWorker(text, kind, limit, this.env, {
      ...deployedDeps(this.env, this.ctx),
      artwork: artworkLookup(this.env, this.ctx),
    });
  }

  /** Show listing and one page or one selected episode, with private feed fields omitted. */
  podcast(show: number, episode?: string, after?: string): Promise<PodcastReply<PodcastCard>> {
    return podcastForWorker(show, episode, after, this.env, {
      ...deployedDeps(this.env, this.ctx),
      artwork: artworkLookup(this.env, this.ctx),
    });
  }

  /**
   * Books whose title starts with the typed text.
   *
   * @param text - The text typed so far.
   * @param limit - Most suggestions wanted, at most 25.
   * @returns The suggestions, title and authors each.
   */
  suggest(text: string, limit: number = DEFAULT_SUGGESTIONS): Promise<BookReply<BookLine[]>> {
    return withBookFiles(deployedDeps(this.env, this.ctx), (files) =>
      suggestBooks(text, limit, files),
    );
  }

  /**
   * The books a pasted ISBN, ASIN or catalog id names.
   *
   * @param text - What was pasted.
   * @param purpose - Skip author lookups when resolving a known work's series.
   * @param budgetMs - Work probe budget including manifest loading.
   * @returns The books, usually one.
   */
  find(text: string, purpose?: "series", budgetMs?: number): Promise<BookReply<Book[]>> {
    const until = purpose === "series" ? readDeadline(4000, budgetMs) : undefined;
    return withBookFiles(deployedDeps(this.env, this.ctx), (files) =>
      findBooks(text, files, purpose, until),
    );
  }

  /**
   * Books that fit a theme in anyone's words, by those words and by meaning.
   *
   * @param text - The theme.
   * @param limit - Most books wanted, at most 50.
   * @param options - Set recommend for suggested reading. Omit for a catalog lookup.
   * @returns The books, best first, title and authors each.
   */
  search(
    text: string,
    limit: number = DEFAULT_FOUND,
    options?: BookSearchOptions,
  ): Promise<BookReply<Found>> {
    return searchForWorker(text, limit, this.env, deployedDeps(this.env, this.ctx), options);
  }

  /**
   * Books by catalog id.
   *
   * @param ids - Work ids, at most 25.
   * @param list - Whether titles and authors were already read by search.
   * @param purpose - Allow the longer edition window for recommendations or a confirmed series.
   * @param budgetMs - Optional smaller budget for manifests, works and editions together.
   * @returns The books found, in the order asked for.
   */
  books(
    ids: readonly string[],
    list = false,
    purpose?: "recommend" | "series",
    budgetMs?: number,
  ): Promise<BookReply<Book[]>> {
    const until =
      purpose === "recommend" || purpose === "series" ? readDeadline(10_000, budgetMs) : undefined;
    return withBookFiles(deployedDeps(this.env, this.ctx), (files) =>
      getBooks(ids, files, list === true, purpose, until),
    );
  }
}

export { EpisodeSearch } from "./episode-import.ts";
export { PodcastFeeds } from "./feed-runs.ts";
export { OpenLibraryImport } from "./import-workflow.ts";
export { TextEmbedding } from "./embed-workflow.ts";
export { CatalogClaims } from "./claims.ts";
export { LibrivoxImport } from "./librivox-import.ts";
export { PodcastImport } from "./podcast-import.ts";
export { PodcastNotices } from "./podcast-notices.ts";
export { TextEmbedder } from "./text-embedder.ts";
export { WikidataImport } from "./wikidata-import.ts";
// Answers what the import's Container asks of catalog-outbound.ts's host.
export { ContainerProxy } from "@cloudflare/containers";
