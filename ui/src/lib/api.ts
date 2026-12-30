import { normalizeThemePreference, type ThemePreference } from "@/lib/theme";
import { coversSettled } from "@/lib/coverLoads";
import { createLookupBatcher } from "@/lib/lookupBatcher";
import { clearLookupCaches, createLookupCache, lookupGeneration } from "@/lib/lookupCache";
import type { PluginNames } from "@/lib/pluginNames";
import { announceSessionChange } from "@/lib/sessionSync";
import type { AccountMailView, DeliveryReportKind, DeliveryView } from "@/lib/deliveries";
import { parseInboxPage, type InboxPageView } from "@/lib/notifications";
import { LIVE_MARKS_HEADER, liveClient, noteReadFailed, parseLiveMarks } from "@/lib/live";
import { liveFetch as fetch } from "@/lib/liveFetch";
import { languageName } from "@/lib/recording";

/**
 * Pipeline acquire state for a library book row.
 */
export type AcquireStatus = "not_acquired" | "queued" | "downloading" | "acquired" | "error";

/**
 * Primary authenticated SPA views mirrored in the URL path.
 */
export type AppView =
  | "discover"
  | "library"
  | "accounts"
  | "wishlist"
  | "taste"
  | "stats"
  | "status"
  | "observability"
  | "activity"
  | "settings";
/**
 * Session role returned by the daemon auth APIs.
 */
export type AuthRole = "operator" | "owner" | "administrator" | "member";

/**
 * Linked portal identity attached to a user session.
 */
export interface PortalInfo {
  identity_id: number;
  provider: string;
  external_user_id: string;
  label: string | null;
}

/**
 * Signed-in administrator or member profile from `/api/auth/me`.
 */
export interface AuthMeUser {
  id: number;
  role: "administrator" | "member" | string;
  display_name: string | null;
  login_name?: string | null;
  status?: string;
  email?: string | null;
  has_password?: boolean;
  /** True when the email address was proven by a link mailed to it. */
  email_verified?: boolean;
  /** `bounced` or `complaint` when mail to the address fails. */
  email_problem?: string | null;
  /** True when a profile picture file is stored for this user. */
  has_avatar?: boolean;
  /** `auto`, `monogram`, `gravatar`, `upload`, or `sso:{id}`. */
  avatar_source?: string | null;
  /** SHA-256 hex of the contact email for Gravatar. */
  gravatar_hash?: string | null;
  /** IdP-supplied pictures the user can pick. */
  sso_pictures?: {
    identity_id: number;
    provider: string;
    picture_url: string;
    /** Same-origin 128 px copy of `picture_url`, when the server signed one. */
    picture_path?: string | null;
    last_used_at?: string | null;
  }[];
}

/**
 * Active impersonation target when an administrator is viewing as another user.
 */
export interface AuthMeImpersonating {
  user_id: number;
  display_name: string | null;
  /** Seconds until the operator session, and the impersonation with it, ends. */
  expires_in_secs: number;
}

/**
 * Host MFA policy plus this user's TOTP / passkey enrollment.
 */
export interface AuthSecondFactor {
  required: boolean;
  totp: boolean;
  passkey_count: number;
  enrolled: boolean;
}

/**
 * Normalized client session used to gate SPA views and actions.
 */
export interface AuthSession {
  authenticated: boolean;
  role?: AuthRole;
  default_view: AppView;
  can_acquire: boolean;
  elevated?: boolean;
  /**
   * Whether the session reaches node administration and the Status page:
   * the operator, an Owner or Administrator, or a Member who owns a node.
   */
  administers_nodes?: boolean;
  impersonating?: AuthMeImpersonating;
  portal?: PortalInfo;
  user?: AuthMeUser;
  second_factor?: AuthSecondFactor;
  /**
   * Whether the caller may see prices and store links. When false the
   * library already drops them from its answers, and the app shows no
   * store links of its own either.
   */
  see_prices: boolean;
  /**
   * Whether the library has a storage destination to acquire books to;
   * absent from a server that does not say. See `lib/serverCan.ts`.
   */
  acquires_books?: boolean;
  /** Whether this server has one, so books can play from it. */
  plays_books?: boolean;
}

/** What a work is: a book, or a podcast (its show). */
export type WorkKind = "book" | "podcast";

/** How an edition is consumed. */
export type MediaKind = "audio" | "ebook" | "print";

/**
 * What a work is read or listened to as: a tab of the Library, and a choice
 * on a book's page. The server works it out from the kinds of the work, the
 * expression and the media; see `lib/formats.ts` for their names and order.
 */
export type WorkFormat = "audiobook" | "podcast" | "ebook" | "comic" | "print";

/** How an expression renders its work. */
export type ExpressionKind = "text" | "narration" | "dramatisation" | "graphic" | "original_audio";

/** Whether an expression is abridged. */
export type Abridgement = "unknown" | "unabridged" | "abridged";

/** How a holder came to hold a listing. */
export type Entitlement = "purchase" | "plus" | "loan" | "free";

/**
 * How `/api/library/works` orders a page (ignored while searching).
 * `for_you` puts the best matches with the caller's taste first and works
 * whose match is not known last.
 */
export type WorkSort = "for_you" | "title" | "author" | "series" | "purchased" | "added" | "length";

/**
 * What `facet` and `value` filter works by: a value list of the page index
 * (`library_tag` is a library tag everyone sees), the caller's own tags
 * (`tag`), their progress (see {@link ListeningStage}), the acquire state,
 * or the lowest match with the caller's taste (`match`: `60` or `80`, a
 * percentage). The format is asked for apart; see {@link WorksQuery.format}.
 */
export type WorkFacet =
  | "author"
  | "narrator"
  | "series"
  | "genre"
  | "publisher"
  | "source"
  | "tag"
  | "library_tag"
  | "collection"
  | "progress"
  | "status"
  | "match";

/** The facets whose values are fixed, so the server lists none. */
export type FixedFacet = "progress" | "match";

/** Where the caller is in a work, as the `progress` facet names it. */
export type ListeningStage = "listening" | "not_started" | "finished" | "not_finished";

/**
 * Filters a works page applies together, by facet: a work passes when it
 * has any of the values of every facet named. An empty series value means
 * works in no series.
 */
export type WorksFilters = Partial<Record<WorkFacet, readonly string[]>>;

/** Most values one {@link WorksFilters} may name over all its facets. */
export const MAX_WORKS_FILTER_VALUES = 40;

/** One value of a facet, from `GET /api/library/works/facets/{facet}`. */
export interface FacetValue {
  /** The value, as {@link WorksQuery.value} takes it; for `genre`, the concept's name. */
  value: string;
  /** For `source`: the store's id, shown in place of `value`, a plugin key. */
  store?: string;
  /** How many held works have it. */
  works: number;
  /** For `genre`: the vocabulary concept's id (also a valid {@link WorksQuery.value}). */
  id?: string;
  /** For `genre`: the id of the concept one level up; absent for a root. */
  parent?: string;
  /** For `genre`: the vocabulary facet the concept belongs to. */
  group?: GenreFacet;
}

/** A facet of the genre vocabulary. */
export type GenreFacet = "genre" | "audience" | "form" | "theme";

/** One genre vocabulary concept of a work. */
export interface WorkGenre {
  /** The concept's id, as the `genre` filter takes it. */
  id: string;
  /** The concept's name. */
  label: string;
  /** The vocabulary facet the concept belongs to. */
  facet: GenreFacet;
}

/** The genre labels one source gave a work, as stored. */
export interface StoreGenres {
  /** The storefront plugin of the listing; absent for the work's own metadata. */
  plugin_key?: string | null;
  /** The id of the deployed storefront whose plugin this is, when one is deployed here. */
  store?: string | null;
  /** Each label path, its pieces joined with " > ". */
  labels: string[];
}

/** A page of a facet's values and the cursor of the next one. */
export interface FacetValuesPage {
  /** The page's values, by their lower-cased spelling. */
  values: FacetValue[];
  /** Pass as `cursor` for the next page; absent on the last. */
  next_cursor?: string | null;
}

/**
 * One work row from `GET /api/library/works`: a book or podcast once,
 * however many editions and accounts hold it.
 */
export interface WorkSummary {
  /** Work id; opens the detail at `/api/library/works/{id}`. */
  id: string;
  /** Book or podcast. */
  kind: WorkKind;
  /** Display title. */
  title: string;
  /** Authors (or hosts), comma-separated, when known. */
  authors: string | null;
  /** Series name when the work is in one. */
  series: string | null;
  /** Position within the series (text, so `1.5` keeps its spelling). */
  series_position: string | null;
  /** Edition whose cover the row shows. */
  cover_edition_id: string | null;
  /** Same-origin path of that cover's processed images; see {@link coverSrc}. */
  cover_path: string | null;
  /** The formats the work exists in, as far as the library knows. */
  formats: WorkFormat[];
  /** Those of them the library has. */
  held_formats: WorkFormat[];
  /** The work's acquire state, summed over its editions. */
  acquire_status: AcquireStatus;
  /** Editions of the work in the library. */
  edition_count: number;
  /** Holdings of the work's listings. */
  holding_count: number;
  /** When the newest holding was added (ISO-8601). */
  added_at: string;
  /** Runtime in minutes of the longest held edition, when known. */
  length_minutes?: number | null;
  /** When the newest purchase a store reported happened (ISO-8601). */
  purchased_at?: string | null;
  /**
   * Held editions an acquire would still queue (neither acquired, queued
   * nor downloading); the row offers Acquire while it is above zero.
   */
  acquirable_editions?: number;
  /** Narrators of the recordings the library holds, by name. */
  narrators?: string[];
  /** Ids of the stores the work is held through (`audible`, `libro`, ...). */
  stores?: string[];
  /** How far the caller is in the work; absent when they never started it. */
  listening?: WorkListening;
  /** How well it matches the caller's taste, 0 to 100; absent when not known. */
  taste_match?: number;
}

/** How far the caller is in a listed work. */
export interface WorkListening {
  /** Whether they finished the work, here or in a connected player. */
  is_finished: boolean;
  /** Whether they have played any of it, here or in a connected player. */
  is_started: boolean;
  /** Where they are in the edition last played; absent once at its end. */
  position_ms?: number;
  /** That edition's runtime, when a player reported it. */
  duration_ms?: number;
}

/** A page of works and the cursor of the next one. */
export interface WorksPage {
  /** Opaque revision for the same authorized browse query. */
  revision?: string;
  /** Empty when a conditional read covers the complete unchanged interval. */
  changed_ids?: string[];
  /** The page's works. */
  works: WorkSummary[];
  /** Pass as `cursor` for the next page; absent on the last. */
  next_cursor?: string | null;
  /** How many works pass the filters; only on a browse's first page. */
  total?: number;
}

/** Who holds a listing: a store account, or a branch library's node. */
export type Holder = AccountHolder | NodeHolder;

/** A listing held by a store account. */
export interface AccountHolder {
  /** Discriminant. */
  kind: "account";
  /** The account's storefront plugin (`audible`, `libro`, ...). */
  plugin_key: string;
  /** The account's id on that storefront. */
  account_id: string;
}

/** A listing held by a branch library's node. */
export interface NodeHolder {
  /** Discriminant. */
  kind: "node";
  /** The holding node's id. */
  node_id: string;
}

/** Whether a holder can download or play a title now. */
export type HoldingAccess = "available" | "ended";

/** One holding of a store listing. */
export interface Holding {
  /** Holding id. */
  id: string;
  /** Who holds it. */
  holder: Holder;
  /** How it is held. */
  entitlement: Entitlement;
  /**
   * Whether the holder can download or play it now: `ended` when the store
   * keeps it in their library but no longer lets them (a membership title
   * that left the catalog). Absent from servers older than the field.
   */
  access?: HoldingAccess;
  /** When the store says it was bought (ISO-8601), when known. */
  purchased_at: string | null;
  /** When the library first saw it (ISO-8601). */
  added_at: string;
}

/** One store listing of an edition. */
export interface Listing {
  /** Listing id. */
  id: string;
  /** Storefront plugin (`audible`, `libro`, …). */
  plugin_key: string;
  /**
   * The id of the deployed storefront whose plugin this is, which store
   * names and icons are looked up by (a plugin installed from a path has a
   * key that is not its id); absent when none is deployed here.
   */
  store?: string | null;
  /** Marketplace code (`us`, `uk`, …). */
  marketplace: string;
  /** The store's product id (ASIN, ISBN, …). */
  product_id: string;
  /** The listing's store page, when known. */
  url: string | null;
  /** Who holds it. */
  holdings: Holding[];
}

/** One edition of a work, with its listings. */
export interface Edition {
  /** Edition id; acquire takes it in `editions`. */
  id: string;
  /** The work it belongs to (an episode for a podcast's editions). */
  work_id: string;
  /** Its expression. */
  expression_id: string;
  /** How the expression renders the work. */
  expression_kind: ExpressionKind;
  /** Language code, when known. */
  language: string | null;
  /** Whether it is abridged. */
  abridgement: Abridgement;
  /** How it is consumed. */
  media_kind: MediaKind;
  /** What it is read or listened to as. */
  format: WorkFormat;
  /** Edition title. */
  title: string;
  /** Subtitle, when known. */
  subtitle: string | null;
  /** Publication date (ISO-8601), when known. */
  published_at: string | null;
  /** Runtime in minutes, when known. */
  duration_minutes: number | null;
  /** Who reads it, in billing order. */
  narrators?: string[];
  /** Who published it, when known. */
  publisher?: string | null;
  /** Same-origin path of its processed cover; see {@link coverSrc}. */
  cover_path: string | null;
  /** Its acquire state. */
  acquire_status: AcquireStatus;
  /** Store listings that sell it. */
  listings: Listing[];
  /**
   * Its identifiers. A listing's product id has no scheme of its own (an
   * Audible ASIN can be all digits, like an ISBN-10), so ASIN and ISBN come
   * from these. Absent from an older server.
   */
  identifiers?: EditionIdentifier[];
  /**
   * The languages its stored audio reads in, `language`'s first: one file
   * can carry readings in several. Empty until a stored file is probed;
   * absent from an older server.
   */
  languages?: EditionLanguage[];
}

/** One language an edition's stored audio reads in. */
export interface EditionLanguage {
  /** Normalized language code (`en`, `de`). */
  language: string;
  /** The expression the readings in it realise, once linked. */
  expression_id: string | null;
}

/** One identifier of an edition. */
export interface EditionIdentifier {
  /** The identifier's scheme. */
  scheme: "isbn" | "asin" | "openlibrary_edition" | "openlibrary_work";
  /** The normalised value: an ISBN-13, an upper-case ASIN, an OpenLibrary id. */
  value: string;
  /** The marketplace an ASIN belongs to. */
  marketplace: string | null;
}

/** The caller's own state for a work. */
export interface WorkState {
  /** Whether they finished it. */
  is_finished: boolean;
  /** Overall rating (0.5–5 in half stars). */
  rating_overall: number | null;
  /** Performance rating (0.5–5 in half stars). */
  rating_performance: number | null;
  /** Story rating (0.5–5 in half stars). */
  rating_story: number | null;
  /** Space-separated tags. */
  tags: string | null;
  /** The shelf they have it on, when any. */
  reading_status?: ReadingStatus | null;
  /** The day they started it, `YYYY-MM-DD`. */
  started_on?: string | null;
  /** The day they finished it, `YYYY-MM-DD`. */
  finished_on?: string | null;
  /** Their review, when they wrote one. */
  review?: WorkReview | null;
}

/** Where a patron is with a work: the shelves a reading tracker keeps. */
export type ReadingStatus = "want_to_read" | "reading" | "read" | "did_not_finish";

/** A patron's own review of a work. */
export interface WorkReview {
  /** Headline, at most 256 bytes. */
  title?: string | null;
  /** Plain text, 1 to 8192 bytes. */
  text: string;
  /** Whether their linked store account that holds the work also gets it. */
  post_to_store: boolean;
}

/** One work from `GET /api/library/works/{id}`. */
export interface WorkDetail {
  /** Work id. */
  id: string;
  /** Book or podcast. */
  kind: WorkKind;
  /** Display title. */
  title: string;
  /** Description, when known (may contain light HTML). */
  description: string | null;
  /** Authors (or hosts). */
  authors: string[];
  /** Series name, when in one. */
  series: string | null;
  /** Position within the series. */
  series_position: string | null;
  /** Its editions. */
  editions: Edition[];
  /** The caller's own state; absent when they recorded none. */
  state?: WorkState | null;
  /** Whether the caller can keep their own state (false for the operator token). */
  can_edit_state?: boolean;
  /** The genre vocabulary concepts the work's labels resolve to, most specific only. */
  genres?: WorkGenre[];
  /** The genre labels each source gave ("What the stores say"). */
  store_genres?: StoreGenres[];
  /** How well it matches the viewer's taste, 0 to 100; absent when not known. */
  taste_match?: number;
}

/**
 * A change to the caller's own state for a work. A field left out keeps
 * its value; `null` clears a rating or the tags.
 */
export interface WorkStateEdit {
  /** Whether they finished it. */
  is_finished?: boolean;
  /** Overall rating (0.5–5 in half stars). */
  rating_overall?: number | null;
  /** Performance rating (0.5–5 in half stars). */
  rating_performance?: number | null;
  /** Story rating (0.5–5 in half stars). */
  rating_story?: number | null;
  /** Whitespace-separated tags (at most 32, each at most 64 bytes). */
  tags?: string | null;
  /**
   * The shelf to put it on; `null` takes it off every shelf. Finishing
   * without a status shelves it as `read`, and `read` marks it finished.
   */
  reading_status?: ReadingStatus | null;
  /** The day they started, `YYYY-MM-DD`; `null` clears it. */
  started_on?: string | null;
  /** The day they finished, `YYYY-MM-DD`; `null` clears it. */
  finished_on?: string | null;
  /** Their review; `null` removes it. */
  review?: WorkReview | null;
}

/**
 * Aggregate library counters from `/api/status`.
 */
export interface StatusResponse {
  accounts: number;
  books: number;
  acquired: number;
  pending: number;
  error: number;
  in_progress: number;
  /** Failed scans and downloads nothing has made up for since. */
  failed_jobs: number;
  /** Store scans waiting or running. */
  active_scans: number;
  listen: string;
  storage_backend: string;
  events?: EventQueueStatus;
}

/**
 * Durable domain-event delivery-queue counters from `/api/status`.
 */
export interface EventQueueStatus {
  pending: number;
  running: number;
  suspended: number;
  dead_letter: number;
  acked: number;
  oldest_pending_age_secs: number | null;
  retries_total?: number;
  suspensions_total?: number;
  dead_letters_total?: number;
  dispatch_latency_ms_avg?: number | null;
  handler_latency_ms_avg?: number | null;
}

/**
 * Operator delivery row from `/api/events/deliveries`.
 */
export interface EventDeliveryInfo {
  id: string;
  eventId: string;
  pluginId: string;
  state: string;
  attemptCount: number;
  leaseGeneration: number;
  invocationSequence: number;
  outcome: string | null;
  errorMessage: string | null;
  runAfter: string;
  updatedAt: string;
  cancelRequested: boolean;
  resourceClass: string;
  resumePending: boolean;
  hasCheckpoint: boolean;
}

/**
 * Background job row from `/api/jobs`.
 */
export interface JobInfo {
  id: string;
  kind: string;
  status: string;
  detail: string | null;
  progress?: string | null;
  attempt_count?: number;
  max_attempts?: number;
  error_kind?: string | null;
  created_at?: string | null;
  finished_at?: string | null;
  /** Why the last try failed, also when `detail` shows progress. */
  error?: string | null;
  /** The store account it is limited to, by id or label. */
  account?: string | null;
  /** The title it was asked for, as it was asked: an ASIN, ISBN or other id. */
  title_id?: string | null;
  /** The library's book it is about, when it names exactly one. */
  book?: { work_id: string; title: string } | null;
  /** The branch (node) running it; none while it does not run. */
  node_id?: string | null;
  /** The plugin it runs or fills from. */
  plugin?: string | null;
  /** The copy it makes from the stored book (`mp3:128k`) instead of downloading. */
  convert?: string | null;
  /** Whether it only copies stored books to destinations that lack them. */
  copies_only?: boolean;
  /** Whether it fetches only the companion PDF. */
  pdf_only?: boolean;
  /** For a failed job: the same work was asked for again later. */
  superseded?: boolean;
  /** How to ask for a failed scan or acquire again, when it can be. */
  retry?: JobRetry | null;
}

/** What to send to repeat a failed job: a route, and that route's own fields. */
export interface JobRetry {
  /** `scan` or `acquire`: the library route that repeats it. */
  action: "scan" | "acquire";
  /** Limits it to this store account. */
  account?: string | null;
  /** The plugin instance the job was pinned to. */
  plugin_instance_id?: string | null;
  /** Title ids to acquire; empty for a scan or an acquire of everything. */
  titles: string[];
  /** Whether to download titles already acquired. */
  force: boolean;
  /** Whether to fetch only the companion PDF. */
  pdf_only: boolean;
}

/**
 * Ack payload for scan / acquire job triggers.
 */
export interface ActionResponse {
  ok: boolean;
  message: string;
  job_id: string;
  error?: string | null;
}

/**
 * Storefront brand colors and logo URL for Accounts UI.
 */
export interface PortalBrand {
  bg: string;
  fg: string;
  accent: string;
  logo: string;
}

/**
 * Connectable storefront advertised by `/api/portal/sources`.
 */
export interface PortalSource {
  id: string;
  name: string;
  auth: string;
  /**
   * Whether its titles are free and need no sign-in, so any of them can be
   * added with {@link takeFreeTitle}. Absent from an older server.
   */
  open_titles?: boolean;
  brand: PortalBrand;
}

/**
 * Linked store account for the current portal user.
 */
export interface PortalConnection {
  account_id: string;
  /** Provenance-qualified PluginKey that owns the account. */
  plugin_key: string;
  source: string;
  label: string | null;
  connection_status: string;
  source_enabled: boolean;
  /** How the account is checked for new books. */
  scan: PortalScan;
  brand?: PortalBrand;
  /** How fast Bookclerk downloads from this account when it starts the downloads itself. */
  pace: PortalPace;
  /** The patron's own state that syncs with this account; absent when its store syncs none. */
  personal_sync?: PortalPersonalSync;
  /** Outside services a download from the account needed, each with its owner's answer. */
  permissions: PortalConnectionPermission[];
}

/** `GET /api/portal/connections`. */
export interface PortalConnections {
  /** The user's linked store accounts. */
  connections: PortalConnection[];
  /**
   * Ids of the stores the user has a browser sign-in open for. One leaves the
   * list when its sign-in ends, and its account is in `connections` by then.
   */
  signing_in: string[];
}

/** How a store account is checked for new books. */
export interface PortalScan {
  /** Whether scheduled scans include the account. */
  enabled: boolean;
  /** When a scan last read the account (RFC 3339); absent before the first one. */
  checked_at?: string | null;
  /** Titles the library holds through the account. */
  title_count: number;
}

/** Whether a store's plugin may use one outside service with a store account. */
export interface PortalConnectionPermission {
  /** Key of the permission in the plugin's manifest; names it in the answering route. */
  permission: string;
  /** The plugin's own short name for what it asks for. */
  title: string;
  /** The plugin's own account of what the service gets and why. */
  description: string;
  /** Plain name or host of the outside service. */
  service: string;
  /** Id of this question, sent back with the answer; new when the service changes. */
  question: string;
  /** `asked` until the account's owner answers; nothing is sent unless `allowed`. */
  answer: "asked" | "allowed" | "refused";
}

/** A personal-state field a store syncs. */
export type PersonalSyncField = "position" | "finished" | "ratings" | "review";

/**
 * Whether a patron's listening position, finished flags, ratings and reviews
 * sync with one store account.
 */
export interface PortalPersonalSync {
  /** Whether the sync runs. */
  enabled: boolean;
  /** Fields read from the store. */
  reads: PersonalSyncField[];
  /** Fields written to the store (a review only when ticked to post). */
  writes: PersonalSyncField[];
  /** When the last pull finished (RFC 3339). */
  pulled_at: string | null;
  /** When the last push finished (RFC 3339). */
  pushed_at: string | null;
  /** Why the last sync failed, when it did. */
  last_error: string | null;
}

/**
 * A store account's download pace from `/api/portal/connections`: the limits
 * in force for downloads Bookclerk starts itself (auto-acquire, upgrades,
 * requests from other libraries). Downloads a person starts are counted but
 * never held.
 */
export interface PortalPace {
  /** `default` (the store's pace), `custom` or `unlimited`. */
  mode: PortalPaceMode;
  /** Downloads allowed in any rolling 24 hours; `null` for no daily budget. */
  downloads_per_day: number | null;
  /** Seconds between two downloads. */
  min_gap_seconds: number;
  /** The store's declared daily budget; `null` when none or its plugin isn't deployed here. */
  store_downloads_per_day: number | null;
  /** The store's declared gap; `null` when its plugin isn't deployed here. */
  store_min_gap_seconds: number | null;
  /** The custom daily budget, when `mode` is `custom`. */
  custom_downloads_per_day: number | null;
  /** The custom gap, when `mode` is `custom`. */
  custom_min_gap_seconds: number | null;
  /** Downloads from this account in the last 24 hours. */
  downloads_last_day: number;
  /** End of the store's cool-down (RFC 3339), when one is running. */
  cooldown_until: string | null;
  /** When the next automatic download may start (RFC 3339); `null` for now. */
  next_automatic_at: string | null;
}

/** How a store account's pace is set. */
export type PortalPaceMode = "default" | "custom" | "unlimited";

/** Body of {@link portalSetConnectionPace}. */
export interface PortalPaceChange {
  /**
   * `default`, `custom` or `unlimited`. Leave it out to only end the
   * cool-down (with `clear_cooldown: true`) and keep the stored pace.
   */
  mode?: PortalPaceMode;
  /** Custom downloads per rolling 24 hours (1 to 10000); `custom` only. */
  downloads_per_day?: number;
  /** Custom seconds between downloads (0 to 86400); `custom` only. */
  min_gap_seconds?: number;
  /** Also end a cool-down the store asked for. */
  clear_cooldown?: boolean;
}

/**
 * Portal identity from `/api/portal/me`.
 */
export interface PortalMe {
  provider: string;
  external_user_id: string;
  label: string | null;
}

const ANON_SESSION: AuthSession = {
  authenticated: false,
  default_view: "discover",
  can_acquire: false,
  see_prices: false,
};

/**
 * HTTP failure from Bookclerk JSON APIs, including optional machine `code`.
 */
export class ApiError extends Error {
  status: number;
  /** Machine slug from JSON error bodies when present. */
  code?: string;
  pluginId?: string;
  summary?: string[];

  constructor(
    status: number,
    message: string,
    extras?: { code?: string; pluginId?: string; summary?: string[] },
  ) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = extras?.code;
    this.pluginId = extras?.pluginId;
    this.summary = extras?.summary;
  }
}

/**
 * Narrows `unknown` to {@link ApiError}.
 *
 * @param error - Caught value from a failed API call.
 * @returns Whether `error` is an {@link ApiError} instance.
 */
export function isApiError(error: unknown): error is ApiError {
  return error instanceof ApiError;
}

/**
 * Maps API / network failures to short copy for non-technical users.
 *
 * Keeps branded daemon messages when they already read as plain language.
 *
 * @param error - Caught failure from fetch / parse helpers.
 * @param fallback - Copy used when the error has no safe user-facing text.
 * @returns Message suitable for inline SPA error banners.
 */
export function userFacingApiError(error: unknown, fallback: string): string {
  if (isApiError(error)) {
    switch (error.status) {
      case 414:
        return "This search got too large to continue. Try narrowing with filters, or start a more specific search.";
      case 408:
      case 504:
        return error.message.trim() || "That took too long. Try again in a moment.";
      case 429:
        return "Too many requests right now — wait a moment and try again.";
      case 503:
        return "The catalog is temporarily unavailable. Try again shortly.";
      default:
        break;
    }
    const msg = error.message.trim();
    // Bare HTTP status lines ("414 URI Too Long") are not useful in the UI.
    if (!msg || /^\d{3}\b/.test(msg) || /URI Too Long/i.test(msg)) {
      return fallback;
    }
    if (msg.length <= 160) return msg;
    return fallback;
  }
  if (error instanceof Error) {
    const msg = error.message.trim();
    if (msg && !/^\d{3}\b/.test(msg) && !/URI Too Long/i.test(msg) && msg.length <= 160) {
      return msg;
    }
  }
  return fallback;
}

function normalizeView(raw: string | undefined): AppView {
  if (
    raw === "library" ||
    raw === "accounts" ||
    raw === "discover" ||
    raw === "wishlist" ||
    raw === "status" ||
    raw === "settings"
  ) {
    return raw;
  }
  return "discover";
}

function normalizeRole(raw: string | undefined): AuthRole | undefined {
  if (raw === "operator" || raw === "owner" || raw === "administrator" || raw === "member") {
    return raw;
  }
  // Legacy portal sessions map to member.
  if (raw === "portal") return "member";
  return undefined;
}

/**
 * Reads a JSON answer, or throws what the daemon said.
 *
 * @param res - The response.
 * @returns The decoded body.
 * @throws ApiError with the status and the daemon's message.
 */
export async function parseJson<T>(res: Response): Promise<T> {
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    let message = text || `${res.status} ${res.statusText}`;
    let code: string | undefined;
    let pluginId: string | undefined;
    let summary: string[] | undefined;
    try {
      const body = JSON.parse(text) as {
        error?: string;
        message?: string;
        plugin_id?: string;
        summary?: string[];
      };
      // Prefer the human-readable `message` (branded errors, login throttle)
      // over the machine slug in `error`.
      message = body.message?.trim() || body.error?.trim() || message;
      code = typeof body.error === "string" ? body.error : undefined;
      pluginId = typeof body.plugin_id === "string" ? body.plugin_id : undefined;
      summary = Array.isArray(body.summary)
        ? body.summary.filter((line): line is string => typeof line === "string")
        : undefined;
    } catch {
      // keep raw text
    }
    throw new ApiError(res.status, message, { code, pluginId, summary });
  }
  return res.json() as Promise<T>;
}

/**
 * Parses scan/acquire admission: 200 created, 409 existing job. Anything
 * else throws, a 409 that queued nothing (no node can run the job) too.
 *
 * @param res - Fetch response from a job-enqueue endpoint.
 * @returns Action ack including `job_id` for both created and duplicate admits.
 */
async function parseJobAdmit(res: Response): Promise<ActionResponse> {
  if (res.status === 409) {
    const body = (await res.clone().json()) as ActionResponse;
    if (body.error && body.error !== "conflict") return parseJson(res);
    return {
      ok: true,
      message: body.message,
      job_id: body.job_id,
      error: body.error ?? "conflict",
    };
  }
  return parseJson(res);
}

/** Most `Retry-After` waits {@link fetchRetryingBusy} honors, in seconds. */
const MAX_RETRY_AFTER_SECONDS = 10;

/** How many times {@link fetchRetryingBusy} asks again after a 503. */
const BUSY_RETRIES = 4;

/**
 * Fetches a read, asking again while the daemon answers 503 with
 * `Retry-After`.
 *
 * The daemon answers that way when it could not check the session yet (a
 * busy library, as on a small server that is still starting), which is not
 * the same as being signed out. Only for GET requests, which are safe to
 * repeat.
 *
 * @param input - Request URL.
 * @param init - Request options; the method must be GET.
 * @param fetcher - Performs one request (defaults to `fetch`).
 * @param sleep - Waits the given milliseconds (defaults to a timer).
 * @returns The first response that is not such a 503, or the last 503.
 */
export async function fetchRetryingBusy(
  input: string,
  init: RequestInit | undefined,
  fetcher: (input: string, init?: RequestInit) => Promise<Response> = (i, o) => fetch(i, o),
  sleep: (ms: number) => Promise<void> = (ms) =>
    new Promise((resolve) => window.setTimeout(resolve, ms)),
): Promise<Response> {
  let res = await fetcher(input, init);
  for (let attempt = 0; attempt < BUSY_RETRIES; attempt += 1) {
    const header = res.status === 503 ? res.headers.get("Retry-After") : null;
    // Only delay-seconds; an HTTP-date or a missing header is not retried.
    if (header === null || !/^\d+$/.test(header.trim())) return res;
    const wait = Number(header.trim());
    await res.body?.cancel();
    await sleep(Math.min(wait, MAX_RETRY_AFTER_SECONDS) * 1000);
    res = await fetcher(input, init);
  }
  return res;
}

/**
 * Sends a request that gives up after a while.
 *
 * @param input - The address.
 * @param init - The request's options; its own signal is not used.
 * @param ms - How long to wait for the answer's headers, in milliseconds.
 * @param label - What was asked for, to say in the error.
 * @returns The answer, whatever its status.
 * @throws ApiError With status 504 when the time is up.
 */
export async function fetchWithTimeout(
  input: RequestInfo | URL,
  init: RequestInit | undefined,
  ms: number,
  label: string,
): Promise<Response> {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), ms);
  try {
    return await fetch(input, { ...init, signal: controller.signal });
  } catch (err) {
    if (err instanceof DOMException && err.name === "AbortError") {
      if ((init?.method ?? "GET") === "GET") noteReadFailed();
      throw new ApiError(504, `${label} timed out`);
    }
    throw err;
  } finally {
    window.clearTimeout(timer);
  }
}

function toAuthSession(body: {
  authenticated: boolean;
  role?: string;
  default_view?: string;
  can_acquire?: boolean;
  elevated?: boolean;
  /**
   * Whether the session reaches node administration and the Status page:
   * the operator, an Owner or Administrator, or a Member who owns a node.
   */
  administers_nodes?: boolean;
  impersonating?: AuthMeImpersonating;
  portal?: PortalInfo;
  user?: AuthMeUser;
  second_factor?: AuthSecondFactor;
  see_prices?: boolean;
  acquires_books?: boolean;
  plays_books?: boolean;
}): AuthSession {
  return {
    authenticated: body.authenticated,
    role: normalizeRole(body.role),
    default_view: normalizeView(body.default_view),
    can_acquire: Boolean(body.can_acquire),
    elevated: Boolean(body.elevated),
    administers_nodes: body.administers_nodes,
    impersonating: body.impersonating,
    portal: body.portal,
    user: body.user,
    second_factor: body.second_factor,
    // An older server that does not send it never hid prices.
    see_prices: body.see_prices !== false,
    acquires_books: body.acquires_books,
    plays_books: body.plays_books,
  };
}

/** Statuses of a session check that asking again can change. */
const PASSING_SESSION_CHECK_STATUSES = new Set([502, 503, 504]);

/**
 * Whether a failed session check is worth asking again: the request never
 * got an answer (a network error), timed out, or the server or a proxy said
 * it was busy. Any other answer, such as a demo that has ended (410), is
 * final and goes to the caller.
 *
 * @param err - What the session check threw.
 * @returns True when the check should be asked again.
 */
function isPassingSessionCheckFailure(err: unknown): boolean {
  if (err instanceof ApiError) return PASSING_SESSION_CHECK_STATUSES.has(err.status);
  return err instanceof TypeError;
}

/** Longest wait between {@link authMeUntilAnswered} attempts, in ms. */
const SESSION_CHECK_MAX_BACKOFF_MS = 10_000;

/**
 * Asks {@link authMe} until it answers, backing off between attempts.
 *
 * A check that timed out, could not reach the server, or found it busy
 * (502, 503 or 504) is not a sign-out, so the app keeps its loading screen
 * and asks again rather than showing the sign-in page to someone whose
 * session is fine. Waits 1 s, 2 s, 4 s … up to 10 s. Any other failure is
 * thrown to the caller.
 *
 * @param stopped - True once the caller no longer wants the answer.
 * @param check - Performs one session check (defaults to {@link authMe}).
 * @param sleep - Waits the given milliseconds (defaults to a timer).
 * @returns The session, or null when `stopped` turned true first.
 * @throws {ApiError} When the check fails in a way asking again cannot fix.
 */
export async function authMeUntilAnswered(
  stopped: () => boolean,
  check: () => Promise<AuthSession> = authMe,
  sleep: (ms: number) => Promise<void> = (ms) =>
    new Promise((resolve) => window.setTimeout(resolve, ms)),
): Promise<AuthSession | null> {
  let backoff = 1_000;
  while (!stopped()) {
    try {
      return await check();
    } catch (err) {
      if (!isPassingSessionCheckFailure(err)) throw err;
      await sleep(backoff);
      backoff = Math.min(backoff * 2, SESSION_CHECK_MAX_BACKOFF_MS);
    }
  }
  return null;
}

/**
 * Loads the current session from `GET /api/auth/me`.
 *
 * A 503 with `Retry-After` (the session could not be checked yet) is asked
 * again a few times; only a 401 means signed out.
 *
 * @returns Anonymous session when the response is 401.
 * @throws {ApiError} When the check fails or times out, which is not a
 *   sign-out.
 */
export async function authMe(): Promise<AuthSession> {
  const res = await fetchRetryingBusy("/api/auth/me", { credentials: "include" }, (input, init) =>
    fetchWithTimeout(input, init, 8_000, "Session check"),
  );
  if (res.status === 401) return ANON_SESSION;
  const marks = res.headers.get(LIVE_MARKS_HEADER);
  if (marks) liveClient().knownBefore(parseLiveMarks(marks));
  const body = await parseJson<{
    authenticated: boolean;
    role?: string;
    default_view?: string;
    can_acquire?: boolean;
    elevated?: boolean;
    administers_nodes?: boolean;
    impersonating?: AuthMeImpersonating;
    portal?: PortalInfo;
    user?: AuthMeUser;
    second_factor?: AuthSecondFactor;
    see_prices?: boolean;
    acquires_books?: boolean;
    plays_books?: boolean;
  }>(res);
  return toAuthSession(body);
}

/**
 * Signs in with the operator token via `POST /api/auth/login`.
 *
 * @param token - Operator bearer token from `bookclerk daemon token`.
 * @returns Authenticated operator session (acquire enabled).
 */
export async function login(token: string): Promise<AuthSession> {
  const res = await fetchWithTimeout(
    "/api/auth/login",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ token }),
    },
    8_000,
    "Login",
  );
  const body = await parseJson<{
    ok: boolean;
    role?: string;
    default_view?: string;
  }>(res);
  return {
    authenticated: true,
    role: normalizeRole(body.role) ?? "operator",
    default_view: normalizeView(body.default_view),
    can_acquire: true,
    see_prices: true,
  };
}

/**
 * Public sign-in picker (operator-token availability, SSO, integration logins).
 *
 * @returns Whether SPA operator-token login is offered, plus IdP and integration buttons.
 */
export async function fetchSigninMethods(): Promise<{
  operator_token: boolean;
  oidc: OidcProvider[];
  integrations: { id: string; name: string }[];
  require_second_factor: boolean;
}> {
  const res = await fetch("/api/auth/signin", { credentials: "include" });
  const body = await parseJson<{
    operator_token?: boolean;
    oidc?: OidcProvider[];
    integrations?: { id: string; name: string }[];
    require_second_factor?: boolean;
  }>(res);
  return {
    operator_token: Boolean(body.operator_token),
    oidc: body.oidc ?? [],
    integrations: body.integrations ?? [],
    require_second_factor: Boolean(body.require_second_factor),
  };
}

/**
 * Clears the operator cookie session via `POST /api/auth/logout`.
 *
 * @returns Resolves when the library answered that the sign-out is done.
 * @throws {ApiError} When the library answers anything else.
 */
export async function logout(): Promise<void> {
  // What a viewer pays depends on their linked store accounts. Cleared
  // again once the library answers: a lookup asked while the old session
  // cookie still worked must not reach the next viewer either.
  clearLookupCaches();
  let res: Response;
  try {
    res = await fetch("/api/auth/logout", {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    });
  } finally {
    clearLookupCaches();
  }
  await parseJson(res);
  announceSessionChange("identity");
}

/**
 * Temporarily elevates an Owner session after password re-authentication.
 *
 * @param password - The Owner's account password.
 * @returns Resolves when elevation succeeds.
 */
export async function elevate(password: string): Promise<void> {
  const res = await fetch("/api/auth/elevate", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ password }),
  });
  await parseJson(res);
  announceSessionChange("elevation");
}

/**
 * Ends an elevated operator window on a user session.
 *
 * @returns Resolves when elevation is cleared.
 */
export async function endElevation(): Promise<void> {
  const res = await fetch("/api/auth/elevate", {
    method: "DELETE",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  await parseJson(res);
  announceSessionChange("elevation");
}

/** Alias used by Settings RBAC controls. */
export const endElevate = endElevation;

/** Enabled upstream OIDC/OAuth login providers. */
export interface OidcProvider {
  id: string;
  name: string;
  /** Built-in social preset (`google`, `github`, `apple`, `discord`) when set. */
  preset?: string | null;
  /** Whether an Owner can confirm operator access through it. */
  can_step_up: boolean;
}

/** Linked portal identity (local or `oidc:{id}`). */
export interface LinkedIdentity {
  provider: string;
  external_user_id: string;
  label: string | null;
}

/** How an upstream IdP decides who may become a first-party User. */
export type OidcProvisionMode = "mapped_role" | "any" | "allowlist" | "invite_only";

/** Where a provider client secret is stored (never returned in plaintext). */
export type OidcSecretSource = "env" | "config" | "store" | "none";

/** Owner/operator view of one `[auth.oidc]` provider (secrets redacted). */
export interface OidcProviderConfigView {
  id: string;
  name: string;
  preset?: string | null;
  issuer?: string | null;
  client_id: string;
  scopes: string[];
  provision: OidcProvisionMode;
  default_role: string;
  role_claim: string;
  role_map: Record<string, string>;
  link_by_email: boolean;
  allowed_email_domains: string[];
  allowed_emails: string[];
  allowed_subjects: string[];
  apple_team_id?: string | null;
  apple_key_id?: string | null;
  has_client_secret: boolean;
  has_apple_private_key?: boolean;
  secret_source: OidcSecretSource;
}

/** Owner/operator identity-broker settings payload. */
export interface OidcBrokerConfigView {
  enabled: boolean;
  allowed_email_domains: string[];
  /** Configured `integrations.public_origin` (issuer / callback / invite base). */
  public_origin?: string | null;
  /** Effective issuer origin (`public_origin`, else bound loopback, else localhost). */
  issuer_url?: string;
  /** Origin detected from this request when it is a bound loopback listen address. */
  detected_origin?: string;
  /** Absolute OpenID discovery URL. */
  discovery_url?: string;
  authorization_endpoint?: string;
  token_endpoint?: string;
  userinfo_endpoint?: string;
  revocation_endpoint?: string;
  callback_url?: string | null;
  providers: OidcProviderConfigView[];
}

/** Provider fields accepted by `PUT /api/auth/oidc/config`. */
export interface OidcProviderConfigUpdate {
  id: string;
  name: string;
  preset?: string | null;
  issuer?: string | null;
  client_id: string;
  /** Omit to keep; empty string to clear; non-empty to store. */
  client_secret?: string;
  scopes: string[];
  provision: OidcProvisionMode;
  default_role: string;
  role_claim: string;
  role_map: Record<string, string>;
  link_by_email: boolean;
  allowed_email_domains: string[];
  allowed_emails: string[];
  allowed_subjects: string[];
  apple_team_id?: string | null;
  apple_key_id?: string | null;
  apple_private_key?: string;
}

/** Body for `PUT /api/auth/oidc/config`. */
export interface OidcBrokerConfigUpdate {
  enabled: boolean;
  allowed_email_domains: string[];
  providers: OidcProviderConfigUpdate[];
  /** Omit to leave unchanged; empty string clears `integrations.public_origin`. */
  public_origin?: string | null;
}

/** Registered passkey row. */
export interface ListedPasskey {
  id: number;
  credential_id: string;
  name?: string | null;
}

/**
 * Public list of SSO providers for the login page.
 *
 * @returns
 */
export async function listOidcProviders(): Promise<{
  enabled: boolean;
  providers: OidcProvider[];
}> {
  const res = await fetch("/api/auth/oidc/providers", { credentials: "include" });
  return parseJson(res);
}

/**
 * Owner/operator identity-broker configuration (secrets redacted).
 *
 * @returns Enabled flag, callback URL, and provider rows.
 */
export async function fetchOidcConfig(): Promise<OidcBrokerConfigView> {
  const res = await fetch("/api/auth/oidc/config", { credentials: "include" });
  return parseJson(res);
}

/**
 * Replaces `[auth.oidc]` providers. Omit `client_secret` to keep the stored value.
 *
 * @param body - Broker enablement and provider list.
 * @returns Saved configuration with redacted secrets.
 */
export async function putOidcConfig(body: OidcBrokerConfigUpdate): Promise<OidcBrokerConfigView> {
  const res = await fetch("/api/auth/oidc/config", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/** Bookclerk-as-IdP OAuth client (secrets never listed after create/rotate). */
export interface OidcAsClient {
  client_id: string;
  name?: string | null;
  redirect_uris: string[];
  confidential: boolean;
  issue_refresh_token: boolean;
  allowed_scopes: string[];
  has_secret: boolean;
  enabled: boolean;
  /** Set when a plugin owns this client (redirects are read-only). */
  plugin_id?: string | null;
  /** Plaintext secret, returned only on create or rotate. */
  client_secret?: string | null;
}

/** Body for creating or updating a Bookclerk-as-IdP client. */
export interface OidcAsClientWrite {
  client_id?: string;
  name?: string | null;
  redirect_uris: string[];
  confidential: boolean;
  issue_refresh_token: boolean;
  allowed_scopes: string[];
  enabled: boolean;
}

/**
 * Lists Bookclerk-as-IdP clients (no plaintext secrets).
 *
 * @returns Registered OAuth clients.
 */
export async function listOidcClients(): Promise<OidcAsClient[]> {
  const res = await fetch("/api/auth/oidc/clients", { credentials: "include" });
  const body = await parseJson<{ clients?: OidcAsClient[] }>(res);
  return body.clients ?? [];
}

/**
 * Creates an OIDC client. Confidential clients return `client_secret` once.
 *
 * @param body - Client id, redirects, token policy.
 * @returns Created client; confidential clients include `client_secret` once.
 */
export async function createOidcClient(body: OidcAsClientWrite): Promise<OidcAsClient> {
  const res = await fetch("/api/auth/oidc/clients", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Updates an OIDC client without echoing a secret unless flipping to confidential.
 *
 * @param clientId - Existing client_id.
 * @param body - Redirects and token policy.
 * @returns Updated client row (no plaintext secret unless flipping to confidential).
 */
export async function updateOidcClient(
  clientId: string,
  body: OidcAsClientWrite,
): Promise<OidcAsClient> {
  const res = await fetch(`/api/auth/oidc/clients/${encodeURIComponent(clientId)}`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Deletes a registered OIDC client (operator or elevated Owner only).
 *
 * @param clientId - Client to remove.
 * @returns Resolves when the client is removed.
 */
export async function deleteOidcClient(clientId: string): Promise<void> {
  const res = await fetch(`/api/auth/oidc/clients/${encodeURIComponent(clientId)}`, {
    method: "DELETE",
    credentials: "include",
  });
  if (!res.ok) {
    await parseJson(res);
  }
}

/**
 * Rotates a confidential client's secret (operator or elevated Owner only);
 * plaintext is returned once.
 *
 * @param clientId - Confidential client to rotate.
 * @returns Client row including the new plaintext secret once.
 */
export async function rotateOidcClientSecret(clientId: string): Promise<OidcAsClient> {
  const res = await fetch(`/api/auth/oidc/clients/${encodeURIComponent(clientId)}/rotate-secret`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Linked login identities for the current User.
 *
 * @returns
 */
export async function listOidcIdentities(): Promise<LinkedIdentity[]> {
  const res = await fetch("/api/auth/oidc/identities", { credentials: "include" });
  const body = await parseJson<{ identities: LinkedIdentity[] }>(res);
  return body.identities ?? [];
}

/**
 * Passkeys registered to the current User.
 *
 * @returns
 */
export async function listPasskeys(): Promise<ListedPasskey[]> {
  const res = await fetch("/api/auth/passkeys", { credentials: "include" });
  const body = await parseJson<{ passkeys: ListedPasskey[] }>(res);
  return body.passkeys ?? [];
}

/**
 * Begin WebAuthn registration (authenticated).
 *
 * @param currentPassword
 * @returns
 */
export async function passkeyRegisterBegin(currentPassword?: string): Promise<{
  challenge_id: string;
  publicKey: Record<string, unknown>;
}> {
  const res = await fetch("/api/auth/passkeys/register/begin", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(currentPassword ? { current_password: currentPassword } : {}),
  });
  return parseJson(res);
}

/**
 * Finish WebAuthn registration.
 *
 * @param body - The challenge id, the browser's credential and an optional label.
 * @returns The ten recovery codes a first second factor brings, shown once;
 *   `undefined` when the user already had codes.
 */
export async function passkeyRegisterFinish(body: {
  challenge_id: string;
  credential: Record<string, unknown>;
  name?: string;
}): Promise<string[] | undefined> {
  const res = await fetch("/api/auth/passkeys/register/finish", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const answer = await parseJson<{ recovery_codes?: string[] }>(res);
  return answer.recovery_codes;
}

/**
 * Delete a passkey owned by the current User.
 *
 * @param id
 * @param currentPassword
 * @returns
 */
export async function deletePasskey(id: number, currentPassword?: string): Promise<void> {
  const res = await fetch(`/api/auth/passkeys/${id}`, {
    method: "DELETE",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(currentPassword ? { current_password: currentPassword } : {}),
  });
  await parseJson(res);
}

/**
 * Begins a passkey sign-in.
 *
 * @param login - The username or email to sign in as. Without one the
 *   browser offers the passkeys it holds for this site, and the one chosen
 *   names the account; a passkey the browser can't list needs the username.
 * @returns The challenge to answer.
 */
export async function passkeyLoginBegin(login?: string): Promise<{
  challenge_id: string;
  publicKey: Record<string, unknown>;
}> {
  const res = await fetch("/api/auth/passkeys/login/begin", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(login ? { login } : {}),
  });
  return parseJson(res);
}

/**
 * Finish passkey login (sets the portal session cookie).
 *
 * @param body
 * @returns
 */
export async function passkeyLoginFinish(body: {
  challenge_id: string;
  credential: Record<string, unknown>;
}): Promise<void> {
  const res = await fetch("/api/auth/passkeys/login/finish", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  await parseJson(res);
}

/**
 * Begin passkey Owner elevation.
 *
 * @returns
 */
export async function passkeyElevateBegin(): Promise<{
  challenge_id: string;
  publicKey: Record<string, unknown>;
}> {
  const res = await fetch("/api/auth/passkeys/elevate/begin", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Finish passkey Owner elevation.
 *
 * @param body
 * @returns
 */
export async function passkeyElevateFinish(body: {
  challenge_id: string;
  credential: Record<string, unknown>;
}): Promise<void> {
  const res = await fetch("/api/auth/passkeys/elevate/finish", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  await parseJson(res);
  announceSessionChange("elevation");
}

/**
 * Starts operator (or elevated Owner) impersonation of another user,
 * after the work registered with {@link beforeSignOut}: what is playing
 * belongs to the identity being left.
 *
 * @param userId - Target user id.
 * @returns Resolves when impersonation is active.
 */
export async function startImpersonate(userId: number): Promise<void> {
  await changeIdentity(async () => {
    // A save still waiting is the identity's being left, not the next one's.
    clearLookupCaches();
    const res = await fetch("/api/auth/impersonate", {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ user_id: userId }),
    });
    await parseJson(res);
    // Nor is one made meanwhile, or a price read for them.
    clearLookupCaches();
    announceSessionChange("identity");
  });
}

/**
 * Stops the current operator impersonation session, after the work
 * registered with {@link beforeSignOut}: a book the impersonated person
 * was playing is closed as them, not reported as the restored account.
 *
 * @returns Resolves when impersonation ends.
 */
export async function stopImpersonate(): Promise<void> {
  await changeIdentity(async () => {
    // A save still waiting is the identity's being left, not the next one's.
    clearLookupCaches();
    const res = await fetch("/api/auth/impersonate", {
      method: "DELETE",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    });
    await parseJson(res);
    // Nor is one made meanwhile, or a price read for them.
    clearLookupCaches();
    announceSessionChange("identity");
  });
}

/**
 * User row from `GET /api/users` (administrator settings).
 */
export interface ListedUser {
  id: number;
  role: string;
  status: string;
  display_name: string | null;
  login_name: string | null;
  email?: string | null;
  has_password: boolean;
  /** True when the email address was proven by a link mailed to it. */
  email_verified?: boolean;
  /** `bounced` or `complaint` when mail to the address fails. */
  email_problem?: string | null;
  /** Non-expired portal session present (`true` even when idle). */
  online?: boolean;
  /** Most recent unexpired portal session activity (RFC 3339). Active vs idle is ~5 minutes. */
  last_active_at?: string | null;
  /** Durable last portal use (RFC 3339); survives logout. Null means never signed in. */
  last_seen_at?: string | null;
  /** True when a profile picture file is stored for this user. */
  has_avatar?: boolean;
  /** `auto`, `monogram`, `gravatar`, `upload`, or `sso:{id}`. */
  avatar_source?: string | null;
  /** SHA-256 hex of the contact email for Gravatar. */
  gravatar_hash?: string | null;
  /** IdP-supplied pictures the user can pick. */
  sso_pictures?: {
    identity_id: number;
    provider: string;
    picture_url: string;
    /** Same-origin 128 px copy of `picture_url`, when the server signed one. */
    picture_path?: string | null;
    last_used_at?: string | null;
  }[];
  /** Unfinished listen within ~30 minutes (waveform uses the last ~5 minutes). */
  listening?: {
    title: string | null;
    provider: string;
    last_listened_at: string;
  } | null;
  /** Linked storefront / integration accounts. */
  integrations?: {
    source: string;
    account_id: string;
    label: string | null;
  }[];
  /** What the user may do here: the member controls that apply to them. */
  controls?: MemberControls;
  /** Linked login identities (local + OIDC). */
  identities?: {
    provider: string;
    external_user_id: string;
    label: string | null;
  }[];
}

/** The book field a patron scope rule matches one value of. */
export type ScopeField = "genre" | "series" | "author" | "narrator" | "tag" | "collection";

/** Whether a patron scope rule lets matching books in or keeps them out. */
export type RuleEffect = "include" | "exclude";

/** One rule of a patron scope. */
export interface ScopeRule {
  /** The field the rule matches. */
  field: ScopeField;
  /** One value of the field, compared without case. */
  value: string;
  /** Include or exclude. */
  effect: RuleEffect;
}

/** Which part of the library a patron sees. */
export interface PatronScope {
  /** Visibility rules; empty means every book is visible. */
  rules: ScopeRule[];
  /**
   * Whether books a store or metadata file marks explicit are visible;
   * left out means `allow`.
   */
  explicit?: ExplicitContent;
}

/** Whether a patron sees books marked as explicit content. */
export type ExplicitContent = "allow" | "hide";

/** A patron's scope as `GET`/`PUT /api/users/{id}/scope` report it. */
export interface UserScope {
  /** The user. */
  user_id: number;
  /** The scope that applies: their own, or the library default. */
  scope: PatronScope;
  /** True when the user has their own scope. */
  own: boolean;
  /** False for an Owner or Administrator, who always see everything. */
  applies: boolean;
  /**
   * The version of the patron's scope; a write sends it back as
   * `expected_version` and is refused (409) when the scope changed since.
   */
  version: string;
}

/** The library's default scope as `GET`/`PUT /api/users/default-scope` report it. */
export interface DefaultScope {
  /** The scope patrons without their own follow. */
  scope: PatronScope;
  /** The version of the default; a write sends it back as `expected_version`. */
  version: string;
}

/**
 * Created / patched user response from RBAC provisioning APIs.
 */
export interface UserMutationResponse {
  ok: boolean;
  user: ListedUser;
  claim_ticket?: string | null;
  /** Magic-link URL for `/invite?ticket=…` when an invite was minted. */
  invite_url?: string | null;
  /** True when the invite was mailed to the user instead of returned. */
  invite_emailed?: boolean;
}

/**
 * Bootstrap response for the first owner.
 */
export interface BootstrapAdministratorResponse {
  ok: boolean;
  user_id: number;
  claim_ticket: string;
  invite_url?: string | null;
  login_name: string | null;
  has_password: boolean;
}

/**
 * Active auth session row visible to the current principal.
 */
export interface ListedSession {
  id: number;
  kind: "operator" | "portal" | string;
  created_at: string;
  expires_at: string;
  last_used_at?: string | null;
  elevated?: boolean;
  impersonating_user_id?: number | null;
  is_current?: boolean;
  client_label?: string | null;
  device_type?: string | null;
  user_agent?: string | null;
  /**
   * For a portal session: `browser`, `clerk` for a clerk's library card,
   * `player` for a player app's card, or `person_sync` for a branch's link
   * to the user's account (it only keeps the user's own state in step).
   */
  channel?: "browser" | "clerk" | "player" | "person_sync" | null;
}

/**
 * Lists users for administrator settings.
 *
 * @returns User rows (empty array when none).
 */
export async function listUsers(): Promise<ListedUser[]> {
  const res = await fetch("/api/users", { credentials: "include" });
  const body = await parseJson<{ users: ListedUser[] }>(res);
  return body.users ?? [];
}

/**
 * Creates the first Owner account when no owners (or legacy administrators) exist.
 *
 * @param body - Optional display/login/email/password fields for the new owner.
 * @returns Bootstrap result including the one-time invite magic link.
 */
export async function bootstrapAdministrator(body: {
  display_name?: string;
  login_name?: string;
  email?: string;
  password?: string;
}): Promise<BootstrapAdministratorResponse> {
  const res = await fetch("/api/auth/bootstrap", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Creates a first-party Bookclerk user.
 *
 * @param body - Role, profile fields, optional password, and invite choice.
 * @returns Created user plus optional one-time claim ticket.
 */
export async function createUser(body: {
  role?: string;
  display_name?: string;
  login_name?: string;
  email?: string;
  password?: string;
  mint_invite?: boolean;
}): Promise<UserMutationResponse> {
  const res = await fetch("/api/users", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Reads which part of the library a patron sees.
 *
 * @param id - The user.
 * @returns The scope that applies and where it comes from.
 */
export async function getUserScope(id: number): Promise<UserScope> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/scope`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Gives a patron their own scope, or with `null` returns them to the
 * library's default, if their scope is still at `expectedVersion`.
 *
 * @param id - The user.
 * @param scope - Their own scope, or `null`.
 * @param expectedVersion - The `version` the scope was read at.
 * @returns The scope after the change.
 * @throws ApiError With status 409 when someone changed the scope since it was read.
 */
export async function putUserScope(
  id: number,
  scope: PatronScope | null,
  expectedVersion: string,
): Promise<UserScope> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/scope`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ scope, expected_version: expectedVersion }),
  });
  return parseJson(res);
}

/**
 * Reads the library's default patron scope.
 *
 * @returns The default.
 */
export async function getDefaultScope(): Promise<DefaultScope> {
  const res = await fetch("/api/users/default-scope", { credentials: "include" });
  return parseJson(res);
}

/**
 * Replaces the library's default patron scope, if it is still at
 * `expectedVersion`.
 *
 * @param scope - The new default.
 * @param expectedVersion - The `version` the default was read at.
 * @returns The default after the change.
 * @throws ApiError With status 409 when someone changed the default since it was read.
 */
export async function putDefaultScope(
  scope: PatronScope,
  expectedVersion: string,
): Promise<DefaultScope> {
  const res = await fetch("/api/users/default-scope", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ scope, expected_version: expectedVersion }),
  });
  return parseJson(res);
}

/** One thing an administrator may allow or refuse a patron. */
export type MemberControl =
  "link_accounts" | "download" | "edit_metadata" | "upload" | "request_books" | "see_prices";

/** A value for every member control (`true` = allowed). */
export type MemberControls = Record<MemberControl, boolean>;

/** One patron's overrides; a missing control follows the library's default. */
export type ControlOverrides = Partial<Record<MemberControl, boolean>>;

/** A patron's member controls as `GET /api/users/{id}/controls` reports them. */
export interface UserControls {
  /** The user. */
  user_id: number;
  /** The library's default for every patron. */
  defaults: MemberControls;
  /** The controls set for this patron alone. */
  overrides: ControlOverrides;
  /** What applies to the user now. */
  effective: MemberControls;
  /** False for an Owner, who may always do everything. */
  applies: boolean;
  /**
   * True for a Member, who follows the library default; false for an
   * Administrator, whom only controls set for them alone limit.
   */
  follows_default: boolean;
}

/**
 * Reads what a patron may do.
 *
 * @param id - The user.
 * @returns The default, the patron's overrides and what applies.
 */
export async function getUserControls(id: number): Promise<UserControls> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/controls`, {
    credentials: "include",
  });
  return parseJson(res);
}

/** What a change does to one of a patron's controls. */
export type ControlChoice = "on" | "off" | "default";

/**
 * Changes some controls for one patron.
 *
 * Only the named controls change, so a concurrent edit of another control
 * is kept.
 *
 * @param id - The user.
 * @param changes - `on` or `off` for them alone, or `default` to follow the library's default.
 * @returns The controls after the change.
 */
export async function patchUserControls(
  id: number,
  changes: Partial<Record<MemberControl, ControlChoice>>,
): Promise<UserControls> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/controls`, {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ changes }),
  });
  return parseJson(res);
}

/**
 * Reads the library's default member controls.
 *
 * @returns The default.
 */
export async function getDefaultControls(): Promise<{ controls: MemberControls }> {
  const res = await fetch("/api/users/default-controls", { credentials: "include" });
  return parseJson(res);
}

/**
 * Changes some of the library's default member controls.
 *
 * Only the named controls change, so a concurrent edit of another control
 * is kept.
 *
 * @param changes - The controls to change and their new values.
 * @returns The default after the change.
 */
export async function patchDefaultControls(
  changes: Partial<MemberControls>,
): Promise<{ controls: MemberControls }> {
  const res = await fetch("/api/users/default-controls", {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ changes }),
  });
  return parseJson(res);
}

/** One thing an Owner may allow or refuse an Administrator. */
export type AdminControl =
  | "manage_members"
  | "set_patron_limits"
  | "library_scan"
  | "run_jobs"
  | "fix_catalog"
  | "invite_branches"
  | "approve_requests";

/** A value for every Administrator switch (`true` = allowed). */
export type AdminControls = Record<AdminControl, boolean>;

/** One Administrator's overrides; a missing switch follows the library's default. */
export type AdminControlOverrides = Partial<Record<AdminControl, boolean>>;

/** An Administrator's switches as `GET /api/users/{id}/admin-controls` reports them. */
export interface UserAdminControls {
  /** The user. */
  user_id: number;
  /** The library's default for every Administrator. */
  defaults: AdminControls;
  /** The switches set for this Administrator alone. */
  overrides: AdminControlOverrides;
  /** What applies to the user now (all off for anyone who isn't an Administrator or Owner). */
  effective: AdminControls;
  /** True only for an Administrator; an Owner may always do everything. */
  applies: boolean;
}

/**
 * Reads what an Administrator may do.
 *
 * @param id - The user.
 * @returns The default, the Administrator's overrides and what applies.
 */
export async function getUserAdminControls(id: number): Promise<UserAdminControls> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/admin-controls`, {
    credentials: "include",
  });
  return parseJson(res);
}

/** What a change does to one of an Administrator's switches. */
export type AdminSwitchChoice = "on" | "off" | "default";

/**
 * Changes some switches for one Administrator (Owner or operator only).
 *
 * Only the named switches change, so a concurrent edit of another switch
 * is kept.
 *
 * @param id - The user.
 * @param changes - `on` or `off` for them alone, or `default` to follow the library's default.
 * @returns The switches after the change.
 */
export async function patchUserAdminControls(
  id: number,
  changes: Partial<Record<AdminControl, AdminSwitchChoice>>,
): Promise<UserAdminControls> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/admin-controls`, {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ changes }),
  });
  return parseJson(res);
}

/**
 * Reads the library's default Administrator switches.
 *
 * @returns The default.
 */
export async function getDefaultAdminControls(): Promise<{ controls: AdminControls }> {
  const res = await fetch("/api/users/default-admin-controls", { credentials: "include" });
  return parseJson(res);
}

/**
 * Changes some of the library's default Administrator switches (Owner or operator only).
 *
 * Only the named switches change, so a concurrent edit of another switch
 * is kept.
 *
 * @param changes - The switches to change and their new values.
 * @returns The default after the change.
 */
export async function patchDefaultAdminControls(
  changes: Partial<AdminControls>,
): Promise<{ controls: AdminControls }> {
  const res = await fetch("/api/users/default-admin-controls", {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ changes }),
  });
  return parseJson(res);
}

/**
 * Updates a first-party user role, status, or profile fields.
 *
 * @param id - User id to patch.
 * @param body - Partial user fields accepted by the daemon.
 * @returns Patched user row.
 */
export async function patchUser(
  id: number,
  body: {
    role?: string;
    status?: string;
    display_name?: string;
    login_name?: string;
    email?: string;
  },
): Promise<UserMutationResponse> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}`, {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Mints a fresh one-time claim ticket for an existing active user.
 *
 * @param id - User id.
 * @returns One-time claim ticket.
 */
export async function mintUserClaimTicket(id: number): Promise<{
  ok: boolean;
  claim_ticket: string;
  invite_url?: string | null;
}> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/claim-ticket`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Mints a password-reset claim ticket and revokes the user's portal sessions.
 *
 * @param id - User id.
 * @returns Reset ticket plus count of revoked sessions.
 */
export async function resetUserPassword(id: number): Promise<{
  ok: boolean;
  claim_ticket: string;
  invite_url?: string | null;
  revoked_sessions: number;
}> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/reset-password`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Deletes a first-party user (operator / administrator provisioner).
 *
 * @param id - User id.
 * @returns Ack payload.
 */
export async function deleteUser(id: number): Promise<{ ok: boolean }> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}`, {
    method: "DELETE",
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Lists sessions for the current principal.
 *
 * @returns Active session rows.
 */
export async function listSessions(): Promise<ListedSession[]> {
  const res = await fetch("/api/auth/sessions", { credentials: "include" });
  const body = await parseJson<{ sessions: ListedSession[] }>(res);
  return body.sessions ?? [];
}

/**
 * Revokes one session visible to the current principal.
 *
 * @param id - Session id.
 * @returns Resolves when the revoke succeeds.
 */
export async function revokeSession(id: number): Promise<void> {
  const res = await fetch(`/api/auth/sessions/${encodeURIComponent(String(id))}`, {
    method: "DELETE",
    credentials: "include",
  });
  await parseJson(res);
}

/**
 * Sets a password for self or for a managed user.
 *
 * @param body - New password and optional target user id.
 * @returns Count of revoked sessions.
 */
export async function setPassword(body: {
  password: string;
  current_password?: string;
  user_id?: number;
}): Promise<{ ok: boolean; revoked_sessions: number }> {
  const res = await fetch("/api/auth/password", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Updates the signed-in user's display name and/or email.
 *
 * @param body - Fields to change; omitted keys are left unchanged.
 * @returns Updated profile snapshot from the daemon.
 */
export async function patchProfile(body: {
  display_name?: string;
  email?: string;
  avatar_source?: string;
}): Promise<{ ok: boolean; user: AuthMeUser }> {
  const res = await fetch("/api/auth/profile", {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Authenticated URL for a user's stored profile picture.
 *
 * @param userId - First-party `users.id`.
 * @param cacheKey - Optional cache-buster after upload.
 * @returns Path used by `<img src>`.
 */
export function userAvatarUrl(userId: number, cacheKey?: number): string {
  const base = `/api/users/${userId}/avatar`;
  return cacheKey ? `${base}?v=${cacheKey}` : base;
}

/**
 * Uploads a JPEG/PNG/WebP profile picture for the signed-in user.
 *
 * @param file - Image selected from the file picker.
 */
export async function uploadProfileAvatar(file: File): Promise<void> {
  const res = await fetch("/api/auth/profile/avatar", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": file.type || "application/octet-stream" },
    body: file,
  });
  await parseJson(res);
}

/**
 * Removes the signed-in user's stored profile picture.
 */
export async function deleteProfileAvatar(): Promise<void> {
  const res = await fetch("/api/auth/profile/avatar", {
    method: "DELETE",
    credentials: "include",
  });
  await parseJson(res);
}

/**
 * Signs in with username/password via `POST /api/auth/password`.
 *
 * @param login - Username or email.
 * @param password - Account password.
 * @returns Session cookie on success, or an MFA challenge when TOTP is enabled.
 */
export async function passwordLogin(
  login: string,
  password: string,
): Promise<{ ok: boolean; mfa?: { method: string; challenge_id: string } }> {
  const res = await fetch("/api/auth/password", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ login, password }),
  });
  return parseJson(res);
}

/**
 * Completes password+TOTP login via `POST /api/auth/totp/login`.
 *
 * @param challengeId - Challenge from the password-login MFA payload.
 * @param code - Six-digit authenticator code.
 * @returns Resolves when the session cookie is set.
 */
export async function totpLogin(challengeId: string, code: string): Promise<void> {
  const res = await fetch("/api/auth/totp/login", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ challenge_id: challengeId, code }),
  });
  await parseJson(res);
}

/**
 * Whether TOTP is confirmed for the current user.
 *
 * @returns `{ enabled }` for the signed-in user.
 */
export async function fetchTotpStatus(): Promise<{ enabled: boolean }> {
  const res = await fetch("/api/auth/totp", { credentials: "include" });
  return parseJson(res);
}

/**
 * Starts TOTP enrollment (pending secret, otpauth URL, QR SVG).
 *
 * @param currentPassword - Required when the portal session is older than the reauth window.
 * @returns Pending secret, otpauth URL, and QR SVG.
 */
export async function totpEnrollBegin(currentPassword?: string): Promise<{
  secret: string;
  otpauth_url: string;
  qr_svg: string;
}> {
  const res = await fetch("/api/auth/totp/enroll/begin", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(currentPassword ? { current_password: currentPassword } : {}),
  });
  return parseJson(res);
}

/**
 * Confirms the pending TOTP secret with an authenticator code.
 *
 * @param code - Six-digit code from the authenticator app.
 * @returns The ten recovery codes a first second factor brings, shown once;
 *   `undefined` when the user already had codes.
 */
export async function totpEnrollFinish(code: string): Promise<string[] | undefined> {
  const res = await fetch("/api/auth/totp/enroll/finish", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code }),
  });
  const answer = await parseJson<{ recovery_codes?: string[] }>(res);
  return answer.recovery_codes;
}

/**
 * How many unused recovery codes the current user has.
 *
 * @returns The count; 0 without a second factor.
 */
export async function fetchRecoveryCodeCount(): Promise<number> {
  const res = await fetch("/api/auth/recovery-codes", { credentials: "include" });
  const body = await parseJson<{ remaining: number }>(res);
  return body.remaining;
}

/**
 * Makes a new set of ten recovery codes, replacing the current set.
 *
 * @param currentPassword - Required when the portal session is older than the reauth window.
 * @returns The new codes, shown this once.
 */
export async function regenerateRecoveryCodes(currentPassword?: string): Promise<string[]> {
  const res = await fetch("/api/auth/recovery-codes", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(currentPassword ? { current_password: currentPassword } : {}),
  });
  const body = await parseJson<{ codes: string[] }>(res);
  return body.codes;
}

/**
 * Disables TOTP for the current user.
 *
 * @param currentPassword - Required when the portal session is older than the reauth window.
 * @returns Resolves when TOTP is disabled.
 */
export async function disableTotp(currentPassword?: string): Promise<void> {
  const res = await fetch("/api/auth/totp", {
    method: "DELETE",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(currentPassword ? { current_password: currentPassword } : {}),
  });
  await parseJson(res);
}

/**
 * Host-wide password second-factor policy (`daemon.auth.require_second_factor`).
 *
 * @returns Whether password login requires a second factor.
 */
export async function fetchMfaPolicy(): Promise<{ require_second_factor: boolean }> {
  const res = await fetch("/api/auth/mfa-policy", { credentials: "include" });
  return parseJson(res);
}

/**
 * Persists whether password login requires TOTP or a passkey (operator or
 * elevated Owner only).
 *
 * @param requireSecondFactor - When true, password-only sign-in is not enough once enrolled.
 * @returns Saved `{ require_second_factor }` flag.
 */
export async function putMfaPolicy(
  requireSecondFactor: boolean,
): Promise<{ require_second_factor: boolean }> {
  const res = await fetch("/api/auth/mfa-policy", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ require_second_factor: requireSecondFactor }),
  });
  return parseJson(res);
}

/**
 * Per-user Discover / default-view preferences.
 */
export interface UserPreferences {
  default_view: AppView;
  disabled_shelves: string[];
  discover_sort: CatalogSearchSort;
  discover_sort_dir: "asc" | "desc";
  /**
   * For search and the Discover shelves. `null` / omitted = browser language in
   * search and the languages the viewer listens in on the shelves (English when
   * none is known); `__all__` = no filter.
   */
  discover_language: string | null;
  /** Store ids hidden in Discover. Empty = all sources including future. */
  discover_excluded_sources: string[];
  /** Appearance: `system` follows the OS (fallback light); `light` / `dark` pin it. */
  theme: ThemePreference;
  /** The chart My Taste draws the taste as. */
  taste_chart: TasteChart;
  /** Whether books show how well they match the viewer's taste. */
  show_taste_match: boolean;
  /** How the Library shows its titles. */
  library_layout: LibraryLayout;
  /** How a store search shows its results. */
  store_search_layout: StoreSearchLayout;
  /** How Discover shows its suggestions. */
  discover_layout: DiscoverLayout;
}

/**
 * How the Library shows its titles: rows of covers by theme above every
 * title (`shelves`), every title as covers, or every title as a table row.
 */
export type LibraryLayout = "shelves" | "covers" | "list";

/** The Library's layouts, in the order its switcher lists them. */
export const LIBRARY_LAYOUTS: readonly LibraryLayout[] = ["shelves", "covers", "list"];

/**
 * The Library layout a stored or sent value names.
 *
 * @param raw - The value as the server sent it.
 * @returns The layout, shelves for anything unknown.
 */
export function normalizeLibraryLayout(raw: unknown): LibraryLayout {
  return LIBRARY_LAYOUTS.find((layout) => layout === raw) ?? "shelves";
}

/**
 * How a store search shows its results: covers, rows that say more about
 * each book, or a table of what each store asks for it.
 */
export type StoreSearchLayout = "covers" | "list" | "prices";

/** The store search layouts, in the order the switcher lists them. */
export const STORE_SEARCH_LAYOUTS: readonly StoreSearchLayout[] = ["covers", "list", "prices"];

/**
 * The store search layout a stored or sent value names.
 *
 * @param raw - The value as the server sent it.
 * @returns The layout, covers for anything unknown.
 */
export function normalizeStoreSearchLayout(raw: unknown): StoreSearchLayout {
  return STORE_SEARCH_LAYOUTS.find((layout) => layout === raw) ?? "covers";
}

/** How Discover shows its suggestions: one book in front of the shelves, or shelves alone. */
export type DiscoverLayout = "spotlight" | "shelves";

/** Every Discover layout, the usual one first. */
export const DISCOVER_LAYOUTS: readonly DiscoverLayout[] = ["spotlight", "shelves"];

/**
 * Reads a stored Discover layout.
 *
 * @param raw - The value the server sent.
 * @returns The layout; the usual one for a value this app does not know.
 */
export function normalizeDiscoverLayout(raw: unknown): DiscoverLayout {
  return DISCOVER_LAYOUTS.find((layout) => layout === raw) ?? "spotlight";
}

/** A chart My Taste can draw a taste as. */
export type TasteChart = "treemap" | "sunburst" | "bubbles";

/** The charts My Taste offers, in the order its switcher lists them. */
export const TASTE_CHARTS: readonly TasteChart[] = ["treemap", "sunburst", "bubbles"];

/**
 * The chart a stored or sent value names.
 *
 * @param raw - The value as the server sent it.
 * @returns The chart, the treemap for anything unknown.
 */
export function normalizeTasteChart(raw: unknown): TasteChart {
  return TASTE_CHARTS.find((chart) => chart === raw) ?? "treemap";
}

/**
 * One config key/value pair for `PATCH /api/settings`.
 */
export interface SettingsUpdate {
  key: string;
  value: string;
}

/**
 * Select option for a plugin setting.
 */
export interface PluginSettingChoice {
  value: string;
  label: string;
}

/**
 * Editable plugin setting descriptor from the settings API.
 *
 * For a plugin instance group the key is the bare `[[settings]]` key from the
 * plugin's manifest and `value` is the effective value (document over schema
 * default). A `secret` option never carries its value.
 */
export interface PluginSettingOption {
  key: string;
  label: string;
  /** String form of the value; for a `table` setting, the rows as JSON text. */
  value: string;
  value_type: "string" | "boolean" | "number" | "secret" | "table";
  choices?: PluginSettingChoice[];
  /** True for a `secret` setting; `value` is always empty. */
  secret?: boolean;
  /** For a secret setting, whether a sealed value is stored for the instance. */
  secret_set?: boolean;
  /** Columns of a `table` setting, in display order. */
  columns?: PluginSettingColumn[];
}

/**
 * One column of a `table` setting: the record field each row fills.
 */
export interface PluginSettingColumn {
  /** Field name in each row object. */
  key: string;
  /** Column heading. */
  label: string;
  value_type: "string" | "boolean" | "number";
  /** Dropdown values of an `enum` column. */
  choices?: PluginSettingChoice[];
  /** String form of the value a new row starts with. */
  default?: string;
  /** True when every row must have a value in this column. */
  required?: boolean;
}

/** One stored cell of a `table` setting row. */
export type SettingCellValue = string | number | boolean;

/** One stored row of a `table` setting, keyed by column. */
export type SettingRow = Record<string, SettingCellValue>;

/** One value in a plugin instance document. */
export type InstanceSettingValue = SettingCellValue | SettingRow[];

/**
 * This node's deployment of a plugin instance, with its latest observation.
 */
export interface PluginDeploymentView {
  deployment_id: string;
  node_id: string;
  /**
   * `present` / `absent` when an operator manages the instance (the Enabled
   * switch), `placed` / `unplaced` when the library scheduler does. The
   * host runs it for `present` and `placed`.
   */
  desired: "present" | "absent" | "placed" | "unplaced" | string;
  revision: number;
  /** `materialized`, `running`, `healthy`, `error`, or `retired` when observed. */
  status?: string;
  detail?: string;
  applied_config_revision?: number;
  observed_at?: string;
}

/**
 * Scheduler placement of a plugin instance: the operator's intent and the
 * last scheduler pass's result.
 */
export interface PluginPlacementView {
  /**
   * Nodes that should run the instance: a count (0 stops every replica) or
   * `"all"` (every live, schedulable host with budget room).
   */
  replicas: number | "all";
  /** Label constraints (`nas`, `zone=eu`, `!slow`, `host=<id>`). */
  constraints: string[];
  /** Compare-and-swap revision of the intent. */
  revision: number;
  /** Replicas the last scheduler pass placed. */
  placed: number;
  /** Why fewer than requested are placed; empty when satisfied. */
  detail: string;
  scheduled_at: string;
  updated_at: string;
}

/**
 * Settings group for one plugin instance, or for a bootstrap database adapter.
 */
export interface PluginSettingsGroup {
  id: string;
  /** Handler family (`source`, `integration`, `output`, `database`). */
  family: string;
  /** Provenance-qualified PluginKey when this row came from a discovered install. */
  plugin_key?: string;
  /** Host-evaluated provenance (`platform_bundled`, `verified_staged`, `installed`, …). */
  provenance?: string;
  /** Same-origin logo for Settings list rows (embedded, or a copy of the remote logo). */
  logo?: string;
  /** What the plugin is for, from its installed manifest. */
  description?: string;
  /** The plugin's own name from its manifest; absent when it is not on this node. */
  name?: string;
  /** The installed version; absent when the plugin is not on this node. */
  version?: string;
  /** What it provides, as entrypoint wire names (`storefront`, `notifier`, …). */
  entrypoints?: string[];
  settings: PluginSettingOption[];
  /** Instance this group edits; absent for a `config.toml`-backed database adapter. */
  plugin_instance_id?: string;
  /** Operator-facing instance name, when set. */
  display_name?: string;
  /** True when a bare plugin key or alias routes to this instance. */
  is_default?: boolean;
  /** Instance document revision for compare-and-swap writes. */
  config_revision?: number;
  /** This node's deployment of the instance, when one exists. */
  deployment?: PluginDeploymentView;
  /** Scheduler placement; absent when the instance is managed by hand. */
  placement?: PluginPlacementView;
  /** Nodes whose deployment of the instance is `present`. */
  present_on?: string[];
  /** How a storage destination follows outside changes; absent until its first sync pass. */
  storage_sync?: StorageSyncView;
  /** The models a model plugin offers, as this node has them; absent for other plugins. */
  models?: PluginModelsView;
  /** True when the plugin is a notifier that can check its own deliverability. */
  deliverability_check?: boolean;
}

/**
 * Where one offered model stands on the answering node: `not_installed`
 * (another model is chosen), `checking`, `downloading`, `waiting` (the last
 * download failed and is tried again), `downloads_off` (chosen, but this
 * node does not download models) or `installed`.
 */
export type ModelInstallState =
  "not_installed" | "checking" | "downloading" | "waiting" | "downloads_off" | "installed";

/** One model a model plugin offers. */
export interface OfferedModelView {
  /** The model id: the value the choosing setting takes. */
  id: string;
  /** Name shown in the picker. */
  label: string;
  /** One sentence on what the model is good for. */
  summary: string;
  /** Bytes downloaded and kept on disk. */
  download_bytes: number;
  /** Memory the plugin needs while the model is loaded, in bytes. */
  memory_bytes: number;
  /** False when the model needs more memory than the plugin may use on this node. */
  fits: boolean;
  /** Where the model stands on this node. */
  state: ModelInstallState;
  /** Bytes on disk so far, while `state` is `downloading`. */
  received_bytes?: number;
  /** Why the last download failed, while `state` is `waiting`. */
  detail?: string;
}

/** The models a model plugin offers, as the answering node has them. */
export interface PluginModelsView {
  /** Key of the instance setting that chooses the model. */
  setting: string;
  /** The model the setting names now. */
  chosen: string;
  /** Memory the plugin may use on this node, in bytes. */
  memory_ceiling_bytes: number;
  /** Every offered model, ascending by id. */
  models: OfferedModelView[];
}

/**
 * How a destination notices changes made outside Bookclerk: its change feed
 * and its scheduled listings.
 */
export interface StorageSyncView {
  /** `off` (listings alone), `healthy`, `gap` (a listing runs at once) or `failing`. */
  feed_state: "off" | "healthy" | "gap" | "failing";
  /** The last feed failure. */
  feed_error?: string;
  /** RFC 3339 time the feed was last read. */
  feed_checked_at?: string;
  /** RFC 3339 time the last listing finished. */
  listed_at?: string;
  /** RFC 3339 time the next scheduled listing is due. */
  next_listing_at?: string;
  /** True while a listing is in progress. */
  listing_in_progress: boolean;
  /** Why the last listing failed or its removals were held back. */
  listing_error?: string;
  /** Files the destination held after the last listing or feed page. */
  objects: number;
}

/**
 * Instance document as `GET /api/config/plugin-instances/{id}/config` returns it.
 */
export interface PluginInstanceConfig {
  plugin_instance_id: string;
  plugin_key: string;
  revision: number;
  /** Stored settings (operator writes only; defaults are not stored). */
  settings: Record<string, InstanceSettingValue>;
  /** Secret refs (names only). */
  secret_refs: { key: string; name: string }[];
  /** Schema defaults under the stored settings. */
  effective: Record<string, unknown>;
}

/**
 * Body for `PUT /api/config/plugin-instances/{id}/config`.
 */
export interface PluginInstanceConfigWrite {
  expected_revision: number;
  settings: Record<string, InstanceSettingValue>;
  secret_refs: { key: string; name: string }[];
  /** Secret values to seal; never echoed back. */
  secrets?: Record<string, string>;
}

/**
 * Flat config map plus per-plugin setting groups.
 */
export interface SettingsResponse {
  settings: Record<string, string>;
  effective?: Record<string, string>;
  plugins: PluginSettingsGroup[];
  /** Host max jail CPU in cores (2 d.p.; equals logical CPU count). */
  host_cpu_cores_max?: number;
  /** Optional global per-jail CPU ceiling in cores. */
  jail_cpu_cores?: number | null;
  /**
   * `core.output` document revision the `output.*` values were read from; send it
   * as `expected_output_revision`. `effective["output.revision"]` is the revision
   * this host has applied, which can lag the document. Absent when the server
   * could not read `core.output`; the `output.*` values are then missing too and
   * must not be edited.
   */
  output_revision?: number;
  /** Where a sample book would be saved under those `output.*` values; absent with them. */
  output_example?: OutputExample;
}

/** Where a sample book would be saved, inside a storage destination. */
export interface OutputExample {
  /** Its folders, outermost first. */
  folders: string[];
  /** The audio file; the first chapter's when each chapter is a file. */
  file: string;
}

/**
 * Plugin consent grant shape serialized by the daemon.
 */
export interface PluginGrant {
  pluginKey?: string;
  pluginId: string;
  /** Exported entrypoints the operator approved (`storefront`, `cli`, …). */
  entrypoints: string[];
  /**
   * Consent scopes: which events it may receive and send, and whether it
   * learns who they are about.
   */
  scopes: string[];
  /** Scopes an Administrator reviewed and turned down. */
  refusedScopes?: string[];
  /** Approved `[triggers].jobs` types. */
  jobs?: string[];
  networkMode: string;
  domains: string[];
  manifestDomains?: string[];
  operatorAddedDomains?: string[];
  operatorDeniedDomains?: string[];
  tcp?: { host: string; ports: number[] }[];
  operatorAddedTcp?: { host: string; ports: number[] }[];
  operatorDeniedTcp?: { host: string; ports: number[] }[];
  addressCidrs?: string[];
  operatorAddedCidrs?: string[];
  operatorDeniedCidrs?: string[];
  allowUndeclaredPublicRedirects?: boolean;
  /**
   * Hosts that receive the plugin's own `User-Agent`; every other request
   * carries the host's. Absent on a grant approved before this permission
   * existed, which keeps whatever the plugin declares.
   */
  ownUserAgentHosts?: string[];
  /** The plugin's reason for `ownUserAgentHosts`, from `plugin.toml`. */
  ownUserAgentReason?: string;
  /** The plugin's `[capabilities.host_env]` reason, from `plugin.toml`. */
  hostEnvReason?: string;
  /** The plugin's `[capabilities.host_files]` reason, from `plugin.toml`. */
  hostFilesReason?: string;
  /** The plugin's `[capabilities.media_hosts]` reason, from `plugin.toml`. */
  mediaHostsReason?: string;
  /** Blob names each `metrics:<BINDING>` dataset sends as metric attributes. */
  metricsBlobs?: Record<string, string[]>;
  /**
   * Where the operator points approved `host_file:<path>` paths instead:
   * manifest path to an absolute path on the computer that runs the plugin.
   */
  hostFileTargets?: Record<string, string>;
  /**
   * Where the operator mapped each approved `bucket:<BINDING>` binding: a
   * storage destination and the prefix inside it the plugin is confined to.
   */
  bucketTargets?: Record<string, BucketTarget>;
  authorityRevision?: string;
  bindings: string[];
  compatibilityFlags: string[];
  approvedAt: string;
  cpuMs?: number;
  subrequests?: number;
  diskMib?: number;
  memoryMib?: number;
  /** Jail CPU in cores (2 d.p.) from the daemon. */
  cpuCores?: number;
  /** Extra process/thread budget beyond launcher overhead (native). */
  extraProcesses?: number;
}

/** One consent scope a plugin asks for. */
export interface ConsentScope {
  /** The scope's name, sent back to approve it (`activity.progress:read`). */
  scope: string;
  /** What it allows, starting with a verb. */
  sentence: string;
  /** True when it covers what patrons do, or names someone. */
  sensitive: boolean;
  /** True when the plugin cannot run without it. */
  required: boolean;
  /** The scope this one adds who the event is about to. */
  extends?: string;
  /** The plugin author's reasons, from `plugin.toml`. */
  reasons: string[];
  /** Event types the scope lets through. */
  events: string[];
}

/**
 * Branded display metadata for a plugin consent dialog.
 */
export interface PluginConsentBrand {
  name: string;
  bg?: string | null;
  fg?: string | null;
  accent?: string | null;
  logo?: string | null;
}

/**
 * Host-capped consent limit defaults (workerd budgets + shared jail/disk).
 *
 * Jail CPU fields are cores (2 d.p.) from the daemon — no percent conversion.
 */
export interface PluginConsentLimits {
  cpu_ms: number;
  subrequests: number;
  max_cpu_ms: number;
  max_subrequests: number;
  disk_mib: number;
  max_disk_mib: number;
  memory_mib: number;
  max_memory_mib: number;
  /** Manifest / default jail CPU in cores. */
  cpu_cores: number;
  /** Host max jail CPU in cores. */
  max_cpu_cores: number;
  /** Optional Settings global jail CPU ceiling in cores. */
  jail_cpu_cores?: number | null;
  /** Default extra process/thread budget (native). */
  extra_processes: number;
  /** Host hard cap for extra process budget. */
  max_extra_processes: number;
  known_bindings: string[];
}

/**
 * Network/capability consent status for a plugin.
 */
export interface PluginConsentResponse {
  plugin_id: string;
  plugin_key?: string;
  provenance?: string;
  /** Guest runtime: `native` or `workerd`. */
  runtime: string;
  request: PluginGrant;
  /** What the request's consent scopes mean, one row per scope. */
  scopes?: ConsentScope[];
  covered: boolean;
  summary: string[];
  existing?: PluginGrant;
  /**
   * What the request asks for beyond the stored grant (a plugin upgrade that
   * widened its capabilities); absent when no grant is stored. The plugin runs
   * under the stored grant until these are approved.
   */
  pending?: PluginConsentPending;
  brand?: PluginConsentBrand;
  limits: PluginConsentLimits;
  /** The `User-Agent` the host sends, except to the request's `ownUserAgentHosts`. */
  host_user_agent?: string;
  /**
   * The destination each network setting names on each instance and whether it
   * is approved. A `pending` row is unreachable until approved, and `covered` is
   * false while one is.
   */
  setting_destinations?: PluginSettingDestination[];
  /**
   * Storage destinations deployed on this node, for mapping the request's
   * `bucket:<BINDING>` bindings; absent when the plugin declares no buckets.
   */
  bucket_destinations?: BucketDestinationOption[];
}

/** Where one bucket binding points: a storage destination and a prefix in it. */
export interface BucketTarget {
  /** Plugin instance id of the storage destination. */
  destination: string;
  /** Prefix inside the destination; never empty, stored with a trailing `/`. */
  prefix: string;
}

/** A storage destination a bucket binding can be mapped to. */
export interface BucketDestinationOption {
  /** Plugin instance id. */
  id: string;
  /** Display name, or the plugin when the instance has none. */
  label: string;
}

/** Where a setting's destination points, which decides how the grant reaches it. */
export type SettingDestinationScope = "name" | "publicAddress" | "localAddress" | "restricted";

/** One network setting's destination on one plugin instance. */
export interface PluginSettingDestination {
  /** The instance whose settings name it; absent while the plugin has no instance. */
  instanceId?: string;
  /** The setting key the grant is stored under. */
  setting: string;
  /** The setting's label. */
  label: string;
  /** `fetch` (HTTP requests) or `tcp` (a raw socket). */
  network: "fetch" | "tcp";
  /** `scheme://host:port` for a fetch, `host:port` for TCP; absent when unset or invalid. */
  destination?: string;
  /**
   * `name` may resolve to a local-network address for this name only;
   * `localAddress` is exactly that one local-network address; `restricted`
   * (loopback, link-local, `localhost`) also needs an address grant.
   */
  scope?: SettingDestinationScope;
  /** True for an `https` fetch; false trusts the network's DNS answer. */
  tls?: boolean;
  /** Approval state of the destination. */
  state: "approved" | "pending" | "unset" | "invalid";
  /** Why the value names no destination, when `state` is `invalid`. */
  error?: string;
}

/** A setting destination the operator approves, as the consent response shows it. */
export interface PluginSettingDestinationApproval {
  /** The setting key. */
  setting: string;
  /** The destination exactly as `PluginSettingDestination.destination` shows it. */
  destination: string;
}

/** The difference between a plugin's request and its stored grant. */
export interface PluginConsentPending {
  /** Operator-facing lines naming every capability awaiting consent (the CLI prints the same). */
  lines: string[];
  /** Fetch host patterns the request adds (`*` is any public host). */
  domains: string[];
  /** TCP `host:ports` the request adds, narrowed to the new ports. */
  tcp: { host: string; ports: number[] }[];
  /** CIDRs the request adds. */
  addressCidrs: string[];
  /** Whether the request newly asks to follow undeclared public redirects. */
  allowUndeclaredPublicRedirects: boolean;
}

function consentQuery(pluginKey?: string): string {
  const trimmed = pluginKey?.trim();
  if (!trimmed) return "";
  return `?plugin_key=${encodeURIComponent(trimmed)}`;
}

/**
 * Loads network/capability consent status for a plugin before enable.
 *
 * Call from Settings when an operator reviews domains/bindings that still need
 * approval; `covered` is false until approvePluginConsent succeeds.
 *
 * @param id - Display alias from Settings.
 * @param pluginKey - Provenance-qualified PluginKey when the alias is ambiguous.
 * @returns Current consent request payload and whether it already covers the ask.
 */
export async function fetchPluginConsent(
  id: string,
  pluginKey?: string,
): Promise<PluginConsentResponse> {
  const res = await fetch(
    `/api/plugins/${encodeURIComponent(id)}/consent${consentQuery(pluginKey)}`,
    {
      credentials: "include",
    },
  );
  return parseJson<PluginConsentResponse>(res);
}

/**
 * Approves network consent for a plugin.
 *
 * @param id - Display alias from Settings.
 * @param grant - Operator-approved grant overlay; omitted fields keep defaults.
 * @param pluginKey - Provenance-qualified PluginKey when the alias is ambiguous.
 * @param settingDestinations - Setting destinations to approve; one left out
 *   stays pending, and omitting the list keeps earlier approvals that a setting
 *   still names.
 * @param turnOff - Accept that `scopes` leaves out one the plugin needs, which
 *   turns the plugin off; without it the server refuses such an approval.
 * @returns Updated consent response after approval.
 */
export async function approvePluginConsent(
  id: string,
  grant?: {
    networkMode: string;
    domains: string[];
    tcp?: { host: string; ports: number[] }[];
    addressCidrs?: string[];
    allowUndeclaredPublicRedirects?: boolean;
    ownUserAgentHosts?: string[];
    bindings: string[];
    /** Manifest path to the operator's target; an empty value reads the manifest path. */
    hostFileTargets?: Record<string, string>;
    /** Bucket binding to the destination and prefix it maps to. */
    bucketTargets?: Record<string, BucketTarget>;
    compatibilityFlags: string[];
    cpuMs?: number;
    subrequests?: number;
    diskMib?: number;
    memoryMib?: number;
    cpuCores?: number;
    extraProcesses?: number;
    /** Scopes to approve; a requested one left out is refused. */
    scopes?: string[];
  },
  pluginKey?: string,
  settingDestinations?: PluginSettingDestinationApproval[],
  turnOff?: boolean,
): Promise<PluginConsentResponse> {
  const res = await fetch(
    `/api/plugins/${encodeURIComponent(id)}/consent${consentQuery(pluginKey)}`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        approve: true,
        ...(grant ? { grant } : {}),
        ...(settingDestinations ? { setting_destinations: settingDestinations } : {}),
        ...(turnOff ? { turn_off: true } : {}),
      }),
    },
  );
  return parseJson<PluginConsentResponse>(res);
}

function normalizeCatalogSort(raw: unknown): CatalogSearchSort {
  const s = typeof raw === "string" ? raw.trim().toLowerCase() : "";
  if (
    s === "popularity" ||
    s === "rating" ||
    s === "title" ||
    s === "author" ||
    s === "price" ||
    s === "length"
  ) {
    return s;
  }
  return "relevance";
}

function normalizeCatalogSortDir(raw: unknown): "asc" | "desc" {
  return typeof raw === "string" && raw.trim().toLowerCase() === "asc" ? "asc" : "desc";
}

function parsePreferencesBody(body: {
  default_view?: string;
  disabled_shelves?: string[];
  discover_sort?: string;
  discover_sort_dir?: string;
  discover_language?: string | null;
  discover_excluded_sources?: string[];
  theme?: string;
  taste_chart?: string;
  show_taste_match?: boolean;
  library_layout?: string;
  store_search_layout?: string;
  discover_layout?: string;
}): UserPreferences {
  return {
    default_view: normalizeView(body.default_view),
    disabled_shelves: Array.isArray(body.disabled_shelves)
      ? body.disabled_shelves.filter((x): x is string => typeof x === "string")
      : [],
    discover_sort: normalizeCatalogSort(body.discover_sort),
    discover_sort_dir: normalizeCatalogSortDir(body.discover_sort_dir),
    discover_language:
      typeof body.discover_language === "string" && body.discover_language.trim()
        ? body.discover_language.trim()
        : null,
    discover_excluded_sources: Array.isArray(body.discover_excluded_sources)
      ? body.discover_excluded_sources.filter((x): x is string => typeof x === "string")
      : [],
    theme: normalizeThemePreference(body.theme),
    taste_chart: normalizeTasteChart(body.taste_chart),
    show_taste_match: body.show_taste_match !== false,
    library_layout: normalizeLibraryLayout(body.library_layout),
    store_search_layout: normalizeStoreSearchLayout(body.store_search_layout),
    discover_layout: normalizeDiscoverLayout(body.discover_layout),
  };
}

/**
 * Loads the signed-in user's preferences.
 *
 * @returns Normalized {@link UserPreferences}.
 */
export async function fetchPreferences(): Promise<UserPreferences> {
  const res = await fetchWithTimeout(
    "/api/preferences",
    { credentials: "include" },
    8_000,
    "Preferences",
  );
  return parsePreferencesBody(await parseJson(res));
}

/**
 * Partially updates the signed-in user's preferences.
 *
 * @param body - Fields to patch (`discover_language: null` clears to browser default).
 * @returns Updated preferences after save.
 */
export async function patchPreferences(body: {
  default_view?: AppView;
  disabled_shelves?: string[];
  discover_sort?: CatalogSearchSort;
  discover_sort_dir?: "asc" | "desc";
  /** Pass `null` to clear to browser default. */
  discover_language?: string | null;
  discover_excluded_sources?: string[];
  theme?: ThemePreference;
  taste_chart?: TasteChart;
  show_taste_match?: boolean;
  library_layout?: LibraryLayout;
  store_search_layout?: StoreSearchLayout;
  /** New Discover layout. */
  discover_layout?: DiscoverLayout;
}): Promise<UserPreferences> {
  const res = await fetchWithTimeout(
    "/api/preferences",
    {
      method: "PATCH",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    8_000,
    "Save preferences",
  );
  return parsePreferencesBody(await parseJson(res));
}

/**
 * Loads operator settings groups and plugin option schemas for the Settings page.
 *
 * @returns Core settings plus per-plugin option groups.
 */
export async function fetchSettings(): Promise<SettingsResponse> {
  const res = await fetch("/api/settings", { credentials: "include" });
  return parseJson<SettingsResponse>(res);
}

/**
 * Applies a batch of operator setting key/value updates from the Settings form.
 *
 * The batch is one authority. File-backed keys (listen, auth, plugins) are not
 * combined with `events.*` or `output.*`, which the daemon stores as the
 * `core.events` and `core.output` documents in the library database; a mixed
 * batch is rejected with 400 and a lost compare-and-swap with 409.
 *
 * @param body - List of `{ key, value }` updates (plugin knobs use dotted keys).
 * @returns Refreshed settings payload after the patch.
 */
/**
 * Reads a plugin instance's stored document.
 *
 * @param instanceId - Plugin instance id.
 * @returns Stored settings, secret refs, and the document revision.
 */
export async function fetchPluginInstanceConfig(instanceId: string): Promise<PluginInstanceConfig> {
  const res = await fetch(`/api/config/plugin-instances/${encodeURIComponent(instanceId)}/config`, {
    credentials: "include",
  });
  return parseJson<PluginInstanceConfig>(res);
}

/**
 * Replaces a plugin instance's document (compare-and-swap on `expected_revision`).
 *
 * Secrets in `body.secrets` are sealed server-side and referenced by name;
 * the response never carries them.
 *
 * @param instanceId - Plugin instance id.
 * @param body - New document plus secrets to seal.
 * @returns The committed revision.
 */
export async function putPluginInstanceConfig(
  instanceId: string,
  body: PluginInstanceConfigWrite,
): Promise<{ plugin_instance_id: string; revision: number }> {
  const res = await fetch(`/api/config/plugin-instances/${encodeURIComponent(instanceId)}/config`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Whether a storage instance is a drop folder, which Bookclerk takes books
 * from, rather than a destination it writes them to. Operator only.
 *
 * @param instanceId - The storage plugin's instance.
 * @returns True for a drop folder.
 */
export async function isDropFolder(instanceId: string): Promise<boolean> {
  const res = await fetchRetryingBusy(
    `/api/config/plugin-instances/${encodeURIComponent(instanceId)}/intake`,
    { credentials: "include" },
  );
  return (await parseJson<{ intake: object | null }>(res)).intake !== null;
}

/**
 * Sets whether a plugin instance should run on a host (the enable switch).
 *
 * @param instanceId - Plugin instance id.
 * @param nodeId - Target node id.
 * @param desired - `present` to run it there, `absent` to retire it.
 * @param expectedRevision - Deployment revision last observed, for compare-and-swap.
 * @returns The deployment row after the write.
 */
export async function putPluginDeployment(
  instanceId: string,
  nodeId: string,
  desired: "present" | "absent",
  expectedRevision?: number,
): Promise<PluginDeploymentView> {
  const res = await fetch(
    `/api/config/plugin-instances/${encodeURIComponent(instanceId)}/deployments/${encodeURIComponent(nodeId)}`,
    {
      method: "PUT",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ desired, expected_revision: expectedRevision }),
    },
  );
  return parseJson<PluginDeploymentView>(res);
}

/**
 * Hands an instance's deployments to the library scheduler, or changes its
 * placement (compare-and-swap on `expected_revision`; 0 creates).
 *
 * @param instanceId - Plugin instance id.
 * @param body - Replica count, label constraints, and the revision last seen.
 * @returns The stored placement.
 */
export async function putPluginPlacement(
  instanceId: string,
  body: { replicas: number | "all"; constraints: string[]; expected_revision: number },
): Promise<{ plugin_instance_id: string; placement: PluginPlacementView }> {
  const res = await fetch(
    `/api/config/plugin-instances/${encodeURIComponent(instanceId)}/placement`,
    {
      method: "PUT",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
  );
  return parseJson(res);
}

/**
 * Drops an instance's placement: its deployments stay as they are and the
 * Enabled switch manages them again.
 *
 * @param instanceId - Plugin instance id.
 * @returns Whether a placement was removed.
 */
export async function deletePluginPlacement(
  instanceId: string,
): Promise<{ plugin_instance_id: string; deleted: boolean }> {
  const res = await fetch(
    `/api/config/plugin-instances/${encodeURIComponent(instanceId)}/placement`,
    { method: "DELETE", credentials: "include" },
  );
  return parseJson(res);
}

/**
 * A plugin's guided setup (`[provisioning]` in its `plugin.toml`), as
 * `GET /api/config/plugin-instances/{id}/provisioning` returns it.
 */
export interface ProvisioningView {
  /** The provider the grant is for, lowercase (`cloudflare`). */
  provider: string;
  /** Grants the plugin accepts (`api_token`). */
  grants: string[];
  /** Where the operator creates a token at the provider. */
  token_url?: string | null;
  /** Permissions a pasted token needs, one line each. */
  token_permissions: string[];
  /** Setting keys the screen asks for before running. */
  inputs: string[];
  /** Setting keys the plugin may write back. */
  outputs: string[];
  /** Whether the plugin removes what it created before the instance goes. */
  deprovision: boolean;
}

/**
 * Reads whether an instance's plugin offers a guided setup on this server.
 *
 * @param instanceId - Plugin instance id.
 * @returns The plugin's `[provisioning]` table, or `null` when it has none.
 */
export async function fetchPluginInstanceProvisioning(
  instanceId: string,
): Promise<ProvisioningView | null> {
  const res = await fetch(
    `/api/config/plugin-instances/${encodeURIComponent(instanceId)}/provisioning`,
    { credentials: "include" },
  );
  const body = await parseJson<{
    plugin_instance_id: string;
    provisioning?: ProvisioningView | null;
  }>(res);
  return body.provisioning ?? null;
}

/**
 * What a guided setup run stored.
 */
export interface PluginInstanceProvisioned {
  plugin_instance_id: string;
  /** Revision after the write. */
  revision: number;
  /** Scalar settings now stored. */
  settings: Record<string, InstanceSettingValue>;
  /** Secret refs now stored (names only). */
  secret_refs: { key: string; name: string }[];
  /** What the plugin did, one line each. */
  summary: string[];
}

/**
 * Runs an instance's guided setup with a pasted API token.
 *
 * The token is used for this run only; the server never stores or echoes it.
 *
 * @param instanceId - Plugin instance id.
 * @param body - The revision last seen, the token and the operator's inputs.
 * @returns The stored settings and the plugin's summary.
 */
export async function provisionPluginInstance(
  instanceId: string,
  body: {
    expected_revision: number;
    token: string;
    inputs: Record<string, InstanceSettingValue>;
  },
): Promise<PluginInstanceProvisioned> {
  const res = await fetch(
    `/api/config/plugin-instances/${encodeURIComponent(instanceId)}/provision`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        expected_revision: body.expected_revision,
        grant: { kind: "api_token", token: body.token },
        inputs: body.inputs,
      }),
    },
  );
  return parseJson(res);
}

/**
 * How one deliverability check or piece of advice came out: `failed` needs a
 * fix, `warning` could be better, `skipped` did not run.
 */
export type DeliverabilityOutcome = "passed" | "warning" | "failed" | "skipped";

/** One checker's result in a deliverability report. */
export interface DeliverabilityCheck {
  /** The checker's name. */
  service: string;
  /** How it came out. */
  outcome: DeliverabilityOutcome;
  /** One line on the result. */
  summary: string;
  /** The checker's full report, when it has one. */
  report_url?: string;
}

/** One thing to do, merged from every check. */
export interface DeliverabilityAdvice {
  /** `failed` is a fix, `warning` an improvement, `passed` already right. */
  outcome: DeliverabilityOutcome;
  /** Short heading. */
  title: string;
  /** What to change and where. */
  detail: string;
  /** The checks that raised it. */
  sources: string[];
}

/** What a notifier's deliverability check found. */
export interface DeliverabilityReport {
  /** One entry per checker. */
  checks: DeliverabilityCheck[];
  /** What to do, most urgent first. */
  advice: DeliverabilityAdvice[];
}

/**
 * Asks a notifier to check how well its messages would be delivered: it
 * sends a sample through each checker it supports and merges the results.
 * Takes up to two minutes.
 *
 * @param instanceId - The notifier's plugin instance id.
 * @returns The checks and the merged advice.
 */
export async function checkNotifierDeliverability(
  instanceId: string,
): Promise<DeliverabilityReport> {
  const res = await fetch(
    `/api/notifications/notifiers/${encodeURIComponent(instanceId)}/deliverability`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    },
  );
  return parseJson(res);
}

/**
 * Asks an instance's plugin to remove what its guided setup created.
 *
 * @param instanceId - Plugin instance id.
 * @param token - A fresh API token when the stored credentials cannot do it;
 *   omitted to use them.
 * @returns Confirmation that the plugin removed it.
 */
export async function deprovisionPluginInstance(
  instanceId: string,
  token?: string,
): Promise<{ plugin_instance_id: string; deprovisioned: boolean }> {
  const res = await fetch(
    `/api/config/plugin-instances/${encodeURIComponent(instanceId)}/deprovision`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(token ? { grant: { kind: "api_token", token } } : {}),
    },
  );
  return parseJson(res);
}

/**
 * A node's runtime document (`node.runtime`): its label, the share of its
 * detected capacity the scheduler may commit, and the drain switch.
 */
export interface NodeRuntimeView {
  label: string;
  /** Share of detected CPU the scheduler may commit (1..=100). */
  cpu_budget_percent: number;
  /** Share of detected memory the scheduler may commit (1..=100). */
  memory_budget_percent: number;
  /** False drains the node: nothing new is placed there. */
  schedulable: boolean;
}

/** A node's latest heartbeat (every 15 s while its daemon runs). */
export interface NodeStatusView {
  heartbeat_at: string;
  started_at: string;
  interval_ms: number;
  /** Detected CPU capacity in millicores. */
  cpu_millicores: number;
  /** Detected memory in bytes, when the node could read it. */
  memory_bytes: number | null;
  cpu_budget_millicores: number;
  memory_budget_bytes: number | null;
  schedulable: boolean;
  /** Measured CPU in use since the previous heartbeat. */
  cpu_used_millicores: number | null;
  /** Measured memory available to new work. */
  memory_available_bytes: number | null;
  files_dir_free_bytes: number | null;
  /** Sum of the running guests' jail ceilings. */
  reserved: { memory_bytes: number; cpu_millicores: number };
  running_guests: number;
  /** Recent online fraction in parts per million (decays over about a day). */
  availability_ppm: number;
  /**
   * The address other installs reach a branch at, as its heartbeat last
   * reported it; null for a local branch and for a shared node.
   */
  public_origin?: string | null;
}

/** How a node relates to the library. */
export type BranchRelationship = "shared_branch" | "remote_branch" | "local_branch";

/** One library node as `GET /api/config/nodes` returns it. */
export interface ConfigNodeView {
  node_id: string;
  target: string;
  /** Operator labels. */
  labels: string[];
  /** Labels every node carries (`node=<id>`, `target=<target>`). */
  implicit_labels: string[];
  /** True while the node's daemon heartbeats. */
  live: boolean;
  runtime: NodeRuntimeView;
  /** Latest heartbeat; null when the node's daemon never ran. */
  status: NodeStatusView | null;
  software_version?: string;
  /** True for the node serving this request. */
  this_node: boolean;
  /** `shared` (shares the database) or `branch` (its own database, enrolled to contribute). */
  kind: "shared" | "branch";
  /**
   * `shared_branch` (shares the database), `remote_branch` (a branch that
   * reports a public address) or `local_branch` (a branch with none).
   */
  relationship: BranchRelationship;
  /**
   * True for a branch that joined before its owner became an Owner or Administrator:
   * it runs only their own work until `confirmBranch`.
   */
  needs_confirmation: boolean;
  /** User who administers this node, when one is assigned. */
  owner: { user_id: number; display_name: string | null; role: string } | null;
}

/** What the caller may do on the nodes it was sent. */
export interface NodeCapabilities {
  /** `all` for an operator; `owned` for a user who owns nodes. */
  scope: "all" | "owned";
  can_edit_runtime: boolean;
  can_edit_labels: boolean;
  can_assign_owner: boolean;
}

/** `GET /api/config/nodes`. */
export interface NodesResponse {
  node_id: string;
  nodes: ConfigNodeView[];
  capabilities: NodeCapabilities;
}

/**
 * Lists the nodes the caller may see: every node for an operator, the
 * owned ones for a node owner.
 *
 * @returns The serving node's id, the visible nodes, and what the caller may edit.
 */
export async function listConfigNodes(): Promise<NodesResponse> {
  const res = await fetch("/api/config/nodes", { credentials: "include" });
  return parseJson(res);
}

/** Library-wide health from `GET /api/library-status`. */
export interface LibrarySummary {
  nodes: number;
  live: number;
  drained: number;
  branch_nodes: number;
  cpu_budget_millicores: number;
  cpu_reserved_millicores: number;
  memory_budget_bytes: number;
  memory_reserved_bytes: number;
  running_guests: number;
  active_jobs: number;
  deliveries: {
    pending: number;
    running: number;
    dead_letter: number;
    oldest_pending_age_secs: number | null;
  };
}

/** `GET /api/library-status`: library health plus the nodes the caller may see. */
export interface LibraryStatusResponse extends NodesResponse {
  library: LibrarySummary;
}

/**
 * Library health every node administrator may see, with detail for the
 * caller's visible nodes.
 *
 * @returns Library summary, visible nodes, and the caller's capabilities.
 */
export async function fetchLibraryStatus(): Promise<LibraryStatusResponse> {
  const res = await fetch("/api/library-status", { credentials: "include" });
  return parseJson(res);
}

/**
 * What each plugin is called, by whatever a job, a delivery or a stored
 * record may refer to it by: its plugin key, its id or an instance's id.
 *
 * @returns The names of the plugins installed on this branch.
 */
export async function fetchPluginNames(): Promise<PluginNames> {
  const res = await fetch("/api/plugins/names", { credentials: "include" });
  const { names } = await parseJson<{ names: Record<string, string> }>(res);
  return new Map(Object.entries(names));
}

/** One cell of an observability answer: text (times are RFC 3339 UTC), a number, a boolean or null. */
export type ObservabilityCell = string | number | boolean | null;

/** The rows one observability query answered. */
export interface ObservabilityAnswer {
  /** Column names in result order. */
  columns: string[];
  /** The rows, one cell per column. */
  rows: ObservabilityCell[][];
  /** Whether rows were left out: more matched than asked for, or the answer did not fit. */
  truncated: boolean;
}

/** Another node whose last minutes (rows not yet in files) an answer lacks, and why. */
export interface ObservabilityPartialNode {
  /** The node's id; `*` when the other nodes could not be listed. */
  node: string;
  /** Why its rows are missing. */
  reason: string;
}

/** `POST /api/observability/query`: the store's answer. */
export interface ObservabilityQueryResponse extends ObservabilityAnswer {
  /** The store that answered, by destination name. */
  store: string;
  /** Other nodes whose last minutes the answer lacks. */
  partial: ObservabilityPartialNode[];
}

/** `GET /api/observability/traces/{trace_id}`: one trace's spans and logs. */
export interface ObservabilityTraceResponse {
  /** The store that answered, by destination name. */
  store: string;
  /** The trace's spans (every column), oldest first. */
  spans: ObservabilityAnswer;
  /** The log records written inside the trace (every column), oldest first. */
  logs: ObservabilityAnswer;
  /** Other nodes whose last minutes the answer lacks. */
  partial: ObservabilityPartialNode[];
}

/** What `POST /api/observability/query` reads. */
export interface ObservabilityQueryRequest {
  /** One SQL `SELECT` over `logs`, `spans` and `metrics`. */
  sql: string;
  /** RFC 3339 time of the oldest record to read; an hour ago when left out. */
  start?: string;
  /** RFC 3339 time to read up to (exclusive); no limit when left out. */
  end?: string;
  /** Most rows to answer, 1 to 10000; 1000 when left out. */
  max_rows?: number;
}

/**
 * Runs one read-only SQL query on this library's observability store.
 * Only the operator, the Owner and Administrators may.
 *
 * @param request - The SQL and the range it reads.
 * @param signal - Aborts the request.
 * @returns The columns and rows, and which nodes' last minutes are missing.
 */
export async function queryObservability(
  request: ObservabilityQueryRequest,
  signal?: AbortSignal,
): Promise<ObservabilityQueryResponse> {
  const res = await fetch("/api/observability/query", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(request),
    signal,
  });
  return parseJson(res);
}

/**
 * Reads one trace's spans and the log records written inside it.
 *
 * @param traceId - 32 hex digits.
 * @param start - RFC 3339 time of the oldest record to read; a day ago when left out.
 * @param signal - Aborts the request.
 * @returns The trace's spans and logs.
 */
export async function fetchObservabilityTrace(
  traceId: string,
  start?: string,
  signal?: AbortSignal,
): Promise<ObservabilityTraceResponse> {
  const query = start ? `?start=${encodeURIComponent(start)}` : "";
  const res = await fetch(`/api/observability/traces/${encodeURIComponent(traceId)}${query}`, {
    credentials: "include",
    signal,
  });
  return parseJson(res);
}

/**
 * Assigns a node to the user who administers it, or clears its owner.
 *
 * @param nodeId - Node to assign.
 * @param userId - Owning user, or `null` to clear.
 * @returns The node id and its owner.
 */
export async function putNodeOwner(
  nodeId: string,
  userId: number | null,
): Promise<{ node_id: string; owner_user_id: number | null }> {
  const res = await fetch(`/api/config/nodes/${encodeURIComponent(nodeId)}/owner`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ user_id: userId }),
  });
  return parseJson(res);
}

/**
 * Edits a node's label, budgets, or drain switch. The node applies it at
 * its next heartbeat.
 *
 * @param nodeId - Node to edit.
 * @param body - Fields to change; omitted fields keep their value.
 * @returns The stored runtime document.
 */
export async function putNodeRuntime(
  nodeId: string,
  body: Partial<NodeRuntimeView>,
): Promise<{ node_id: string; revision: number; runtime: NodeRuntimeView }> {
  const res = await fetch(`/api/config/nodes/${encodeURIComponent(nodeId)}/runtime`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Replaces a node's operator labels.
 *
 * @param nodeId - Node to edit.
 * @param labels - The complete label set (`nas`, `zone=eu`).
 * @returns The updated node.
 */
export async function putNodeLabels(nodeId: string, labels: string[]): Promise<unknown> {
  const res = await fetch(`/api/config/nodes/${encodeURIComponent(nodeId)}/labels`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ labels }),
  });
  return parseJson(res);
}

/** A library this install is enrolled in as a host (no key material). */
export interface LibraryLinkView {
  /** Id of the library; one link per library. */
  library_id: string;
  /** Canonical origin (`https://host[:port]`) this host dials the owner at. */
  owner_origin: string;
  /** Node id the owner minted for this install. */
  node_id: string;
  /** True when the link pins the owner's self-signed certificate. */
  pinned: boolean;
  /** The library's own identity key this host accepts answers from. */
  library_key?: string | null;
  /** `active`, `revoked` (by the owner), or `left` (by this host). */
  state: string;
  /** RFC 3339 time of the latest enrollment (a re-enrollment resets it). */
  enrolled_at: string;
  /** "Share this branch's books with <library>" (on by default). */
  share_books?: boolean;
  /** "Include books from my own branches" (on by default). */
  include_branches?: boolean;
  /** "List my members' books" when the library asks (on by default). */
  list_members_books?: boolean;
  /** "Download for other members of <library>" (off by default). */
  work_for_members?: boolean;
  /** "Keep copies of other members' books" (off by default). */
  keep_member_copies?: boolean;
  /** "Keep copies on this computer" (on by default): take the library's copies of this server's person's books. */
  keep_copies?: boolean;
  /** The most jobs this host runs for the library at once; `null` is an equal share of the machine. */
  max_jobs?: number | null;
  /** Jobs the library may have running here now; absent while its link is not running. */
  job_share?: number;
}

/**
 * The parts of a plugin grant the consent screen shows. Every field is
 * optional because the screen renders whatever the host sent; a missing set
 * means the grant asks for none of it, and a missing or `null` limit leaves
 * that limit to the version's manifest.
 */
export interface RemoteGrantView {
  /** Display alias from `plugin.toml` (not security authoritative). */
  pluginId?: string;
  /** `deny` (no egress) or `outbound`; anything else is treated as `deny`. */
  networkMode?: string;
  /** Outbound domain patterns the guest may dial first (redirect hops aside). */
  domains?: string[];
  /** Raw TCP destinations: a host and the ports allowed on it. */
  tcp?: { host: string; ports: number[] }[];
  /** CIDR ranges beyond the public Internet (private or local addresses). */
  addressCidrs?: string[];
  /** Hosts that receive the plugin's own `User-Agent` instead of the host's. */
  ownUserAgentHosts?: string[] | null;
  /** The plugin's reason for `ownUserAgentHosts`. */
  ownUserAgentReason?: string | null;
  /** The plugin's `[capabilities.host_env]` reason. */
  hostEnvReason?: string | null;
  /** The plugin's `[capabilities.host_files]` reason. */
  hostFilesReason?: string | null;
  /** The plugin's `[capabilities.media_hosts]` reason. */
  mediaHostsReason?: string | null;
  /** Blob names each `metrics:<BINDING>` dataset sends as metric attributes. */
  metricsBlobs?: Record<string, string[]> | null;
  /** Host bindings (`config`, `secrets`, `kv`, …). */
  bindings?: string[];
  /** `[triggers].jobs` types it may handle. */
  jobs?: string[];
  /** Named entrypoints it exports (`storefront`, `storage`, `cli`, …). */
  entrypoints?: string[];
  /** Consent scopes: which events it receives and sends, and whether by name. */
  scopes?: string[];
  /** Follow a redirect to a public host it did not declare. */
  allowUndeclaredPublicRedirects?: boolean;
  /** workerd compatibility flags the isolate runs with. */
  compatibilityFlags?: string[];
  /** Memory ceiling in MiB. */
  memoryMib?: number | null;
  /** CPU rate as a percent of one logical CPU (above 100 asks for more than one core). */
  cpuRatePercent?: number | null;
  /** Disk budget in MiB for each of its `data/` and `tmp/` directories. */
  diskMib?: number | null;
  /** workerd CPU budget per request, in milliseconds. */
  cpuMs?: number | null;
  /** workerd outbound fetch (subrequest) budget per request. */
  subrequests?: number | null;
  /** Processes or threads allowed beyond the launcher's own (native guests). */
  extraProcesses?: number | null;
}

/** Where an owner plugin's request to run here stands. */
export type RemoteConsentState =
  "consented" | "awaiting_host_consent" | "awaiting_host_reapproval" | "invalid_grant";

/** One owner plugin's request to run on this host, and this host's answer. */
export interface RemoteConsentView {
  /** Library that asks; matches a {@link LibraryLinkView.library_id}. */
  library_id: string;
  /** Canonical plugin key the request is for. */
  plugin_key: string;
  /** Version the owner now asks to run. */
  requested_version: string;
  /** What that version asks for; `null` when the stored request does not parse. */
  requested_grant: RemoteGrantView | null;
  /** What the request's consent scopes mean, one row per scope. */
  requested_scopes?: ConsentScope[];
  /** The archive this host would fetch for that version (hex SHA-256 digests). */
  requested_artifact?: {
    /** `blob:` (served by the owner) or `https:` archive URL. */
    url: string;
    /** Digest of the archive file. */
    archive_sha256: string;
    /** Digest of the unpacked payload tree. */
    payload_root_sha256: string;
  };
  /** Digest of the whole request (version, grant, archive); approve by it. */
  request_digest: string;
  /** Version this host approved, if any. */
  approved_version: string | null;
  /** What this host granted (the request, narrowed), if approved. */
  grant: RemoteGrantView | null;
  /** RFC 3339 time of the approval, if approved. */
  approved_at: string | null;
  /** Who approved: the operator's audit identity, or `platform` for an automatic approval. */
  approved_by: string | null;
  /** RFC 3339 time this host's operator revoked it; a revoke holds until approved again. */
  revoked_at?: string | null;
  /** RFC 3339 time the row last changed. */
  updated_at?: string;
  /** Whether the guest may run here now, or what it waits on. */
  state: RemoteConsentState;
  /**
   * What the current request asks for beyond the request this host approved,
   * as the lines the CLI prints; empty when nothing was approved yet.
   */
  pending?: string[];
}

/** `GET /api/config/library-consents`. */
export interface LibraryConsentsResponse {
  /** Every library link this install holds, in any state. */
  libraries: LibraryLinkView[];
  /** Every recorded owner plugin request, approved or not. */
  consents: RemoteConsentView[];
}

/**
 * Body of an approval: the reviewed request and what of it to leave out.
 * An approval can only narrow the request, never widen it.
 */
export interface RemoteApprovalBody {
  /** Library of the request. */
  library_id: string;
  /** Plugin key of the request. */
  plugin_key: string;
  /** The `request_digest` reviewed; refused when the recorded request is another one. */
  request_digest: string;
  /** Outbound domain patterns to remove from the grant. */
  deny_domains?: string[];
  /** Host bindings to remove (`secrets`, `oauth`, `kv`, …). */
  deny_bindings?: string[];
  /** Requested hosts refused the plugin's own User-Agent; they get Bookclerk's agent. */
  deny_own_user_agent_hosts?: string[];
  /**
   * Consent scopes to refuse; never one the plugin needs. Left out, the ones
   * refused in the last approval stay refused.
   */
  deny_scopes?: string[];
  /** True turns outbound network off altogether (no domains, TCP or CIDRs). */
  deny_network?: boolean;
}

/**
 * Like `parseJson`, but a refusal's `detail` becomes the error message.
 *
 * @param res - Response from a consent route.
 * @returns The parsed body.
 */
async function parseConsentJson<T>(res: Response): Promise<T> {
  if (res.ok) return res.json() as Promise<T>;
  const text = await res.text().catch(() => "");
  let message = text || `${res.status} ${res.statusText}`;
  let code: string | undefined;
  try {
    const body = JSON.parse(text) as { error?: string; detail?: string; message?: string };
    code = typeof body.error === "string" ? body.error : undefined;
    message = body.detail?.trim() || body.message?.trim() || body.error?.trim() || message;
  } catch {
    // keep raw text
  }
  throw new ApiError(res.status, message, { code });
}

/**
 * Lists the libraries this host is enrolled in and what each asks to
 * run here. Operator only.
 *
 * @returns Links and consent rows.
 */
export async function listLibraryConsents(): Promise<LibraryConsentsResponse> {
  const res = await fetch("/api/config/library-consents", { credentials: "include" });
  return parseConsentJson(res);
}

/**
 * Approves an owner plugin's request, optionally narrowed. Only what the
 * request asks for can be approved.
 *
 * @param body - The request reviewed and what to leave out.
 * @returns The consent row after approval.
 */
export async function approveLibraryConsent(
  body: RemoteApprovalBody,
): Promise<{ consent: RemoteConsentView }> {
  const res = await fetch("/api/config/library-consents/approve", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseConsentJson(res);
}

/**
 * Withdraws an approval: held jobs of the plugin are cancelled and given
 * back, and nothing of it is claimed until approved again.
 *
 * @param libraryId - Library.
 * @param pluginKey - Canonical plugin key.
 * @returns The consent row after revoking.
 */
export async function revokeLibraryConsent(
  libraryId: string,
  pluginKey: string,
): Promise<{ consent: RemoteConsentView }> {
  const res = await fetch("/api/config/library-consents/revoke", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ library_id: libraryId, plugin_key: pluginKey }),
  });
  return parseConsentJson(res);
}

/**
 * Writes bootstrap settings (`daemon`, `jail`, `[database]` keys) through
 * `PATCH /api/settings`. Plugin settings are not accepted here: they are
 * instance documents, written with {@link putPluginInstanceConfig}.
 *
 * @param body - Settings updates to apply.
 * @returns The settings view after the write.
 */
export async function patchSettings(body: {
  settings: SettingsUpdate[];
  /** `core.output` revision the caller read; a stale value is rejected with 409. */
  expected_output_revision?: number;
}): Promise<SettingsResponse> {
  const res = await fetch("/api/settings", {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson<SettingsResponse>(res);
}

/** One diagnostics report this install sent (`GET /api/diagnostics/reports`). */
export interface DiagnosticsReport {
  /** The collector's ID for the report; the GitHub issue filed for it mentions this ID. */
  report_id: string;
  /** Why it was sent: `crash`, `error_burst`, `slow_burst`, `job_failed`, `cli_error`, …. */
  trigger: string;
  /** The Bookclerk version that sent it. */
  version: string;
  /** When the collector accepted it, Unix milliseconds. */
  sent_at_unix_ms: number;
  /** The code that reads it back or deletes it (`XXXX-XXXX-XXXX-XXXX`), or null when the collector issued none. */
  access_code: string | null;
  /** When this install deleted the collector's stored copy, Unix milliseconds, or null. */
  deleted_at_unix_ms: number | null;
}

/** One logged event in a stored report. */
export interface DiagnosticsReportEvent {
  /** When it happened, Unix milliseconds, or 0 when unknown. */
  ts_unix_ms: number;
  /** Severity. */
  level: "ERROR" | "WARN" | "INFO" | "DEBUG" | "TRACE";
  /** Where it was logged. */
  target: string;
  /** The redacted message. */
  message: string;
  /** Redacted fields recorded with it. */
  fields: { name: string; value: string }[];
}

/** A report read back from the collector (`GET /api/diagnostics/reports/{id}`). */
export interface DiagnosticsReportLookup {
  /** The report's ID. */
  report_id: string;
  /** When the collector received it, Unix milliseconds. */
  received_at_unix_ms: number;
  /** When its stored copy was deleted, Unix milliseconds, or null. */
  deleted_at_unix_ms: number | null;
  /** The stored report, or null once deleted. */
  report: {
    /** Version that sent it. */
    version: string;
    /** Why it was sent. */
    trigger: string;
    /** Operating system. */
    os: string;
    /** CPU architecture. */
    arch: string;
    /** Linux distribution, or empty. */
    distro: string;
    /** Events, oldest first. */
    events: DiagnosticsReportEvent[];
  } | null;
  /** GitHub issues tracking it, the tracking issue first. */
  issues: { number: number; title: string; state: "open" | "closed"; url: string }[];
  /** The tracking issue's fix, or null. */
  fix: { pr_number: number | null; pr_url: string | null; fixed_in: string | null } | null;
}

/**
 * Reads a sent report back from the collector with its access code (operator only).
 *
 * @param reportId - The report's ID.
 * @returns The report, its issues and its fix.
 */
export async function fetchDiagnosticsReport(reportId: string): Promise<DiagnosticsReportLookup> {
  const res = await fetch(`/api/diagnostics/reports/${encodeURIComponent(reportId)}`, {
    credentials: "include",
  });
  return parseJson<DiagnosticsReportLookup>(res);
}

/**
 * Deletes the collector's stored copy of a sent report; its summary and issue
 * links stay (operator only).
 *
 * @param reportId - The report's ID.
 * @returns When the copy was deleted, Unix milliseconds.
 */
export async function deleteDiagnosticsReport(reportId: string): Promise<number> {
  const res = await fetch(`/api/diagnostics/reports/${encodeURIComponent(reportId)}`, {
    method: "DELETE",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  const body = await parseJson<{ deleted_at_unix_ms: number }>(res);
  return body.deleted_at_unix_ms;
}

/**
 * Lists the diagnostics reports this install sent (operator only).
 *
 * @returns Reports, newest first (the install keeps the last 200).
 */
export async function fetchDiagnosticsReports(): Promise<DiagnosticsReport[]> {
  const res = await fetch("/api/diagnostics/reports", { credentials: "include" });
  const body = await parseJson<{ reports: DiagnosticsReport[] }>(res);
  return body.reports;
}

/**
 * Saves the install's diagnostics sharing choices (`diagnostics.share_reports`
 * and `diagnostics.share_usage`). The daemon applies them without a restart.
 *
 * @param shareReports - Upload redacted reports after crashes and error bursts.
 * @param shareUsage - Send the weekly anonymous check-in and tag reports with the install ID.
 * @returns The settings view after the write.
 */
export async function saveDiagnosticsSharing(
  shareReports: boolean,
  shareUsage: boolean,
): Promise<SettingsResponse> {
  return patchSettings({
    settings: [
      { key: "diagnostics.share_reports", value: String(shareReports) },
      { key: "diagnostics.share_usage", value: String(shareUsage) },
    ],
  });
}

/**
 * Redeems a claim ticket into a portal user session.
 *
 * @param ticket - One-time claim ticket string.
 * @param password - Optional password when claiming invite/reset tickets.
 * @returns Resolves when the session cookie is set.
 */
export async function portalRedeem(ticket: string, password?: string): Promise<void> {
  const nonce = claimRedeemNonce(ticket);
  const body: { ticket: string; nonce: string; password?: string } = { ticket, nonce };
  if (password) {
    body.password = password;
  }
  const res = await fetch("/api/portal/redeem", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  await parseJson(res);
  clearClaimRedeemNonce(ticket);
}

const CLAIM_REDEEM_NONCE_RE = /^[0-9a-f]{64}$/i;

function claimRedeemNonceKey(ticket: string): string {
  return `bookclerk.claimRedeemNonce:${ticket}`;
}

/**
 * Persist a 32-byte redeem nonce across HTTP retries for this ticket.
 *
 * The nonce binds the committed session to the initiating browser so a used
 * magic-link URL alone cannot replay the receipt.
 *
 * @param ticket
 * @returns
 */
function claimRedeemNonce(ticket: string): string {
  const key = claimRedeemNonceKey(ticket);
  try {
    const existing = sessionStorage.getItem(key);
    if (existing && CLAIM_REDEEM_NONCE_RE.test(existing)) {
      return existing.toLowerCase();
    }
  } catch {
    // sessionStorage can be unavailable in private modes.
  }
  const bytes = new Uint8Array(32);
  crypto.getRandomValues(bytes);
  const nonce = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  try {
    sessionStorage.setItem(key, nonce);
  } catch {
    // Keep going with an in-memory nonce for this attempt.
  }
  return nonce;
}

function clearClaimRedeemNonce(ticket: string): void {
  try {
    sessionStorage.removeItem(claimRedeemNonceKey(ticket));
  } catch {
    // ignore
  }
}

/**
 * Signs in via an integration provider username/password.
 *
 * @param body - Provider id plus credentials.
 * @returns Resolves when the portal session is established.
 */
export async function portalLoginIntegration(body: {
  provider: string;
  username: string;
  password: string;
}): Promise<void> {
  const res = await fetch("/api/portal/login/integration", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  await parseJson(res);
}

/**
 * Clears the portal / user session cookie.
 *
 * @returns Resolves when the library answered that the sign-out is done.
 * @throws {ApiError} When the library answers anything else.
 */
export async function portalLogout(): Promise<void> {
  // What a viewer pays depends on their linked store accounts. Cleared
  // again once the library answers (see `logout`).
  clearLookupCaches();
  try {
    const res = await fetch("/api/portal/logout", {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    });
    await parseJson(res);
    announceSessionChange("identity");
  } finally {
    clearLookupCaches();
  }
}

/**
 * Loads the linked portal identity for the signed-in SPA session.
 *
 * @returns Portal identity metadata used by Accounts / Settings headers.
 */
export async function portalMe(): Promise<PortalMe> {
  const res = await fetch("/api/portal/me", { credentials: "include" });
  return parseJson(res);
}

/**
 * Lists storefronts: those Accounts can connect, or every one.
 *
 * @param options - `includeCatalogOnly` adds storefronts with no sign-in
 *   (`auth: "none"`), which publish lists and prices but have nothing to
 *   connect.
 * @returns Source descriptors including brand metadata.
 */
export async function portalSources(
  options: { includeCatalogOnly?: boolean } = {},
): Promise<PortalSource[]> {
  const query = options.includeCatalogOnly ? "?include_catalog_only=true" : "";
  const res = await fetch(`/api/portal/sources${query}`, { credentials: "include" });
  const body = await parseJson<{ sources: PortalSource[] }>(res);
  return body.sources;
}

/**
 * Password-connects a storefront account.
 *
 * @param id - Source plugin id.
 * @param body - Store email and password.
 * @returns Resolves when the connection is stored.
 */
export async function portalSourceLogin(
  id: string,
  body: { email: string; password: string },
): Promise<void> {
  const res = await fetch(`/api/portal/sources/${encodeURIComponent(id)}/login`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  await parseJson(res);
}

/**
 * Starts OAuth for a storefront and returns the authorize URL.
 *
 * @param id - Source plugin id.
 * @returns Object with browser `url` to open.
 */
export async function portalSourceOauthStart(id: string): Promise<{ url: string }> {
  const res = await fetch(`/api/portal/sources/${encodeURIComponent(id)}/oauth/start`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Lists the current portal user's storefront connections, and the stores
 * they have a browser sign-in open for.
 *
 * @returns The connections and the open sign-ins.
 */
export async function portalConnections(): Promise<PortalConnections> {
  const res = await fetch("/api/portal/connections", { credentials: "include" });
  return parseJson<PortalConnections>(res);
}

/**
 * Changes how fast Bookclerk downloads from one of the caller's store accounts
 * when it starts the downloads itself.
 *
 * @param source - Source id or PluginKey from {@link portalConnections}.
 * @param accountId - Store account id from {@link portalConnections}.
 * @param change - The new pace, and whether to end the store's cool-down.
 * @returns The account's pace as it now stands.
 */
export async function portalSetConnectionPace(
  source: string,
  accountId: string,
  change: PortalPaceChange,
): Promise<PortalPace> {
  const res = await fetch(
    `/api/portal/sources/${encodeURIComponent(source)}/connections/${encodeURIComponent(accountId)}/pace`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(change),
    },
  );
  return parseJson<PortalPace>(res);
}

/**
 * Sets whether one of the caller's store accounts is checked for new books.
 *
 * @param source - Source id or PluginKey from {@link portalConnections}.
 * @param accountId - Store account id from {@link portalConnections}.
 * @param enabled - Whether scheduled scans include the account.
 * @returns The account's checks as they now stand.
 */
export async function portalSetConnectionScan(
  source: string,
  accountId: string,
  enabled: boolean,
): Promise<PortalScan> {
  const res = await fetch(
    `/api/portal/sources/${encodeURIComponent(source)}/connections/${encodeURIComponent(accountId)}/scan`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled }),
    },
  );
  return parseJson<PortalScan>(res);
}

/**
 * Answers whether a store's plugin may use an outside service with one of the
 * caller's store accounts.
 *
 * @param source - Source id or PluginKey from {@link portalConnections}.
 * @param accountId - Store account id from {@link portalConnections}.
 * @param permission - The permission as the owner saw it; an answer covers
 *   its {@link PortalConnectionPermission.question} only.
 * @param enabled - Whether the plugin may use the service.
 * @returns The question as it now stands.
 */
export async function portalSetConnectionPermission(
  source: string,
  accountId: string,
  permission: PortalConnectionPermission,
  enabled: boolean,
): Promise<PortalConnectionPermission> {
  const res = await fetch(
    `/api/portal/sources/${encodeURIComponent(source)}/connections/${encodeURIComponent(accountId)}/permissions/${encodeURIComponent(permission.permission)}?question=${encodeURIComponent(permission.question)}`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled }),
    },
  );
  return parseJson<PortalConnectionPermission>(res);
}

/**
 * Turns the sync of the caller's own position, finished flags, ratings and
 * reviews with one of their store accounts on or off.
 *
 * @param source - Source id or PluginKey from {@link portalConnections}.
 * @param accountId - Store account id from {@link portalConnections}.
 * @param enabled - Whether the sync runs.
 * @returns The account's sync as it now stands.
 */
export async function portalSetPersonalSync(
  source: string,
  accountId: string,
  enabled: boolean,
): Promise<PortalPersonalSync> {
  const res = await fetch(
    `/api/portal/sources/${encodeURIComponent(source)}/connections/${encodeURIComponent(accountId)}/personal-sync`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled }),
    },
  );
  return parseJson<PortalPersonalSync>(res);
}

/**
 * Disconnects a storefront account from the current portal user.
 *
 * Does not delete library rows; only revokes the sealed credentials / link.
 * Accounts belong to a plugin, so the source (alias or PluginKey) is part of
 * the address: the same account id may exist on two stores.
 *
 * @param source - Source id or PluginKey from {@link portalConnections}.
 * @param accountId - Portal connection account id from {@link portalConnections}.
 * @returns Resolves when the revoke POST succeeds.
 */
export async function portalRevokeConnection(source: string, accountId: string): Promise<void> {
  const res = await fetch(
    `/api/portal/sources/${encodeURIComponent(source)}/connections/${encodeURIComponent(accountId)}/revoke`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    },
  );
  await parseJson(res);
}

/** Work to finish while the session can still authorize it. */
const signOutTasks = new Set<() => Promise<void>>();

/** Run once the request that changes the identity has answered or failed. */
const identityChangedTasks = new Set<() => void>();

/**
 * How long a change of identity waits for the work registered with
 * {@link beforeSignOut}, in milliseconds.
 */
export const BEFORE_SIGN_OUT_WAIT_MS = 3000;

/**
 * Registers work that must finish while the signed-in identity still
 * holds, such as the player's last position report.
 *
 * @param task - Run twice at the start of every sign-out and before
 *   impersonation starts or stops, so it must do nothing when there is
 *   nothing left to finish, and awaited for up to
 *   {@link BEFORE_SIGN_OUT_WAIT_MS}. A task that fails, throws or takes
 *   longer does not stop the change.
 * @param after - Run once the request that changes the identity has
 *   answered or failed, to take back whatever `task` held off meanwhile
 *   (the player starts no book in between).
 * @returns Removes the task and `after`.
 */
export function beforeSignOut(task: () => Promise<void>, after?: () => void): () => void {
  signOutTasks.add(task);
  if (after) identityChangedTasks.add(after);
  return () => {
    signOutTasks.delete(task);
    if (after) identityChangedTasks.delete(after);
  };
}

/**
 * Changes the signed-in identity: first the work registered with
 * {@link beforeSignOut}, then the request, then the registered `after`
 * callbacks whether the request succeeded or not.
 *
 * @param change - Sends the request that changes the identity.
 * @returns What `change` resolved with.
 */
async function changeIdentity<T>(change: () => Promise<T>): Promise<T> {
  await finishBeforeIdentityChange();
  try {
    return await change();
  } finally {
    for (const after of identityChangedTasks) {
      try {
        after();
      } catch {
        // One callback that throws does not keep the others from running.
      }
    }
  }
}

/**
 * Leaves an identity that another tab already changed: forgets the prices
 * looked up for it and ends the work registered with {@link beforeSignOut},
 * so a book it was playing here stops.
 *
 * @returns Resolves when that work settled or its wait ran out.
 */
export async function leaveIdentity(): Promise<void> {
  clearLookupCaches();
  await changeIdentity(() => Promise.resolve());
}

/**
 * Runs the work registered with {@link beforeSignOut} and waits for it,
 * but no longer than {@link BEFORE_SIGN_OUT_WAIT_MS}: a request that never
 * answers must not keep someone signed in.
 *
 * The tasks run twice, within the one wait: the second pass ends what
 * started while the first was out.
 *
 * @returns Resolves when both passes settled or the wait ran out.
 */
async function finishBeforeIdentityChange(): Promise<void> {
  /**
   * Starts every registered task.
   *
   * @returns Settles when all of them have.
   */
  const pass = (): Promise<unknown> =>
    Promise.all(
      // Through `then`, so a task that throws before returning is caught too.
      [...signOutTasks].map((task) =>
        Promise.resolve()
          .then(task)
          .catch(() => undefined),
      ),
    );
  let timer: ReturnType<typeof setTimeout> | undefined;
  let ranOut = false;
  const waited = new Promise<void>((resolve) => {
    timer = setTimeout(() => {
      ranOut = true;
      resolve();
    }, BEFORE_SIGN_OUT_WAIT_MS);
  });
  await Promise.race([pass(), waited]);
  // Something may have started during the wait (a book chosen while a
  // close was out). It is ended too, as the identity being left: a second
  // pass, awaited for what is left of the same wait. Once the wait has run
  // out the pass still runs, so its requests are sent before the one that
  // changes the identity.
  const again = pass();
  if (!ranOut) await Promise.race([again, waited]);
  clearTimeout(timer);
}

/**
 * Signs out of every session this browser holds, after the work
 * registered with {@link beforeSignOut}.
 *
 * The library decides what there is to end, not the role on the page:
 * while the operator or an elevated Owner impersonates someone, that role
 * is the impersonated person's, and the operator session must end too.
 *
 * The library refuses that only when no operator session is left: the user
 * session ended meanwhile, or could not be checked. The user session's own
 * sign-out, which needs no such check, then clears its cookie.
 *
 * @returns Resolves when the library answered that the sign-out is done.
 * @throws When it did not: the browser may still be signed in, so the page
 *   says so ({@link SIGN_OUT_FAILED}) rather than show the sign-in
 *   screen.
 */
export async function signOut(): Promise<void> {
  await changeIdentity(async () => {
    try {
      await logout();
    } catch (err) {
      const refused =
        isApiError(err) && (err.status === 401 || err.code === "session_check_unavailable");
      if (!refused) throw err;
      await portalLogout();
    }
  });
}

/** What a page says when {@link signOut} failed. */
export const SIGN_OUT_FAILED =
  "Could not sign out, so you may still be signed in. Try again in a moment.";

/**
 * Loads aggregate library status counters.
 *
 * @returns Status payload for the jobs strip / library header.
 */
export async function fetchStatus(): Promise<StatusResponse> {
  const res = await fetch("/api/status", { credentials: "include" });
  return parseJson(res);
}

/**
 * Lists the library's jobs: recent ones, and older ones that still wait,
 * run or need someone.
 *
 * @returns Job rows from `/api/jobs` (newest first as returned by the daemon).
 */
export async function fetchJobs(): Promise<JobInfo[]> {
  const res = await fetch("/api/jobs", { credentials: "include" });
  return parseJson(res);
}

/** Filters and paging for {@link fetchWorks}. */
export interface WorksQuery {
  /** Ask for a revision or condition the read on a prior one. */
  since?: string;
  /** Search text; matches come best first and `sort` is ignored. */
  q?: string;
  /** Page order without `q`. */
  sort?: WorkSort;
  /** Only works the library has in this format. */
  format?: WorkFormat;
  /** Only works in this acquire state (`all` or omitted for every state). */
  status?: AcquireStatus | "all";
  /** Only works held on this account id. */
  account?: string;
  /** Only works with {@link WorksQuery.value} under this facet. */
  facet?: WorkFacet;
  /** The facet's value; an empty series value means works in no series. */
  value?: string;
  /** Several filters at once, beside the others. */
  filters?: WorksFilters;
  /** The previous page's `next_cursor`. */
  cursor?: string;
  /** Page size (the daemon caps it at 200). */
  limit?: number;
}

/**
 * Fetches one page of the library's works.
 *
 * @param query - Filters, order and the cursor of the page to read.
 * @returns The page and the next page's cursor.
 */
export async function fetchWorks(query: WorksQuery): Promise<WorksPage> {
  const sp = new URLSearchParams();
  if (query.q) sp.set("q", query.q);
  if (query.sort && !query.q) sp.set("sort", query.sort);
  if (query.format) sp.set("format", query.format);
  if (query.status && query.status !== "all") sp.set("status", query.status);
  if (query.account) sp.set("account", query.account);
  if (query.facet) {
    sp.set("facet", query.facet);
    sp.set("value", query.value ?? "");
  }
  const filters = Object.entries(query.filters ?? {}).filter(([, values]) => values.length > 0);
  if (filters.length > 0) sp.set("filters", JSON.stringify(Object.fromEntries(filters)));
  if (query.cursor) sp.set("cursor", query.cursor);
  if (query.since !== undefined) sp.set("since", query.since);
  sp.set("limit", String(query.limit ?? 40));
  const res = await fetchRetryingBusy(`/api/library/works?${sp}`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Whether a way of reading the library by meaning can be used: it
 * answers, no embedding model is there for it, or the library is still
 * being embedded with the model.
 */
export type MeaningState = "ready" | "no_model" | "embedding";

/** What `GET /api/library/works/meaning` reports. */
export interface MeaningStatus {
  /** Whether a works search also finds books by what they are about. */
  search: MeaningState;
  /** Whether {@link fetchSimilarWorks} lists works. */
  similar: MeaningState;
}

/**
 * Asks whether the library can be searched by meaning and whether similar
 * works can be listed.
 *
 * @returns The state of each.
 */
export async function fetchMeaningStatus(): Promise<MeaningStatus> {
  const res = await fetchRetryingBusy("/api/library/works/meaning", {
    credentials: "include",
  });
  return parseJson(res);
}

/** What `GET /api/library/works/{id}/similar` reports. */
export interface SimilarWorks {
  /** `ready` when `works` was looked up; otherwise why it is empty. */
  state: MeaningState;
  /** The held works most like the one asked about, most alike first. */
  works: WorkSummary[];
}

/**
 * Fetches the held works most like one work, by what their descriptions
 * mean.
 *
 * @param id - Work id.
 * @param limit - Most works to list (the daemon caps it at 40).
 * @returns The works, or the reason there are none.
 */
export async function fetchSimilarWorks(id: string, limit = 12): Promise<SimilarWorks> {
  const res = await fetchRetryingBusy(
    `/api/library/works/${encodeURIComponent(id)}/similar?limit=${limit}`,
    { credentials: "include" },
  );
  return parseJson(res);
}

/**
 * Why a work is part of a taste: the viewer finished it, rated it three
 * stars or more, listened to some of it, holds it, or wished for it.
 * `visited` marks a work they only opened from a message or a shelf, and
 * `household` marks a work that is the library's and not the viewer's own.
 */
export type TasteEvidence =
  "finished" | "rated" | "listened" | "held" | "wished" | "visited" | "household";

/** One of the works on a radar axis. */
export interface TasteRadarExample {
  /** The work. */
  work_id: string;
  /**
   * Its title proper: the display title without the subtitle its cover
   * edition records ("Path of Daggers", not "Path of Daggers: Book Eight
   * of The Wheel of Time").
   */
  title: string;
  /** The subtitle taken off `title`, when there was one. */
  subtitle?: string;
  /** Same-origin path of the work's cover, when it has one; a wish's too. */
  cover_path?: string;
  /** Whether the library holds the work; a wish for one it lacks is not held. */
  held: boolean;
  /** Why the work is part of the viewer's taste. */
  evidence: TasteEvidence[];
}

/**
 * Whose works make a radar axis: the viewer's own, the library's (blended
 * in while the viewer has few books of their own), or some of each.
 */
export type TasteAxisProvenance = "own" | "library" | "mixed";

/**
 * One axis of a taste radar, with the book placed on it: a broad group of
 * the viewer's interests, or one interest when the taste has six or fewer.
 * Its numbers are those of the group's interest the book adds most to.
 */
export interface TasteRadarAxis {
  /** What identifies the axis in the viewer's taste profile. */
  id: string;
  /** The id of the interest the book adds most to, as My Taste lists it. */
  interest: string;
  /** What that interest is called. */
  interest_name: string;
  /** How many interests the axis joins, 1 or more. */
  interests: number;
  /**
   * What the axis's works share and the viewer's other works lack: a
   * genre, a series, a phrase from their descriptions, or "Like" and a
   * title.
   */
  name: string;
  /**
   * How well the book fits the axis, 0 to 1: 0 is no closer than books
   * that have nothing to do with it, 1 as close as the axis's own works
   * sit to each other. A low score says little similarity was found, not
   * that the viewer would dislike the book.
   */
  score: number;
  /**
   * Where the book sits on the axis's scale before `score` clamps it: 0
   * where a fit starts, 1 as close as the axis's own works, below 0 the
   * further it is from the axis than books that do not fit it, lifted on
   * an interest by half the share of it that carries the book's genres.
   * Nothing is ranked by it.
   */
  position: number;
  /** What the viewer asked of the axis, as the factor a ranking applies (0.5, 1 or 1.5). */
  importance_factor: number;
  /**
   * What the axis adds to the book's place on the viewer's shelves:
   * `score` times the axis's pull times `importance_factor`, 0 to 1.5.
   */
  contribution: number;
  /**
   * How much the axis weighs in the viewer's taste when shelves are
   * ranked, 0 to 1. A property of the taste, not of the book: a book that
   * fits an axis in full need not reach its strength, and the gap between
   * the two is no measure of a match.
   */
  strength: number;
  /**
   * How much of the viewer's taste the spoke carries: the square root of
   * the interest's part of the taste over the heaviest interest's (so the
   * heaviest is 1), each of the viewer's works counted in the interest it
   * belongs to and lent a little to others that carry its genres.
   * It grows with the spoke's books, where `strength` is how much each
   * weighs on average; the radar draws the taste's shape from it.
   */
  share: number;
  /**
   * How much of the book the spoke carries, on the same scale as `share`
   * so the two compare directly: the book shared out over the viewer's
   * interests by how well it fits each and over its genre spokes, scaled
   * as the taste's parts are, then drawn with as much area as the
   * taste's `share` over the spokes drawn and times how near the book
   * comes to the taste at all, so a book unlike it draws small. At most 1, the rim: a book that is all of one
   * interest reaches past a taste that is partly of it. The radar draws
   * the book's shape from it.
   */
  book_share: number;
  /**
   * How far the axis can be trusted as a lasting interest, 0 to below 1:
   * two equally weighted works give 0.5 and eight give 0.8.
   */
  confidence: number;
  /** How many books and wishes make the axis, over all of its interests. */
  books: number;
  /** Whose works make the axis. */
  provenance: TasteAxisProvenance;
  /** The works of `interest` nearest the book that the viewer may see, nearest first. */
  examples: TasteRadarExample[];
  /**
   * Why the spoke is on this radar: `taste` for the parts that weigh most
   * in the viewer's taste, on every book's radar; `book` for an interest
   * shown for this book that those do not show (the one it ranks by, one
   * carrying its genres even where it misses, or one it sits above 0 on);
   * `genre` for a genre of the book's no spoke drawn stands for, with no
   * examples, the book on it in full and `share` how much of the taste
   * carries it.
   */
  picked: "taste" | "book" | "genre";
}

/** What {@link fetchTasteRadar} reports. */
export interface TasteRadar {
  /**
   * `ready` when `axes` places the book; otherwise why it is empty: no
   * embedding model, the library still being embedded, a taste with too
   * few books and wishes that sit together, or (`rebuilding`) a taste
   * profile that is being built again and cannot place a book yet.
   */
  state: MeaningState | "no_taste" | "rebuilding";
  /**
   * The revision of the viewer's taste profile the book was measured
   * against; a book scores the same wherever it is shown while this
   * stays, for the same query (a work known by its title alone may be
   * measured by the listing text sent with it). Absent unless `state` is
   * `ready`.
   */
  profile_revision: string | null;
  /** One to six axes; empty unless `state` is `ready`. */
  axes: TasteRadarAxis[];
  /** The id of the axis the book ranks by on the viewer's shelves, if it fits one. */
  ranked_by?: string | null;
}

/** The book a radar is asked for: a library work, or a store title. */
export interface TasteRadarQuery {
  /**
   * The library work; when set, the other fields are read only while it has
   * no vector yet, while the library knows it by its title alone, or when the
   * viewer may not see it (a store title sends the work it is known to be and
   * its text), and `genres` while neither the work nor a wish for it has any.
   */
  work_id?: string | null;
  /** Display title of a store title. */
  title?: string | null;
  /** Its authors, as one comma-separated line. */
  authors?: string | null;
  /** Its series names, as one comma-separated line. */
  series?: string | null;
  /** Its genres or categories, as one line. */
  genres?: string | null;
  /** Its synopsis, embedded in pieces of whole sentences of up to 1,600 characters, at most 16 pieces; the text fields take at most 16,384 bytes together. */
  description?: string | null;
}

/** Most characters of a synopsis sent for a radar; the daemon reads fewer. */
const RADAR_DESCRIPTION_CHARS = 2000;

/**
 * Asks how close one book is to each part of the viewer's taste.
 *
 * @param query - The library work, or what is known of a store title.
 * @returns The radar, or the reason it has no axes.
 */
export async function fetchTasteRadar(query: TasteRadarQuery): Promise<TasteRadar> {
  const res = await fetchRetryingBusy("/api/discover/taste/radar", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      ...query,
      description: query.description?.slice(0, RADAR_DESCRIPTION_CHARS) ?? null,
    }),
  });
  return parseJson(res);
}

/** How much a patron wants one axis of their taste to count. */
export type TasteImportance = "less" | "usual" | "more";

/** Whether the library's shelves may stand in while a patron has few books of their own. */
export type TasteLibraryPrior = "on" | "off";

/** One work on the My Taste page. */
export interface TasteWork {
  /** The work. */
  work_id: string;
  /** Its display title. */
  title: string;
  /** Why the work is part of the viewer's taste; empty for a work left out. */
  evidence: TasteEvidence[];
}

/** One axis of the viewer's taste, with their choices for it. */
export interface MyTasteAxis {
  /** What identifies the axis; choices are kept by it. */
  id: string;
  /** What the axis is called: the viewer's name when they gave one. */
  name: string;
  /** What the taste profile calls the axis. */
  profile_name: string;
  /** Whether `name` is the viewer's own. */
  renamed: boolean;
  /** How much the viewer wants the axis to count. */
  importance: TasteImportance;
  /** `importance` as the factor a ranking applies (0.5, 1 or 1.5). */
  importance_factor: number;
  /** What a ranking multiplies a book's fit on this axis by, importance included. */
  pull: number;
  /** How much the axis weighs when shelves are ranked, 0 to 1. */
  strength: number;
  /**
   * How much of the viewer's taste the axis carries, 0 to 1: 1 for the
   * heaviest axis, the square root of their weight over its for the others.
   */
  share: number;
  /**
   * How far the axis can be trusted as a lasting interest, 0 to below 1:
   * two equally weighted works give 0.5 and eight give 0.8.
   */
  confidence: number;
  /** How many books and wishes make the axis. */
  books: number;
  /** Whose works make the axis. */
  provenance: TasteAxisProvenance;
  /** Whether the axis is a new interest: all of its works are among the viewer's newest signals. */
  new: boolean;
  /** Up to 24 of its works the viewer may see, heaviest first. */
  works: TasteWork[];
}

/** A broad group of the viewer's interests: one axis of the taste radar. */
export interface MyTasteGroup {
  /** The radar's axis id for the group. */
  id: string;
  /** What the profile calls the group. */
  name: string;
  /** The ids of its interests in {@link MyTaste.axes}, heaviest first. */
  axes: string[];
  /** How much of the viewer's taste the group carries, 0 to 1, as the radar says it. */
  share: number;
}

/** What the My Taste routes answer. */
export interface MyTaste {
  /** `ready` when `axes` holds the viewer's taste; otherwise why it is empty. */
  state: MeaningState | "no_taste" | "rebuilding";
  /** The revision of the profile shown. */
  profile_revision: string | null;
  /** When the taste shown was built (RFC 3339). */
  built_at: string | null;
  /** `false` while a change to what the taste is built from waits for the next build. */
  up_to_date: boolean;
  /** Whether the library's shelves may stand in. */
  library_prior: TasteLibraryPrior;
  /** Whether any of the taste shown comes from the library's shelves. */
  uses_library: boolean;
  /** The axes, the one that weighs most first: the viewer's fine interests. */
  axes: MyTasteAxis[];
  /** The broad groups the axes are joined into, as the taste radar draws them. */
  groups: MyTasteGroup[];
  /** How many of the viewer's works are on no axis yet. */
  unplaced: number;
  /** The works the viewer left out. */
  excluded: TasteWork[];
}

/**
 * Fetches the viewer's taste: its axes, their works and the viewer's choices.
 *
 * @returns The taste, or the reason there is none to show.
 */
export async function fetchMyTaste(): Promise<MyTaste> {
  const res = await fetchRetryingBusy("/api/discover/taste", { credentials: "include" });
  return parseJson(res);
}

/**
 * Renames one axis of the viewer's taste or sets how much it counts.
 *
 * @param axisId - The axis.
 * @param change - `name` (`null` gives back the profile's name) and/or `importance`.
 * @returns The taste after the change.
 */
export async function updateTasteAxis(
  axisId: string,
  change: { name?: string | null; importance?: TasteImportance },
): Promise<MyTaste> {
  const res = await fetch(`/api/discover/taste/axes/${encodeURIComponent(axisId)}`, {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(change),
  });
  return parseJson(res);
}

/**
 * Leaves one work out of the viewer's taste, or takes it back in.
 *
 * @param workId - The work.
 * @param excluded - `true` to leave it out, `false` to take it back.
 * @returns The taste after the change.
 */
export async function setTasteExclusion(workId: string, excluded: boolean): Promise<MyTaste> {
  const res = await fetch(`/api/discover/taste/exclusions/${encodeURIComponent(workId)}`, {
    method: excluded ? "PUT" : "DELETE",
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Sets whether the library's shelves may stand in for the viewer's taste.
 *
 * @param libraryPrior - `on` or `off`.
 * @returns The taste after the change.
 */
export async function setTasteLibraryPrior(libraryPrior: TasteLibraryPrior): Promise<MyTaste> {
  const res = await fetch("/api/discover/taste", {
    method: "PATCH",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ library_prior: libraryPrior }),
  });
  return parseJson(res);
}

/**
 * Forgets every choice the viewer made about their taste.
 *
 * @returns The taste after the reset.
 */
export async function resetTasteChoices(): Promise<MyTaste> {
  const res = await fetch("/api/discover/taste/choices", {
    method: "DELETE",
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Fetches one page of a facet's values across the library's held works.
 *
 * @param facet - The facet (not one of {@link FixedFacet}), or `format` for
 *   how many works the library has in each format.
 * @param cursor - The previous page's `next_cursor`; omitted for the first.
 * @returns The page and the next page's cursor.
 */
export async function fetchFacetValues(
  facet: Exclude<WorkFacet, FixedFacet> | "format",
  cursor?: string,
): Promise<FacetValuesPage> {
  const sp = new URLSearchParams({ limit: "500" });
  if (cursor) sp.set("cursor", cursor);
  const res = await fetchRetryingBusy(
    `/api/library/works/facets/${encodeURIComponent(facet)}?${sp}`,
    { credentials: "include" },
  );
  return parseJson(res);
}

/**
 * Fetches one work with its editions, listings, holdings and own state.
 *
 * @param id - Work id.
 * @returns The work.
 */
export async function fetchWork(id: string): Promise<WorkDetail> {
  const res = await fetchRetryingBusy(`/api/library/works/${encodeURIComponent(id)}`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Changes the caller's own finished flag, ratings or tags for a work.
 *
 * @param id - The work.
 * @param edit - The fields to change.
 * @returns The caller's state after the change.
 */
export async function putWorkState(id: string, edit: WorkStateEdit): Promise<WorkState> {
  const res = await fetch(`/api/library/works/${encodeURIComponent(id)}/state`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(edit),
  });
  return parseJson(res);
}

/** One collection: a name and the storage key prefixes whose files belong to it. */
export interface LibraryCollection {
  /** The name people see and scope rules match. */
  name: string;
  /** Folders relative to a destination's root, each ending in `/`. */
  prefixes: string[];
}

/** The library's collections. */
export interface LibraryCollections {
  /** The collections, in the order shown. */
  collections: LibraryCollection[];
}

/**
 * Reads the library's collections (operator, Owner or Administrator).
 *
 * @returns The collections.
 */
export async function getCollections(): Promise<LibraryCollections> {
  const res = await fetch("/api/library/collections", { credentials: "include" });
  return parseJson(res);
}

/**
 * Replaces the library's collections; the Library is re-indexed after.
 *
 * @param collections - The new collections.
 * @returns The collections as saved (names trimmed, prefixes ending in `/`).
 */
export async function putCollections(collections: LibraryCollections): Promise<LibraryCollections> {
  const res = await fetch("/api/library/collections", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(collections),
  });
  return parseJson(res);
}

/** Where a library tag came from. */
export type WorkTagSource = "admin" | "sidecar";

/** One library tag on a work. */
export interface WorkTag {
  /** The tag as written. */
  value: string;
  /** Set in Bookclerk (`admin`) or read from a sidecar file. */
  source: WorkTagSource;
}

/** A work's library tags as `GET /api/library/works/{id}/tags` reports them. */
export interface WorkTags {
  /** The work. */
  work_id: string;
  /** Every tag, by key. */
  tags: WorkTag[];
}

/**
 * Reads a work's library tags (operator, Owner or Administrator).
 *
 * @param id - A top-level work.
 * @returns The tags.
 */
export async function getWorkTags(id: string): Promise<WorkTags> {
  const res = await fetch(`/api/library/works/${encodeURIComponent(id)}/tags`, {
    credentials: "include",
  });
  return parseJson(res);
}

/** The branch a stored copy came from. */
export interface CopySupplier {
  /** The branch. */
  node_id: string;
  /** The branch's name; `null` when it has none, or is gone. */
  branch_name: string | null;
  /** The person who owned the branch when it sent the copy. */
  user_id: number | null;
  /** That person's name; `null` when they have none or no account now. */
  person_name: string | null;
}

/** One copy of an edition at one destination. */
export interface StoredCopy {
  /** The edition it is a copy of. */
  edition_id: string;
  /** The destination that holds it. */
  destination: string;
  /** Its format (`m4b`, `mp3`, …); `null` for audio the library can't name. */
  format: string | null;
  /** Its quality (`original`, `64k`, …); `null` exactly when `format` is. */
  quality: string | null;
  /** The language of a copy made once per language. */
  language: string | null;
  /** Where its main audio file is on the destination. */
  storage_key: string | null;
  /** The store the audio was downloaded from, when known. */
  source_store: string | null;
  /** Average audio bitrate in kilobits per second, once measured. */
  bitrate_kbps: number | null;
  /** When the main audio file was last written (RFC 3339). */
  written_at: string | null;
  /** The branch it came from; `null` when this library downloaded it. */
  supplied_by: CopySupplier | null;
}

/** A work's copies as `GET /api/library/works/{id}/copies` reports them. */
export interface WorkCopies {
  /** The work. */
  work_id: string;
  /** Every stored copy, by edition, destination and format. */
  copies: StoredCopy[];
}

/**
 * Reads a work's stored copies and who supplied each (operator, Owner or
 * Administrator).
 *
 * @param id - A work.
 * @returns The copies.
 */
export async function getWorkCopies(id: string): Promise<WorkCopies> {
  const res = await fetch(`/api/library/works/${encodeURIComponent(id)}/copies`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Replaces the tags set in Bookclerk on a work; sidecar tags stay.
 *
 * @param id - A top-level work.
 * @param tags - The tags to set (`[]` removes them).
 * @returns The tags afterwards.
 */
export async function putWorkTags(id: string, tags: string[]): Promise<WorkTags> {
  const res = await fetch(`/api/library/works/${encodeURIComponent(id)}/tags`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ tags }),
  });
  return parseJson(res);
}

/**
 * The editions of `work` an acquire should queue: those someone holds
 * and may still download (a holding the store ended does not count) that
 * are not acquired or on their way.
 *
 * @param work - A work's detail.
 * @returns Edition ids for {@link triggerAcquire}'s `editions`.
 */
export function acquirableEditions(work: WorkDetail): string[] {
  return work.editions
    .filter(
      (e) =>
        e.listings.some((l) => l.holdings.some((h) => h.access !== "ended")) &&
        e.acquire_status !== "acquired" &&
        e.acquire_status !== "queued" &&
        e.acquire_status !== "downloading",
    )
    .map((e) => e.id);
}

/**
 * Whether `work` is held only on terms the store has ended: every holding
 * of it is a title the store keeps in the holder's library but no longer
 * lets them download or play (a membership title that left the catalog).
 *
 * @param work - A work's detail.
 * @returns True when it has holdings and none of them is still available.
 */
export function noLongerIncluded(work: WorkDetail): boolean {
  const holdings = work.editions.flatMap((e) => e.listings.flatMap((l) => l.holdings));
  return holdings.length > 0 && holdings.every((h) => h.access === "ended");
}

/**
 * The acquire state a work shows, from its held editions: acquired when one
 * is, else the furthest state one of them is in (downloading, queued, an
 * error), else not acquired.
 *
 * @param work - The work from `/api/library/works/{id}`.
 * @returns The work's acquire state.
 */
export function workAcquireStatus(work: WorkDetail): AcquireStatus {
  const held = work.editions.filter((e) => e.listings.some((l) => l.holdings.length > 0));
  const order: AcquireStatus[] = ["acquired", "downloading", "queued", "error"];
  for (const status of order) {
    if (held.some((e) => e.acquire_status === status)) return status;
  }
  return "not_acquired";
}

/**
 * Queues a fill of the whole library: each destination gets the stored
 * books it lacks, copied from another destination. Nothing is downloaded.
 * Owners, Administrators and the operator only.
 *
 * @returns Action ack including `job_id`; its `error` is `conflict` when
 *   the same fill already waits or runs.
 */
export async function triggerFill(): Promise<ActionResponse> {
  const res = await fetch("/api/library/fill", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJobAdmit(res);
}

/**
 * Queues a full-library scan job for accounts with scan enabled.
 *
 * Prefer CLI one-shot scans with an explicit `--account` in cloud testing; this
 * SPA helper hits the authenticated daemon endpoint used by the Library UI.
 *
 * @returns Action ack including `job_id` when accepted.
 */
export async function triggerScan(): Promise<ActionResponse> {
  const res = await fetch("/api/library/scan", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJobAdmit(res);
}

/**
 * Asks for a failed scan or acquire again.
 *
 * @param retry - The job's `retry`.
 * @returns Action ack from the daemon.
 */
export async function retryJob(retry: JobRetry): Promise<ActionResponse> {
  const { action, account, plugin_instance_id, titles, force, pdf_only } = retry;
  const scope = {
    ...(account ? { account } : {}),
    ...(plugin_instance_id ? { plugin_instance_id } : {}),
  };
  const res = await fetch(`/api/library/${action}`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(action === "scan" ? scope : { ...scope, titles, force, pdf_only }),
  });
  return parseJobAdmit(res);
}

/**
 * Queues an acquire: everything pending when the body names nothing, or
 * the named editions or title.
 *
 * @param body - `editions` (ids from a work's detail), or a title by
 *   `uuid` / `asin`.
 * @returns Action ack including `job_id`.
 */
export async function triggerAcquire(body: {
  editions?: string[];
  uuid?: string;
  asin?: string;
}): Promise<ActionResponse> {
  const res = await fetch("/api/library/acquire", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJobAdmit(res);
}

/** What {@link takeFreeTitle} answers. */
export interface TitleTaken {
  /** The book's work in the library. */
  work_id: string;
  /** Its download; absent when the library already has a copy. */
  job_id?: string;
}

/**
 * Adds a free book of a store with no sign-in to the library, and starts
 * its download.
 *
 * @param edition - The store and its id for the book.
 * @returns The book's work and its download.
 */
export async function takeFreeTitle(edition: StoreEdition): Promise<TitleTaken> {
  const res = await fetch("/api/store-books/take", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ store: edition.source, product_id: edition.product_id }),
  });
  return parseJson(res);
}

/** One copy of a book: a format at a quality, as `output.copies` names it. */
export interface OutputCopy {
  /** `m4b`, `mp3`, `mp3_chapters`, `opus` (or `original`, which a convert refuses). */
  format: string;
  /** `original`, a bitrate such as `64k` or `64k-mono`, or an MP3 VBR level such as `v2`. */
  quality: string;
}

/**
 * The editions of `work` a convert can read from: the ones already stored.
 *
 * @param work - The work's detail.
 * @returns Edition ids.
 */
export function storedEditions(work: WorkDetail): string[] {
  return work.editions.filter((e) => e.acquire_status === "acquired").map((e) => e.id);
}

/**
 * Queues a convert: each named edition gets `copy` beside its original,
 * made from the copy the library stores. Owners, Administrators and the
 * operator only.
 *
 * @param body - The editions, the copy, and `force` to make it again.
 * @returns Action ack including `job_id`.
 */
export async function triggerConvert(body: {
  editions: string[];
  copy: OutputCopy;
  force?: boolean;
}): Promise<ActionResponse> {
  const res = await fetch("/api/library/convert", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJobAdmit(res);
}

/** A queued chapter alignment. */
export interface ChapterAlignResponse {
  /** The `chapter_align` job; an alignment already queued is returned. */
  job_id: string;
}

/**
 * Queues the alignment of a metadata provider's chapters to an edition's
 * stored copy: the provider's chapters are asked for by the edition's
 * ASIN and each start is snapped to the spoken chapter title.
 * Administrators, Owners and the operator only.
 *
 * @param editionId - The stored edition.
 * @returns The queued job.
 */
export async function realignChapters(editionId: string): Promise<ChapterAlignResponse> {
  const res = await fetch(
    `/api/library/editions/${encodeURIComponent(editionId)}/chapters/realign`,
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    },
  );
  return parseJson<ChapterAlignResponse>(res);
}

/**
 * Requests cancel of a pending job or cooperative stop of a running job.
 *
 * @param id - Durable job id from `/api/jobs`.
 * @returns Action ack including the job id.
 */
export async function cancelJob(id: string): Promise<ActionResponse> {
  const res = await fetch(`/api/jobs/${encodeURIComponent(id)}/cancel`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Lists the plugin deliveries that are not finished, the stopped ones first.
 *
 * @returns Delivery rows from `/api/events/deliveries`.
 */
export async function fetchEventDeliveries(): Promise<EventDeliveryInfo[]> {
  const res = await fetch("/api/events/deliveries?open=true", {
    credentials: "include",
  });
  return parseJson(res);
}

async function postEventDeliveryAction(
  id: string,
  action: "retry" | "acknowledge" | "cancel" | "resume",
): Promise<ActionResponse> {
  const res = await fetch(`/api/events/deliveries/${encodeURIComponent(id)}/${action}`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Re-queues a dead-lettered delivery.
 *
 * @param id - Delivery id (`{eventId}:{pluginId}`).
 * @returns Action ack from the daemon.
 */
export function retryEventDelivery(id: string): Promise<ActionResponse> {
  return postEventDeliveryAction(id, "retry");
}

/**
 * Acknowledges a dead-lettered delivery (no further retry).
 *
 * @param id - Delivery id (`{eventId}:{pluginId}`).
 * @returns Action ack from the daemon.
 */
export function ackEventDelivery(id: string): Promise<ActionResponse> {
  return postEventDeliveryAction(id, "acknowledge");
}

/**
 * Cancels a pending delivery or flags a running one.
 *
 * @param id - Delivery id (`{eventId}:{pluginId}`).
 * @returns Action ack from the daemon.
 */
export function cancelEventDelivery(id: string): Promise<ActionResponse> {
  return postEventDeliveryAction(id, "cancel");
}

/**
 * Wakes a suspended delivery for the next worker claim.
 *
 * @param id - Delivery id (`{eventId}:{pluginId}`).
 * @returns Action ack from the daemon.
 */
export function resumeEventDelivery(id: string): Promise<ActionResponse> {
  return postEventDeliveryAction(id, "resume");
}

/**
 * Builds the authenticated URL of the cover an acquire wrote beside an
 * edition's file (404 when this node has none).
 *
 * @param editionId - Edition id.
 * @returns Relative URL under `/api/library/editions/.../cover`.
 */
export function editionCoverUrl(editionId: string): string {
  return `/api/library/editions/${encodeURIComponent(editionId)}/cover`;
}

/**
 * Builds the authenticated URL of a short sample the daemon cuts from an
 * edition this node can play, in MP3 unless `?format=` names another of the
 * offered formats. Hearing it records no listening progress
 * and does not feed recommendations; it answers 404 or 422 (`no_sample`)
 * when there is nothing here to cut from and 503 when cutting is
 * unavailable.
 *
 * @param editionId - Edition id.
 * @returns Relative URL under `/api/library/editions/.../sample`.
 */
export function editionSampleUrl(editionId: string): string {
  return `/api/library/editions/${encodeURIComponent(editionId)}/sample`;
}

/** The longest sides the daemon makes covers in, in pixels, smallest first. */
export const COVER_EDGES = [128, 240, 360, 540, 720, 1080] as const;

/** A processed cover size the daemon serves: one of {@link COVER_EDGES}, or the full image. */
export type CoverSize = (typeof COVER_EDGES)[number] | "full";

/**
 * The same-origin URL of one processed size of a remote cover.
 *
 * The daemon hands out `cover_path` (`/api/covers/<token>`) for every remote
 * `https` cover, so the web app never loads `cover_url` from another site.
 *
 * @param path - A `cover_path` from an API response.
 * @param size - The size to load.
 * @returns The image URL, or `null` when there is no usable path.
 */
export function coverSrc(path: string | null | undefined, size: CoverSize): string | null {
  const trimmed = path?.trim();
  if (!trimmed || !trimmed.startsWith("/api/covers/") || trimmed.includes("?")) return null;
  return `${trimmed}/${size}`;
}

/**
 * Storefront product identity for a catalog work.
 */
export interface StoreEdition {
  source: string;
  product_id: string;
}

/**
 * Live or seeded storefront price / buy URL for a title.
 */
export interface PurchaseHint {
  source: string;
  product_id: string;
  title: string | null;
  url: string | null;
  price_cents?: number | null;
  currency?: string | null;
  price_label?: string | null;
  list_price_cents?: number | null;
  list_price_label?: string | null;
  member_price_cents?: number | null;
  member_price_label?: string | null;
  /** The usual price while the store has it on sale, in minor units. */
  regular_price_cents?: number | null;
  /** The usual price as text. */
  regular_price_label?: string | null;
  /** When the sale ends, as an ISO 8601 time; absent when the store doesn't say. */
  sale_ends_at?: string | null;
  /** Price in the store's own membership credits. */
  credit_price?: number | null;
  /** Whether the store takes credits for it; absent when it doesn't say. */
  credits_accepted?: boolean | null;
  /** When the store quoted these prices, as an ISO 8601 time. */
  priced_at?: string | null;
}

/** A stretch of time in which a store's price stayed the same. */
export interface PricePeriod {
  /** When the store was first seen asking this, as an ISO 8601 time. */
  from: string;
  /** When it was last seen asking this. */
  until: string;
  /** Price in minor units of the store's currency; 0 is free. */
  price_cents: number;
  /** The price as text. */
  price_label: string;
  /** The usual price while this was a sale, in minor units. */
  regular_price_cents?: number;
  /** The usual price as text. */
  regular_price_label?: string;
}

/** What one store asked for a title over time. */
export interface StorePriceHistory {
  /** The store's id. */
  source: string;
  /** The store's product the prices are for. */
  product_id: string;
  /** Whether these are member prices the viewer pays with their account. */
  member: boolean;
  /** ISO 4217 code of every price here. */
  currency: string;
  /** The prices, oldest first; never empty. */
  periods: PricePeriod[];
}

/** What a title cost at the stores since the library first saw a price. */
export interface PriceHistory {
  /** One history per store that has one. */
  stores: StorePriceHistory[];
}

/**
 * Purchase hint list plus optional best pick.
 */
export interface PurchaseHintsResponse {
  hints: PurchaseHint[];
  best: PurchaseHint | null;
  /**
   * Stores among the hints the caller has an account at, in lower case: a
   * member price is theirs only there. Absent when there are none.
   */
  member_stores?: string[];
  /**
   * True while some store has not answered: the hints are good to show, but
   * a cheaper one may be missing. Asking again asks only those stores.
   */
  incomplete?: boolean;
  /** The ids of those stores. Absent when every store answered. */
  unanswered?: string[];
}

/**
 * Discover shelf recommendation item.
 */
export interface Recommendation {
  work_id: string | null;
  title: string;
  authors: string | null;
  narrators: string | null;
  series: string | null;
  series_index: string | null;
  asin: string | null;
  isbn: string | null;
  score: number;
  reasons: string[];
  /** Stable shelf-kind tags (`finish_series`, `author`, `requests`, …). */
  categories?: string[];
  purchase_hints: PurchaseHint[];
  from_request: boolean;
  request_uuid: string | null;
  /**
   * For a card from a request-queue entry, the kind of recording the entry's
   * wishes name; absent for a store card and for wishes for any recording.
   */
  recording?: RecordingTrack | null;
  /** For a card from a request-queue entry, as on {@link GlobalQueueEntry}. */
  own_track_only?: boolean;
  candidate_source: string | null;
  candidate_product_id: string | null;
  store_editions?: StoreEdition[];
  seed_categories?: string | null;
  /** Stable bibliographic key (`isbn:` / `asin:` / `soft:`…). */
  work_key?: string;
  cover_url?: string | null;
  /** Same-origin path of this cover's processed images; see {@link coverSrc}. */
  cover_path?: string | null;
  subtitle?: string | null;
  description?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  genres?: string | null;
  language?: string | null;
  /** People who have this title on an open wishlist. */
  wishers?: QueueWisher[];
  /** Distinct wisher count (may exceed `wishers.length`). */
  wish_count?: number;
  /** Title of the book or wish the storefront was asked about to find this card. */
  seed_title?: string | null;
  /** Starter genre this card was browsed from while the taste was thin. */
  starter_genre?: string | null;
  /** Branches of this library that currently list this title. */
  available_through?: BranchAvailability[];
  /** How well it matches the viewer's taste, 0 to 100; absent when not known. */
  taste_match?: number;
}

/**
 * One branch of this library that can supply a title (it answered a
 * catalog lookup for the title's work).
 */
export interface BranchAvailability {
  /** This library's work the branch supplies; what {@link requestFromBranch} asks for. */
  work_id: string;
  /** The branch node id. */
  node_id: string;
  /** The branch owner's display name, when the owner has one. */
  owner_name?: string | null;
  /** The store the branch has the book from (`audible`). */
  store: string;
  /** The store's product id of the branch's copy. */
  product_id: string;
}

/**
 * One line naming the branches a title is available through.
 *
 * @param through - The title's branch availability.
 * @returns For example "Available through Riley's branch", or `null` when
 *   no branch lists the title.
 */
export function availableThroughLabel(through: BranchAvailability[] | undefined): string | null {
  const branches: string[] = [];
  const seen = new Set<string>();
  for (const b of through ?? []) {
    if (seen.has(b.node_id)) continue;
    seen.add(b.node_id);
    const owner = b.owner_name?.trim();
    branches.push(owner ? `${owner}'s branch` : "a branch");
  }
  if (branches.length === 0) return null;
  if (branches.length === 1) return `Available through ${branches[0]}`;
  if (branches.length === 2) return `Available through ${branches[0]} and ${branches[1]}`;
  return `Available through ${branches[0]} and ${branches.length - 1} other branches`;
}

/** `POST /api/branch-requests` answer. */
export interface BranchRequestQueued {
  /** The request's job, as `/api/jobs` lists it. */
  job_id: string;
  /** The branch the request went to. */
  node_id: string;
  /** `true` when a request for this work to this branch was already waiting. */
  already_queued: boolean;
}

/**
 * Asks a branch for a book it lists. The branch takes it automatically;
 * the book arrives with the branch's next catalog sync.
 *
 * @param workId - The title's work (`BranchAvailability.work_id`).
 * @param nodeId - The branch to ask.
 * @returns The queued request.
 * @throws {ApiError} 404 when the branch no longer lists the title.
 */
export async function requestFromBranch(
  workId: string,
  nodeId: string,
): Promise<BranchRequestQueued> {
  const res = await fetchWithTimeout(
    "/api/branch-requests",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ work_id: workId, node_id: nodeId }),
    },
    8_000,
    "Branch request",
  );
  return parseJson(res);
}

/**
 * The distinct branches a title is available through, one entry per
 * branch, in the order given, with the label to ask each by.
 *
 * @param through - The title's branch availability.
 * @returns For example `[{ node_id, work_id, label: "Riley's branch" }]`.
 */
export function branchesToAsk(
  through: BranchAvailability[] | undefined,
): { node_id: string; work_id: string; label: string }[] {
  const out: { node_id: string; work_id: string; label: string }[] = [];
  const seen = new Set<string>();
  for (const b of through ?? []) {
    if (!b.work_id || seen.has(b.node_id)) continue;
    seen.add(b.node_id);
    const owner = b.owner_name?.trim();
    out.push({
      node_id: b.node_id,
      work_id: b.work_id,
      label: owner ? `${owner}'s branch` : "the branch",
    });
  }
  return out;
}

/** The signed-in user's catalog listing choice. */
export interface CatalogListingView {
  /** `true` (the default) unless the user keeps their books out of catalog answers. */
  listed: boolean;
  /** Libraries this server is currently a branch of; the choice matters only above zero. */
  libraries: number;
  /** `true` for an Owner, whose books are always listed; `listed` then has no effect. */
  always_listed: boolean;
}

/**
 * Whether the signed-in user's books are listed to the libraries this
 * server is a branch of (`GET /api/auth/profile/catalog-listing`).
 *
 * @returns The choice, and how many libraries it applies to.
 */
export async function fetchCatalogListing(): Promise<CatalogListingView> {
  const res = await fetch("/api/auth/profile/catalog-listing", { credentials: "include" });
  return parseJson(res);
}

/**
 * Sets whether the signed-in user's books are listed to the libraries this
 * server is a branch of (`PUT /api/auth/profile/catalog-listing`).
 *
 * @param listed - `false` keeps the user's books out of catalog answers.
 * @returns The stored choice.
 */
export async function setCatalogListing(listed: boolean): Promise<CatalogListingView> {
  const res = await fetch("/api/auth/profile/catalog-listing", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ listed }),
  });
  return parseJson(res);
}

/**
 * Query used to resolve purchase hints for a title.
 */
export interface PurchaseHintsQuery {
  title: string;
  authors?: string | null;
  asin?: string | null;
  isbn?: string | null;
  candidate_source?: string | null;
  candidate_product_id?: string | null;
  store_editions?: StoreEdition[];
  region?: string;
}

/**
 * One Discover feed shelf (id, copy, items).
 */
export interface DiscoverShelf {
  id: string;
  title: string;
  subtitle: string | null;
  items: Recommendation[];
  /**
   * How many titles the shelf holds. A feed row shows only the first of
   * them; See all pages through the rest.
   */
  total?: number;
}

/** How a See all view orders a shelf's titles. */
export type ShelfSort = "best" | "newest" | "price" | "shortest" | "longest";

/** One page of a shelf's See all view. */
export interface DiscoverShelfPage {
  /** The shelf, with this page's titles in `items`. */
  shelf: DiscoverShelf;
  /** The offset of the next page; absent on the last one. */
  next_offset?: number;
  /** How current the stored feed the shelf comes from is. */
  state?: DiscoverFeedState;
  /** RFC 3339 time that feed was ranked. */
  computed_at?: string;
  /**
   * The shelf's order under this sort for this viewer; pages of different
   * revisions do not join up (a newer ranking or a catalog refresh
   * reordered the shelf between them).
   */
  revision?: string;
}

/**
 * Shelf kind id/label for preference toggles.
 */
export interface ShelfKindInfo {
  id: string;
  label: string;
}

/**
 * Discover recommendations feed payload.
 */
export interface DiscoverFeed {
  shelves: DiscoverShelf[];
  shelf_kinds?: ShelfKindInfo[];
  /**
   * How current the stored shelves are: `preparing` (none stored yet),
   * `refreshing` (newer ones queued) or `ready`.
   */
  state?: DiscoverFeedState;
  /** RFC 3339 time the stored shelves were ranked. */
  computed_at?: string;
  /**
   * Names what the viewer may see; a read whose value differs from the one
   * on screen was made after their scope, controls or prices changed.
   */
  visibility?: string;
}

/** How current a stored Discover feed is. */
export type DiscoverFeedState = "ready" | "refreshing" | "preparing";

/**
 * One kind of recording of a work: its expression kind, whether it is
 * abridged and its language. Its key is `recordingKey` in `recording.ts`.
 */
export interface RecordingTrack {
  /** How the recording realises the work. */
  kind: "narration" | "dramatisation" | "original_audio" | "text" | "graphic";
  /** True for an abridged recording. */
  abridged: boolean;
  /** Language code (`en`); absent when no store said. */
  language?: string | null;
}

/**
 * Wishlist / title-request row from `/api/wishlist`.
 *
 * Represents a user ask for a work (and optional acquire queue linkage via
 * `resolved_edition_id`, the edition that fulfilled it).
 */
export interface TitleRequest {
  id: number;
  uuid: string;
  identity_id: number | null;
  title: string;
  authors: string | null;
  asin: string | null;
  isbn: string | null;
  notes: string | null;
  status: string;
  /** Bibliographic key derived from the wish's identifiers, for display matching. */
  work_key: string;
  /** Library work the wish is for; every wish names one. */
  work_id: string;
  /**
   * The kind of recording the wish is for (the edition it named); only a
   * holding of that kind satisfies it. Absent when it names no edition.
   */
  recording?: RecordingTrack | null;
  /** Edition the wish named, when its identifiers reached exactly one. */
  edition_id?: string | null;
  resolved_edition_id: string | null;
  cover_url?: string | null;
  /** Same-origin path of this cover's processed images; see {@link coverSrc}. */
  cover_path?: string | null;
  description?: string | null;
  subtitle?: string | null;
  narrators?: string | null;
  series?: string | null;
  series_index?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  genres?: string | null;
  language?: string | null;
  store_editions?: StoreEdition[];
  purchase_hints?: PurchaseHint[];
  created_at: string;
  updated_at: string;
  /** How well it matches the viewer's taste, 0 to 100; absent when not known. */
  taste_match?: number;
}

/** How far a wished recording has come since the library got hold of it. */
export interface WishArrival {
  /** How far its download is. */
  acquire_status: WorkSummary["acquire_status"];
  /** The edition to play, once its audio is stored. */
  play_edition_id?: string | null;
  /** Whether the reader has begun or finished it. */
  is_started: boolean;
}

/** One of the reader's own open wishes. */
export interface Wish extends TitleRequest {
  /**
   * How far the wished recording has come, once the library holds one of the
   * kind the wish is for and the reader may see it.
   */
  arrival?: WishArrival | null;
}

/**
 * Person who has a title on an open wishlist (global queue avatars).
 */
export interface QueueWisher {
  /** First-party user id when the portal identity is linked. */
  user_id?: number | null;
  /** Portal identity that created the wish. */
  identity_id?: number | null;
  /** Display name, identity label, or Operator. */
  display_name?: string | null;
  /** Local login name when set. */
  login_name?: string | null;
  /** True when the wish came from the operator token. */
  operator?: boolean;
  /** True when an uploaded avatar file exists. */
  has_avatar?: boolean;
  /** Explicit picture choice (`auto` / `monogram` / `gravatar` / `upload` / `sso:{id}`). */
  avatar_source?: string | null;
  /** SHA-256 hex of the contact email for Gravatar. */
  gravatar_hash?: string | null;
  /** HTTPS picture from the wishing identity, when any; never loaded directly. */
  picture_url?: string | null;
  /** Same-origin 128 px copy of `picture_url`, when the server signed one. */
  picture_path?: string | null;
}

/**
 * Aggregated global request-queue entry (shared wishlist demand).
 */
export interface GlobalQueueEntry {
  work_key: string;
  /**
   * Library work the entry's wishes are for. Wishes for one work in one kind
   * of recording share an entry even when their `work_key`s differ, so match
   * on this and `recording` first.
   */
  work_id: string;
  /** The kind of recording the entry's wishes name; absent when none. */
  recording?: RecordingTrack | null;
  /**
   * True when only wishes naming `recording` belong to the entry: the work is
   * wished in several recordings, so wishes for any recording of it are an
   * entry of their own. The server sets it before it leaves out entries the
   * library already holds, so a client never infers it from the rest of the
   * queue.
   */
  own_track_only?: boolean;
  title: string;
  authors: string | null;
  asin: string | null;
  isbn: string | null;
  cover_url?: string | null;
  /** Same-origin path of this cover's processed images; see {@link coverSrc}. */
  cover_path?: string | null;
  description?: string | null;
  subtitle?: string | null;
  narrators?: string | null;
  series?: string | null;
  series_index?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  genres?: string | null;
  language?: string | null;
  store_editions?: StoreEdition[];
  purchase_hints?: PurchaseHint[];
  wish_count: number;
  /** Distinct people who have this title on an open wishlist. */
  wishers?: QueueWisher[];
  sample_uuids: string[];
  first_requested_at: string;
  last_requested_at: string;
  /** Final rank (`taste_score + wish_count` boost). */
  score?: number;
  taste_score?: number;
  reasons?: string[];
  /** How well it matches the viewer's taste, 0 to 100; absent when not known. */
  taste_match?: number;
}

/**
 * One hit from `/api/discover/search`.
 */
export interface CatalogSearchHit {
  work_key: string;
  title: string;
  authors: string | null;
  narrators: string | null;
  series: string | null;
  series_index?: string | null;
  asin: string | null;
  isbn: string | null;
  cover_url?: string | null;
  /** Same-origin path of this cover's processed images; see {@link coverSrc}. */
  cover_path?: string | null;
  store_editions: StoreEdition[];
  sources: string[];
  subtitle?: string | null;
  description?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  genres?: string | null;
  language?: string | null;
  is_abridged?: boolean | null;
  rating_overall?: number | null;
  rating_count?: number | null;
  price_cents?: number | null;
  purchase_hints?: PurchaseHint[];
  /** Branches of this library that currently list this title. */
  available_through?: BranchAvailability[];
  /** Whether the library already holds this edition or another edition of the book. */
  in_library?: LibraryCopy | null;
  /** The library work this hit is a copy of, when the library holds that work. */
  library_work_id?: string | null;
  /**
   * The languages the library holds that work in (codes), counting every
   * language its stored audio reads in. Absent when it is not held.
   */
  library_languages?: string[];
  /** How well it matches the viewer's taste, 0 to 100; absent when not known. */
  taste_match?: number;
}

/**
 * How the library holds a catalog search hit: `this_edition` when one of
 * the hit's ASIN, ISBN or store products belongs to a held edition,
 * `other_edition` when it holds another edition of the book (another
 * recording, or this one from another store).
 */
export type LibraryCopy = "this_edition" | "other_edition";

/**
 * The line a search row shows for a title the library already holds, with
 * the languages it holds the book in when they tell the reader something:
 * any for another edition (is it in a language they read?), and more than
 * one for this edition (a second reading came in the same file).
 *
 * @param copy - The hit's `in_library` mark.
 * @param languages - The hit's `library_languages`.
 * @param locale - The reader's locale, for the language names.
 * @returns "In your library", "Another edition in your library (German)",
 *   or `null` when the library holds neither.
 */
export function inLibraryLabel(
  copy: LibraryCopy | null | undefined,
  languages: readonly string[] = [],
  locale?: string,
): string | null {
  const named = (label: string, min: number) =>
    languages.length >= min
      ? `${label} (${languages.map((code) => languageName(code, locale)).join(", ")})`
      : label;
  switch (copy) {
    case "this_edition":
      return named("In your library", 2);
    case "other_edition":
      return named("Another edition in your library", 1);
    case null:
    case undefined:
      return null;
  }
}

/**
 * Server-supported Discover catalog sort keys.
 */
export type CatalogSearchSort =
  "relevance" | "popularity" | "rating" | "title" | "author" | "price" | "length";

/**
 * Ascending or descending catalog sort direction.
 */
export type CatalogSortDir = "asc" | "desc";

/**
 * Server-side include/exclude filters for catalog search.
 */
export type CatalogSearchFilters = {
  /** Least match with the viewer's taste, a percentage. */
  min_match?: "80" | "60";
  authors?: string[];
  narrators?: string[];
  series?: string[];
  genres?: string[];
  sources?: string[];
  exclude_sources?: string[];
  languages?: string[];
  exclude_narrators?: string[];
  min_rating?: number;
  min_length_minutes?: number;
  max_length_minutes?: number;
};

/**
 * Cursor-paginated catalog search page.
 */
export interface CatalogSearchPage {
  items: CatalogSearchHit[];
  page_size: number;
  has_more: boolean;
  next_cursor?: string | null;
  sort: string;
  sort_dir?: string;
  /**
   * The ids of the stores that did not answer, so the page may lack their
   * books. Absent when every store did.
   */
  unanswered?: string[];
}

/** Stored state of the caller's Discover shelves (`GET /api/discover/status`). */
export interface DiscoverStatus {
  subject: string;
  ready: boolean;
  scope?: string | null;
  feed_computed_at?: string | null;
  candidates_fetched_at?: string | null;
  /** True while a fetch or ranking for the caller is waiting or running. */
  updating: boolean;
}

/**
 * Queues a storefront fetch and ranking for the caller's shelves now, as
 * the Refresh button asks. A fetch already waiting absorbs the request.
 *
 * @returns The caller's Discover status once the fetch is queued.
 */
export async function requestDiscoverRefresh(): Promise<DiscoverStatus> {
  const res = await fetchWithTimeout(
    "/api/discover/refresh",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    },
    8_000,
    "Discover refresh",
  );
  return parseJson(res);
}

/**
 * Loads the caller's stored Discover shelves.
 *
 * @returns Discover feed payload; `state` says whether shelves are still being prepared.
 */
export async function fetchDiscoverFeed(): Promise<DiscoverFeed> {
  // The daemon only reads stored shelves (queued jobs build them), so this
  // answers quickly; live prices load per shelf, in batches (see lookupBatcher.ts).
  const res = await fetchWithTimeout(
    "/api/discover/recommendations",
    { credentials: "include" },
    8_000,
    "Discover feed",
  );
  return parseJson(res);
}

/**
 * Loads one page of a stored Discover shelf, for its See all view.
 *
 * @param shelfId - The shelf's id, as the feed gives it.
 * @param page - Where the page starts, how many titles it holds and how they are ordered.
 * @returns The page; a shelf the stored feed no longer holds is a 404 error.
 */
export async function fetchDiscoverShelf(
  shelfId: string,
  page: { offset: number; limit: number; sort: ShelfSort },
): Promise<DiscoverShelfPage> {
  const query = new URLSearchParams({
    offset: String(page.offset),
    limit: String(page.limit),
    sort: page.sort,
  });
  const res = await fetchWithTimeout(
    `/api/discover/shelves/${encodeURIComponent(shelfId)}?${query.toString()}`,
    { credentials: "include" },
    8_000,
    "Discover shelf",
  );
  return parseJson(res);
}

/** Most queries the lookup batch routes take in one request. */
const LOOKUP_BATCH_MAX = 24;
/** How long the first card's lookup waits for other cards to join its batch. */
const LOOKUP_BATCH_WINDOW_MS = 60;
/**
 * Batches of one kind in flight at once. Two lets the next page of cards go
 * out while a slow store holds the first, without one lookup kind taking
 * every connection the browser allows.
 */
const LOOKUP_BATCHES_IN_FLIGHT = 2;
/**
 * Longest a lookup batch waits for the covers on screen to load first. Covers
 * are what the viewer sees first; prices and details follow.
 */
const COVERS_FIRST_MAX_WAIT_MS = 2_000;

/**
 * Lets the covers on screen load before a lookup batch goes out.
 *
 * @returns A promise that resolves once they have, or after the cap.
 */
function coversFirst(): Promise<void> {
  return coversSettled(COVERS_FIRST_MAX_WAIT_MS);
}

function serializePurchaseHintsQuery(q: PurchaseHintsQuery) {
  return {
    title: q.title,
    authors: q.authors ?? undefined,
    asin: q.asin ?? undefined,
    isbn: q.isbn ?? undefined,
    candidate_source: q.candidate_source ?? undefined,
    candidate_product_id: q.candidate_product_id ?? undefined,
    store_editions: q.store_editions ?? [],
    region: q.region ?? "us",
  };
}

/**
 * Sends one purchase-hints batch; when the batch route fails, asks for each
 * query on its own instead.
 *
 * @param queries - At most {@link LOOKUP_BATCH_MAX} queries.
 * @returns One answer per query, in order.
 */
async function sendPurchaseHintsBatch(
  queries: PurchaseHintsQuery[],
): Promise<PurchaseHintsResponse[]> {
  try {
    const res = await fetchWithTimeout(
      "/api/discover/purchase-hints/batch",
      {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ queries: queries.map(serializePurchaseHintsQuery) }),
      },
      25_000,
      "Purchase hints batch",
    );
    const data = (await parseJson(res)) as { results: PurchaseHintsResponse[] };
    return queries.map((_, idx) => data.results[idx] ?? { hints: [], best: null });
  } catch {
    // Fall back to single-card requests if the batch endpoint fails.
    return Promise.all(
      queries.map(async (query) => {
        const res = await fetchWithTimeout(
          "/api/discover/purchase-hints",
          {
            method: "POST",
            credentials: "include",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(serializePurchaseHintsQuery(query)),
          },
          25_000,
          "Purchase hints",
        );
        return (await parseJson(res)) as PurchaseHintsResponse;
      }),
    );
  }
}

/** Purchase-hint lookups, batched (see `lookupBatcher.ts`). */
const purchaseHintsBatcher = createLookupBatcher<PurchaseHintsQuery, PurchaseHintsResponse>({
  maxBatch: LOOKUP_BATCH_MAX,
  windowMs: LOOKUP_BATCH_WINDOW_MS,
  maxInFlight: LOOKUP_BATCHES_IN_FLIGHT,
  keyOf: (q) => purchaseHintsClientKey(q),
  send: sendPurchaseHintsBatch,
  before: coversFirst,
  generation: lookupGeneration,
});

/**
 * One Audible customer review for title detail.
 */
export interface TitleReview {
  id?: string | null;
  title?: string | null;
  body: string;
  author_name?: string | null;
  overall_rating?: number | null;
  performance_rating?: number | null;
  story_rating?: number | null;
  submitted_at?: string | null;
}

/**
 * Public Audnexus / Audible catalog fields for detail dialogs.
 */
export interface TitleMeta {
  asin?: string | null;
  title?: string | null;
  subtitle?: string | null;
  authors?: string | null;
  narrators?: string | null;
  series?: string | null;
  series_index?: string | null;
  isbn?: string | null;
  cover_url?: string | null;
  /** Same-origin path of this cover's processed images; see {@link coverSrc}. */
  cover_path?: string | null;
  description?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  categories?: string | null;
  language?: string | null;
  /** `true` abridged / `false` unabridged when the storefront said so. */
  is_abridged?: boolean | null;
  /** The genre vocabulary concepts `categories` resolve to, as a library work lists them. */
  genre_concepts?: WorkGenre[];
  /** Audible community ratings (detail fetch only). */
  rating_overall?: number | null;
  rating_performance?: number | null;
  rating_story?: number | null;
  rating_count?: number | null;
  review_count?: number | null;
  /** @deprecated Prefer [`fetchTitleReviews`]. Title-meta no longer embeds reviews. */
  reviews?: TitleReview[];
}

/**
 * Audible review sort modes for title detail.
 */
export type TitleReviewsSort = "MostHelpful" | "MostRecent";

/**
 * Paginated title-reviews request body.
 */
export type TitleReviewsQuery = {
  asin: string;
  region?: string;
  page?: number;
  page_size?: number;
  sort_by?: TitleReviewsSort;
};

/**
 * One page of Audible customer reviews.
 */
export type TitleReviewsPage = {
  asin: string;
  page: number;
  page_size: number;
  has_more: boolean;
  sort_by?: string;
  reviews: TitleReview[];
};

const PURCHASE_HINTS_CLIENT_TTL_MS = 10 * 60_000;
const TITLE_META_CLIENT_TTL_MS = 6 * 60 * 60_000;
/** Most titles each Discover lookup cache keeps for the tab. */
const LOOKUP_CACHE_ENTRIES = 600;

/** Finished price answers per title (see `lookupCache.ts`). */
const purchaseHintsClientCache = createLookupCache<PurchaseHintsResponse>(
  "purchase-hints",
  PURCHASE_HINTS_CLIENT_TTL_MS,
  LOOKUP_CACHE_ENTRIES,
);
/** Details answers per title, `null` for none (see `lookupCache.ts`). */
const titleMetaClientCache = createLookupCache<TitleMeta | null>(
  "title-meta",
  TITLE_META_CLIENT_TTL_MS,
  LOOKUP_CACHE_ENTRIES,
);

function purchaseHintsClientKey(q: PurchaseHintsQuery): string {
  const editions = (q.store_editions ?? [])
    .map((e) => `${e.source}:${e.product_id}`)
    .sort()
    .join(",");
  return [
    q.title,
    q.authors ?? "",
    q.asin ?? "",
    q.isbn ?? "",
    q.candidate_source ?? "",
    q.candidate_product_id ?? "",
    editions,
    q.region ?? "us",
  ].join("|");
}

/**
 * Resolves purchase hints through a batch shared with every other card.
 *
 * Lookups asked close together go out as one batch request, one batch at a
 * time, after the covers on screen have loaded (see `lookupBatcher.ts`).
 *
 * @param body - Title identity and optional candidate edition.
 * @returns Hints list plus optional best pick (client-cached).
 */
export function fetchPurchaseHints(body: PurchaseHintsQuery): Promise<PurchaseHintsResponse> {
  const key = purchaseHintsClientKey(body);
  const cached = purchaseHintsClientCache.get(key);
  if (cached) return Promise.resolve(cached);
  const asked = lookupGeneration();
  return purchaseHintsBatcher(body).then((value) => {
    // An unfinished lookup is not kept, so the next ask reaches the server;
    // nor is one asked for a viewer who has since signed out.
    if (!value.incomplete && lookupGeneration() === asked) {
      purchaseHintsClientCache.set(key, value);
    }
    return value;
  });
}

/**
 * What a title cost at each store, from the prices the library kept. No
 * store is asked.
 *
 * @param body - The title, as for {@link fetchPurchaseHints}.
 * @returns The histories; none for a viewer who may not see prices.
 */
export async function fetchPriceHistory(body: PurchaseHintsQuery): Promise<PriceHistory> {
  const res = await fetchWithTimeout(
    "/api/discover/price-history",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    10_000,
    "Price history",
  );
  return (await parseJson(res)) as PriceHistory;
}

/**
 * Query for public title metadata enrichment.
 */
export type TitleMetaQuery = {
  title: string;
  authors?: string | null;
  asin?: string | null;
  isbn?: string | null;
  narrators?: string | null;
  length_minutes?: number | null;
  region?: string;
  /**
   * Store editions that listed the title. The server fills a sparse record
   * from the stores that answer their own product ids before asking ISBN
   * stores.
   */
  store_editions?: StoreEdition[] | null;
};

/** Most store editions the server accepts on one title-meta query. */
const TITLE_META_MAX_STORE_EDITIONS = 16;

/**
 * The store editions a title-meta query sends: the first
 * {@link TITLE_META_MAX_STORE_EDITIONS} with a source and product id.
 *
 * @param body - The title-meta query.
 * @returns The editions to send, possibly empty.
 */
function titleMetaEditions(body: TitleMetaQuery): StoreEdition[] {
  return (body.store_editions ?? [])
    .filter((edition) => edition.source.trim() !== "" && edition.product_id.trim() !== "")
    .slice(0, TITLE_META_MAX_STORE_EDITIONS);
}

function titleMetaClientKey(body: TitleMetaQuery): string {
  return [
    body.title,
    body.authors ?? "",
    body.asin ?? "",
    body.isbn ?? "",
    body.region ?? "us",
    titleMetaEditions(body)
      .map((edition) => `${edition.source}:${edition.product_id}`)
      .join(","),
  ].join("|");
}

function serializeTitleMetaQuery(body: TitleMetaQuery) {
  const storeEditions = titleMetaEditions(body);
  return {
    title: body.title,
    authors: body.authors ?? undefined,
    asin: body.asin ?? undefined,
    isbn: body.isbn ?? undefined,
    narrators: body.narrators ?? undefined,
    length_minutes: body.length_minutes ?? undefined,
    region: body.region ?? "us",
    store_editions: storeEditions.length > 0 ? storeEditions : undefined,
  };
}

/**
 * Sends one title-metadata batch and keeps each answer in the client cache.
 *
 * @param queries - At most {@link LOOKUP_BATCH_MAX} queries.
 * @returns One answer (or `null`) per query, in order.
 */
async function sendTitleMetaBatch(queries: TitleMetaQuery[]): Promise<(TitleMeta | null)[]> {
  const asked = lookupGeneration();
  const res = await fetchWithTimeout(
    "/api/discover/title-meta/batch",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ queries: queries.map(serializeTitleMetaQuery) }),
    },
    25_000,
    "Title metadata batch",
  );
  const data = (await parseJson(res)) as {
    results: (TitleMeta | null)[];
    incomplete?: boolean[];
  };
  return queries.map((query, idx) => {
    const meta = data.results[idx] ?? null;
    // A failed or late query, or one a store or provider failed for, is not
    // a final answer: keep it out of the cache so a later look asks again.
    const keep = data.incomplete?.[idx] !== true;
    if (keep && lookupGeneration() === asked) {
      titleMetaClientCache.set(titleMetaClientKey(query), meta);
    }
    return meta;
  });
}

/** Title-metadata lookups, batched (see `lookupBatcher.ts`). */
const titleMetaBatcher = createLookupBatcher<TitleMetaQuery, TitleMeta | null>({
  maxBatch: LOOKUP_BATCH_MAX,
  windowMs: LOOKUP_BATCH_WINDOW_MS,
  maxInFlight: LOOKUP_BATCHES_IN_FLIGHT,
  keyOf: titleMetaClientKey,
  send: sendTitleMetaBatch,
  before: coversFirst,
  generation: lookupGeneration,
});

/**
 * Fetches title metadata through a batch shared with every other card (see
 * {@link fetchPurchaseHints}).
 *
 * @param body - Title identity fields.
 * @returns Metadata or `null` when none matched (client-cached).
 */
export function fetchTitleMeta(body: TitleMetaQuery): Promise<TitleMeta | null> {
  const cached = titleMetaClientCache.get(titleMetaClientKey(body));
  if (cached !== undefined) return Promise.resolve(cached);
  return titleMetaBatcher(body);
}

/**
 * Loads a page of Audible customer reviews for title detail infinite scroll.
 *
 * @param body - ASIN, region, page, and sort.
 * @returns Reviews page payload.
 */
export async function fetchTitleReviews(body: TitleReviewsQuery): Promise<TitleReviewsPage> {
  const asin = body.asin.trim();
  const page = Math.max(1, body.page ?? 1);
  const page_size = Math.min(20, Math.max(1, body.page_size ?? 5));
  const sort_by = body.sort_by ?? "MostHelpful";
  const res = await fetchWithTimeout(
    "/api/discover/title-reviews",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        asin,
        region: body.region?.trim() || "us",
        page,
        page_size,
        sort_by,
      }),
    },
    25_000,
    "Title reviews",
  );
  return (await parseJson(res)) as TitleReviewsPage;
}

/** The body of `POST /api/discover/title-sample`. */
export type TitleSampleQuery = TitleMetaQuery & {
  /**
   * The library edition the details show, when the library holds one; the
   * stores are asked only when this node cannot cut a sample from it.
   */
  edition_id?: string | null;
};

/**
 * The answer of `POST /api/discover/title-sample`: at most one path; none
 * means no sample can be played here.
 */
export type TitleSample = {
  /**
   * Same-origin path of a sample cut from the held edition, when the
   * caller may hear it and this node reaches its audio.
   */
  edition_sample_path?: string | null;
  /**
   * Same-origin path of a storefront's public sample, served through this
   * daemon; absent when an edition sample is offered or no store offers one.
   */
  sample_path?: string | null;
  /**
   * The formats the sample can be served in, best first, when a path is
   * offered; the page asks for the first one its audio element can play
   * (`?format=<name>`). Absent means only the default MP3.
   */
  formats?: SampleFormat[];
};

/** One format a sample can be served in (`?format=<format>`). */
export type SampleFormat = {
  /** The name the sample routes take, such as `opus`, `aac` or `mp3`. */
  format: string;
  /** The media type the route answers with, for `canPlayType`. */
  content_type: string;
};

/**
 * Asks the daemon which sample a title's details can play: one cut from
 * the held edition, else a storefront's public sample, else none.
 *
 * @param body - The title, as sent to title-meta, and the held edition.
 * @returns The daemon's answer.
 */
export async function fetchTitleSample(body: TitleSampleQuery): Promise<TitleSample> {
  const res = await fetchWithTimeout(
    "/api/discover/title-sample",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    20_000,
    "Title sample",
  );
  return (await parseJson(res)) as TitleSample;
}

/**
 * Batch title-meta fetch (order preserved); shares the client TTL cache with singles.
 *
 * @param queries - Parallel title-meta queries.
 * @returns Metadata (or `null`) aligned with `queries`.
 */
export async function fetchTitleMetaBatch(
  queries: TitleMetaQuery[],
): Promise<(TitleMeta | null)[]> {
  if (queries.length === 0) return [];
  const results: (TitleMeta | null)[] = new Array(queries.length).fill(null);
  const pending: { index: number; query: TitleMetaQuery }[] = [];
  queries.forEach((query, index) => {
    const cached = titleMetaClientCache.get(titleMetaClientKey(query));
    if (cached !== undefined) {
      results[index] = cached;
    } else {
      pending.push({ index, query });
    }
  });
  // Through the shared batcher: same scheduling, covers first, no duplicates.
  const metas = await Promise.all(pending.map((item) => titleMetaBatcher(item.query)));
  pending.forEach((item, idx) => {
    results[item.index] = metas[idx] ?? null;
  });
  return results;
}

function browserCatalogLanguage(): string {
  try {
    const raw =
      (typeof navigator !== "undefined" && (navigator.languages?.[0] || navigator.language)) ||
      "en";
    const primary = String(raw).trim().toLowerCase().split(/[-_]/)[0];
    if (primary && /^[a-z]{2,3}$/.test(primary)) return primary;
  } catch {
    /* ignore */
  }
  return "en";
}

/**
 * Searches the Discover catalog across enabled storefronts.
 *
 * Returns an empty page (without calling the network) when `q` trims to fewer
 * than 2 characters. Language defaults to the browser locale unless
 * `allLanguages` is set.
 *
 * @param q - Free-text query (minimum 2 characters after trim).
 * @param opts - Pagination cursor, sort, language, and server-side facet filters.
 * @returns Cursor-paginated search page (or an empty stub when `q` is too short).
 */
export async function searchCatalog(
  q: string,
  opts?: {
    page_size?: number;
    /** @deprecated use page_size */
    limit?: number;
    cursor?: string | null;
    /** `for_you` puts each page in the order of the viewer's taste. */
    sort?: CatalogSearchSort | "for_you";
    sort_dir?: CatalogSortDir;
    field?: "author" | "narrator" | "series" | "genre";
    lang?: string;
    /** When true, do not hard-filter by language. */
    allLanguages?: boolean;
    filters?: CatalogSearchFilters;
    /**
     * `"store"` keeps the stores' order without asking the embedding
     * model, for suggestions shown while the person types. Default: the
     * server orders a relevance page with its meaning when it can.
     */
    rank?: "meaning" | "store";
  },
): Promise<CatalogSearchPage> {
  const trimmed = q.trim();
  if (trimmed.length < 2) {
    return {
      items: [],
      page_size: 0,
      has_more: false,
      next_cursor: null,
      sort: opts?.sort ?? "relevance",
      sort_dir: opts?.sort_dir ?? "desc",
    };
  }
  const pageSize = opts?.page_size ?? opts?.limit ?? 24;
  const sp = new URLSearchParams({
    q: trimmed,
    page_size: String(pageSize),
  });
  if (opts?.cursor) sp.set("cursor", opts.cursor);
  if (opts?.sort) sp.set("sort", opts.sort);
  if (opts?.sort_dir) sp.set("sort_dir", opts.sort_dir);
  if (opts?.field) sp.set("field", opts.field);
  sp.set("lang", opts?.lang?.trim() || browserCatalogLanguage());
  if (opts?.allLanguages) sp.set("all_languages", "true");
  if (opts?.rank) sp.set("rank", opts.rank);
  const f = opts?.filters;
  if (f?.authors?.length) sp.set("author", f.authors.join(","));
  if (f?.narrators?.length) sp.set("narrator", f.narrators.join(","));
  if (f?.series?.length) sp.set("series", f.series.join(","));
  if (f?.genres?.length) sp.set("genre", f.genres.join(","));
  if (f?.sources?.length) sp.set("source", f.sources.join(","));
  if (f?.exclude_sources?.length) {
    sp.set("exclude_source", f.exclude_sources.join(","));
  }
  if (f?.languages?.length) sp.set("language", f.languages.join(","));
  if (f?.exclude_narrators?.length) {
    sp.set("exclude_narrator", f.exclude_narrators.join(","));
  }
  if (f?.min_rating != null && f.min_rating > 0) {
    sp.set("min_rating", String(f.min_rating));
  }
  if (f?.min_length_minutes != null && f.min_length_minutes > 0) {
    sp.set("min_length_minutes", String(f.min_length_minutes));
  }
  if (f?.max_length_minutes != null && f.max_length_minutes > 0) {
    sp.set("max_length_minutes", String(f.max_length_minutes));
  }
  if (f?.min_match) sp.set("min_match", f.min_match);
  const res = await fetchWithTimeout(
    `/api/discover/search?${sp}`,
    { credentials: "include" },
    14_000,
    "Catalog search",
  );
  return parseJson(res);
}

/**
 * Loads the current user's wishlist items.
 *
 * @returns Title-request rows.
 */
export async function fetchWishlist(): Promise<Wish[]> {
  const res = await fetchWithTimeout(
    "/api/wishlist",
    { credentials: "include" },
    8_000,
    "Wishlist",
  );
  return parseJson(res);
}

/**
 * Loads the global request queue (shared demand).
 *
 * @returns Aggregated queue entries.
 */
export async function fetchRequestQueue(): Promise<GlobalQueueEntry[]> {
  const res = await fetch("/api/request-queue", { credentials: "include" });
  return parseJson(res);
}

/**
 * One entry of the shared request queue, as a wish names it to join it: the
 * server then wishes for that entry's work and edition.
 */
export type QueueEntryRef = Pick<GlobalQueueEntry, "work_id" | "recording">;

/**
 * Adds a title to the current user's wishlist.
 *
 * @param body - Title fields, optional catalog enrichment, and the request
 *   queue's entry when the wish joins one.
 * @returns Created title-request row.
 */
export async function createWishlistItem(body: {
  title: string;
  authors?: string;
  asin?: string;
  isbn?: string;
  notes?: string;
  store_editions?: StoreEdition[];
  purchase_hints?: PurchaseHint[];
  cover_url?: string | null;
  description?: string | null;
  subtitle?: string | null;
  narrators?: string | null;
  series?: string | null;
  series_index?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  genres?: string | null;
  language?: string | null;
  queue_entry?: QueueEntryRef;
}): Promise<TitleRequest> {
  const res = await fetch("/api/wishlist", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Deletes a wishlist title-request owned by the current user.
 *
 * @param uuid - Wishlist title-request uuid from {@link fetchWishlist}.
 * @returns The removed title-request row as echoed by the API.
 */
export async function removeWishlistItem(uuid: string): Promise<TitleRequest> {
  const res = await fetch(`/api/wishlist/${encodeURIComponent(uuid)}`, {
    method: "DELETE",
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Reads one page of the signed-in person's notification inbox.
 *
 * @param options - `cursor` from the previous page and a page size.
 * @returns The page, malformed entries dropped.
 */
export async function fetchInbox(
  options: { cursor?: string | null; limit?: number } = {},
): Promise<InboxPageView> {
  const query = new URLSearchParams();
  if (options.cursor) query.set("cursor", options.cursor);
  if (options.limit !== undefined) query.set("limit", String(options.limit));
  const suffix = query.size > 0 ? `?${query.toString()}` : "";
  const res = await fetch(`/api/me/notifications/inbox${suffix}`, { credentials: "include" });
  return parseInboxPage(await parseJson<unknown>(res));
}

/**
 * Marks one inbox entry read, or the whole inbox when no id is given.
 *
 * @param notificationId - The entry to mark, or `null` for all of them.
 * @returns How many entries changed.
 */
export async function markInboxRead(notificationId: string | null): Promise<number> {
  const res = await fetch("/api/me/notifications/inbox/read", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ notification_id: notificationId }),
  });
  const body = await parseJson<{ marked?: unknown }>(res);
  return typeof body.marked === "number" ? body.marked : 0;
}

/** Why account mail cannot be sent yet. */
export type AccountMailNotReady = "not_configured" | "notifier_missing" | "no_public_origin";

/** Account mail's settings and whether it can be sent. */
export interface AccountMailStatus {
  /** The notifier instance that sends account mail, or `null`. */
  plugin_instance_id: string | null;
  /** Whether invites and verification messages are sent. */
  ready: boolean;
  /** Why not, when not ready. */
  not_ready: AccountMailNotReady | null;
  /** When the mail service last took a test message (RFC 3339), or `null`. */
  tested_at: string | null;
}

/** A notifier instance from the notifications catalog. */
export interface NotifierOption {
  /** Plugin instance id. */
  plugin_instance_id: string;
  /** Name shown in pickers. */
  name: string;
  /** Whether it can send account mail. */
  account_mail: boolean;
  /** What it reports after its service took a message; empty for nothing. */
  delivery_reports: DeliveryReportKind[];
}

/**
 * Lists the installed notifier instances (`GET /api/notifications/catalog`).
 *
 * @returns The notifiers, in the server's order.
 */
export async function listNotifiers(): Promise<NotifierOption[]> {
  const res = await fetch("/api/notifications/catalog", { credentials: "include" });
  const body = await parseJson<{ notifiers?: NotifierOption[] }>(res);
  return body.notifiers ?? [];
}

/**
 * Reads account mail's settings and status.
 *
 * @returns The status.
 */
export async function getAccountMail(): Promise<AccountMailStatus> {
  const res = await fetch("/api/notifications/account-mail", { credentials: "include" });
  return parseJson(res);
}

/**
 * Reads one page of the messages a notifier sent, newest first.
 *
 * @param instanceId - The notifier's plugin instance id.
 * @param cursor - `next_cursor` of the previous page, or `null` for the first.
 * @returns The page.
 */
export async function fetchDeliveries(
  instanceId: string,
  cursor: string | null,
): Promise<{ deliveries: DeliveryView[]; next_cursor: string | null }> {
  const query = new URLSearchParams({ plugin_instance_id: instanceId, limit: "20" });
  if (cursor) query.set("cursor", cursor);
  const res = await fetch(`/api/notifications/deliveries?${query.toString()}`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Reads one page of the account mail that was sent, newest first.
 *
 * @param cursor - `next_cursor` of the previous page, or `null` for the first.
 * @returns The page.
 */
export async function fetchAccountMailLog(
  cursor: string | null,
): Promise<{ messages: AccountMailView[]; next_cursor: string | null }> {
  const query = new URLSearchParams({ limit: "20" });
  if (cursor) query.set("cursor", cursor);
  const res = await fetch(`/api/notifications/account-mail/messages?${query.toString()}`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Chooses the notifier instance that sends account mail.
 *
 * @param pluginInstanceId - The instance, or `null` to turn account mail off.
 * @returns The status after the change.
 */
export async function putAccountMail(pluginInstanceId: string | null): Promise<AccountMailStatus> {
  const res = await fetch("/api/notifications/account-mail", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ plugin_instance_id: pluginInstanceId }),
  });
  return parseJson(res);
}

/**
 * Mails a test message to the caller's own address.
 *
 * @returns The queued message's id.
 */
export async function sendAccountMailTest(): Promise<{ mail_id: string }> {
  const res = await fetch("/api/notifications/account-mail/test", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Mails a user a new invite.
 *
 * @param id - User id.
 * @returns The queued message's id.
 */
export async function emailUserInvite(id: number): Promise<{ mail_id: string }> {
  const res = await fetch(`/api/users/${encodeURIComponent(String(id))}/invite-email`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/**
 * Asks for a new link that verifies the caller's email address.
 *
 * @returns The queued message's id.
 */
export async function requestEmailVerification(): Promise<{ mail_id: string }> {
  const res = await fetch("/api/auth/profile/email/verification", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  return parseJson(res);
}

/** The second factor a password-reset link asks for before it sets a password. */
export type ResetFactor = "none" | "totp" | "passkey";

/**
 * Whether the sign-in page may offer "Forgot password": account mail is set
 * up and a test message through it was delivered. Needs no sign-in.
 *
 * @returns True when self-service password reset is on.
 */
export async function passwordResetAvailable(): Promise<boolean> {
  const res = await fetch("/api/auth/password-reset", { credentials: "include" });
  const body = await parseJson<{ available: boolean }>(res);
  return body.available;
}

/**
 * Asks for a password-reset link. The answer is the same whether or not an
 * account has the address, so it never says whether a mail was sent.
 *
 * @param email - The address to send the link to.
 * @returns Resolves once the library accepted the request.
 */
export async function requestPasswordReset(email: string): Promise<void> {
  const res = await fetch("/api/auth/password-reset", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ email }),
  });
  await parseJson(res);
}

/** What a working password-reset link needs to finish. */
export interface ResetLinkState {
  /** The second factor finishing the reset asks for. */
  second_factor: ResetFactor;
  /** Whether a recovery code may stand in for that factor. */
  recovery_code: boolean;
  /**
   * For an account with a second factor: the days a recovery started from
   * this link waits before it completes on its own, or `null` when only an
   * administrator's approval completes it.
   */
  recovery_delay_days: number | null;
}

/**
 * Checks a password-reset link without using it up.
 *
 * @param token - The token from the link.
 * @returns The second factor finishing the reset asks for, and whether a
 *   recovery code may stand in for it.
 */
export async function checkPasswordReset(token: string): Promise<ResetLinkState> {
  const res = await fetch("/api/auth/password-reset/check", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token }),
  });
  const body = await parseJson<Partial<ResetLinkState>>(res);
  return {
    second_factor: body.second_factor ?? "none",
    recovery_code: body.recovery_code === true,
    recovery_delay_days:
      typeof body.recovery_delay_days === "number" ? body.recovery_delay_days : null,
  };
}

/**
 * Starts a recovery for an account whose second factor and recovery codes
 * are lost. The link is used up; the new password applies when the
 * recovery completes.
 *
 * @param token - The token from the link.
 * @param password - The password the recovery sets.
 * @returns When it completes on its own, or `null` when it waits for an
 *   administrator.
 */
export async function startRecovery(
  token: string,
  password: string,
): Promise<{ completes_at: string | null }> {
  const res = await fetch("/api/auth/password-reset/recovery", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token, password }),
  });
  return parseJson(res);
}

/**
 * Cancels a recovery from the link in one of its notices. Needs no
 * sign-in, and answers the same whether or not anything was cancelled.
 *
 * @param token - The token from the link.
 * @returns Resolves once the library answered.
 */
export async function cancelRecovery(token: string): Promise<void> {
  const res = await fetch("/api/auth/recovery/cancel", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token }),
  });
  await parseJson(res);
}

/** One pending recovery in the administrators' list. */
export interface PendingRecovery {
  /** The user recovering. */
  user_id: number;
  /** Their display name, when they have one. */
  display_name: string | null;
  /** Their role. */
  role: string;
  /** The verified address the reset link went to. */
  email: string;
  /** When it started (RFC 3339). */
  started_at: string;
  /** When it completes on its own (RFC 3339), or `null` when it waits for an approval. */
  completes_at: string | null;
  /** Whether the caller may approve or refuse it. */
  actionable: boolean;
}

/**
 * Lists every pending recovery, following the pages.
 *
 * @returns The pending recoveries, by user id.
 */
export async function listRecoveries(): Promise<PendingRecovery[]> {
  const all: PendingRecovery[] = [];
  let after: number | null = null;
  for (;;) {
    const query: string = after === null ? "" : `?after=${after}`;
    const res = await fetch(`/api/users/recoveries${query}`, { credentials: "include" });
    const page = await parseJson<{ recoveries: PendingRecovery[]; next_after: number | null }>(res);
    all.push(...page.recoveries);
    if (page.next_after === null || page.next_after === after) return all;
    after = page.next_after;
  }
}

/**
 * The query naming the recovery an administrator reviewed.
 *
 * @param startedAt - The recovery's `started_at`, as the list showed it.
 * @returns The query string, with its `?`.
 */
function reviewedQuery(startedAt: string): string {
  return `?${new URLSearchParams({ started_at: startedAt }).toString()}`;
}

/**
 * Approves a user's pending recovery, only while it is the one reviewed.
 *
 * @param id - User id.
 * @param startedAt - The reviewed recovery's `started_at`; the library
 *   answers `409` `recovery_changed` when it started again since.
 * @returns Resolves once the recovery completed.
 */
export async function approveRecovery(id: number, startedAt: string): Promise<void> {
  const path = `/api/users/${encodeURIComponent(String(id))}/recovery/approve`;
  const res = await fetch(`${path}${reviewedQuery(startedAt)}`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: "{}",
  });
  await parseJson(res);
}

/**
 * Refuses a user's pending recovery, only while it is the one reviewed.
 *
 * @param id - User id.
 * @param startedAt - The reviewed recovery's `started_at`; the library
 *   answers `409` `recovery_changed` when it started again since.
 * @returns Resolves once it was refused.
 */
export async function refuseRecovery(id: number, startedAt: string): Promise<void> {
  const path = `/api/users/${encodeURIComponent(String(id))}/recovery`;
  const res = await fetch(`${path}${reviewedQuery(startedAt)}`, {
    method: "DELETE",
    credentials: "include",
  });
  if (!res.ok) await parseJson(res);
}

/** The library's delayed self-recovery waits, in days; 0 means off. */
export interface RecoveryPolicy {
  /** Days for Members. */
  member_delay_days: number;
  /** Days for Administrators and Owners. */
  administrator_delay_days: number;
}

/**
 * Reads the delayed self-recovery policy (the operator or an Owner).
 *
 * @returns The waits.
 */
export async function getRecoveryPolicy(): Promise<RecoveryPolicy> {
  const res = await fetch("/api/auth/recovery-policy", { credentials: "include" });
  return parseJson(res);
}

/**
 * Sets the delayed self-recovery policy (the operator or an Owner).
 *
 * @param policy - The new waits, 0 to 90 days each.
 * @returns The policy after the change.
 */
export async function putRecoveryPolicy(policy: RecoveryPolicy): Promise<RecoveryPolicy> {
  const res = await fetch("/api/auth/recovery-policy", {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(policy),
  });
  return parseJson(res);
}

/**
 * Begins the passkey step of a password reset.
 *
 * @param token - The token from the link.
 * @returns WebAuthn request options for the account's passkeys.
 */
export async function passwordResetPasskeyBegin(token: string): Promise<{
  challenge_id: string;
  publicKey: Record<string, unknown>;
}> {
  const res = await fetch("/api/auth/password-reset/passkey", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token }),
  });
  return parseJson(res);
}

/**
 * Finishes a password reset: sets the password and signs every device out.
 *
 * @param body - The link's token, the new password, and the second factor
 *   the link asked for (a code or a passkey assertion) or a recovery code
 *   in its place, if any.
 * @returns How many sessions were signed out.
 */
export async function finishPasswordReset(body: {
  token: string;
  password: string;
  totp_code?: string;
  passkey?: { challenge_id: string; credential: Record<string, unknown> };
  recovery_code?: string;
}): Promise<{ revoked_sessions: number | null }> {
  const res = await fetch("/api/auth/password-reset/finish", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return parseJson(res);
}

/**
 * Uses a mailed verification link. Needs no sign-in.
 *
 * @param token - The token from the link.
 * @returns Whether the address was verified.
 */
export async function verifyEmail(token: string): Promise<{ verified: boolean }> {
  const res = await fetch("/api/auth/verify-email", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token }),
  });
  return parseJson(res);
}

/** Which pages exist for a series or a person: `/series/{id}` and `/people/{id}`. */
export type EntityKind = "series" | "people";

/** The Library's lists of series and people; a person can be in both of the last two. */
export type EntityListKind = "series" | "authors" | "narrators";

/** A series or person a page links to. */
export interface EntityLink {
  /** The library's id for the series or person. */
  id: string;
  /** Display name. */
  name: string;
}

/** What a store says about a series or person. */
export interface EntityStoreText {
  /** The store's description or biography, whole. */
  description?: string;
  /** Same-origin path of the store's image; see {@link coverSrc}. */
  image_path?: string;
  /** The store's own page; absent for a patron who may not see store links. */
  page_url?: string;
  /** Id of the store the text and the page are from; absent when none has any. */
  source?: string;
  /** Books the store lists in the series (or by the person). */
  book_count?: number;
  /** True while a catalog fill queued for this page runs: read it again when jobs change. */
  filling: boolean;
}

/** One entry of a series page, in reading order. */
export interface SeriesEntry {
  /** The entry's work. */
  work_id: string;
  /** Position in the series, as the store gave it. */
  position?: string;
  /** The work as the Library lists it, when the library holds it. */
  held?: WorkSummary;
  /** The store card, when the library does not hold it. */
  card?: Recommendation;
  /** True when the caller has an open wish for the work. */
  wished: boolean;
}

/** What the books missing from a series cost together. */
export interface MissingPrice {
  /** The sum of each book's cheapest price, in minor units. */
  total_cents: number;
  /** ISO 4217 currency of the sum. */
  currency: string;
  /** The one store every cheapest price is from, when it is one. */
  source?: string;
  /** Books the sum covers. */
  priced: number;
  /**
   * Missing books left out of the sum: those with no current price and
   * those priced only in another currency than `currency`.
   */
  unpriced: number;
}

/** One kind of recording a series exists in (a series page tab). */
export interface SeriesTrack {
  /** Pass to {@link fetchSeriesPage} to open the page on this recording. */
  key: string;
  /** The kind of recording. */
  recording: RecordingTrack;
  /** How many books the series has in this kind, counted as the page's `books`. */
  entries: number;
  /** How many of those the library holds in this kind. */
  held: number;
}

/** `GET /api/series/{id}`. */
export interface SeriesPage {
  /** The series' id (the one it merged into, for a retired id). */
  id: string;
  /** Display name. */
  name: string;
  /** The series' authors, most books first. */
  authors: EntityLink[];
  /** Who reads its books, most books first. */
  narrators: EntityLink[];
  /** What a store says about it. */
  store: EntityStoreText;
  /** The kinds of recording the series exists in, one per tab. */
  tracks: SeriesTrack[];
  /** The `key` of the track `entries` show; absent when there is none. */
  track?: string;
  /** The entries the caller may see in the shown track, in reading order. */
  entries: SeriesEntry[];
  /** How many of `books` the library holds (in the shown track). */
  held: number;
  /**
   * How many books the series has in the shown track. Copies of one book
   * count once, so it can be less than `entries` lists. A box set is none,
   * unless the series is sold only in box sets; the books only a held one
   * contains count. A book that is not out yet is none until the library
   * holds it. The statistics count the same way.
   */
  books: number;
  /** What the missing entries cost, when any has a price the caller may see. */
  missing?: MissingPrice;
  /** The caller's follow of the series; absent when they don't follow it. */
  follow?: Follow;
  /**
   * The average match of its books with the viewer's taste, 0 to 100;
   * absent when fewer than two are known.
   */
  taste_match?: number;
}

/** A series on a person page. */
export interface PersonSeries extends EntityLink {
  /** The person's books in it the page shows, each in `held` or `others`. */
  work_ids: string[];
}

/** One kind of recording of a work, with how many there are of it. */
export interface RecordingCount {
  /** The kind, whether it is abridged, and its language. */
  recording: RecordingTrack;
  /** Recordings of the kind the library has or a store sells. */
  count: number;
  /** Whether the library has one of them. */
  held: boolean;
  /** Whether it is in a language the viewer does not read. */
  other_language: boolean;
}

/** What one work of a person page is recorded as. */
export interface WorkRecordings {
  /** The work, in `held` or `others`. */
  work_id: string;
  /** Its kinds of recording, the ones the library has first. */
  recordings: RecordingCount[];
}

/** The books of a person page in one language the viewer does not read. */
export interface LanguageGroup {
  /** Language code, such as `es`. */
  language: string;
  /** The works in it, each in `held` or `others`. */
  work_ids: string[];
}

/** What a person does in a work: writes it (or hosts it, for a podcast), or reads it aloud. */
export type PersonRole = "author" | "narrator";

/** A person's part in one work of their page. */
export interface PersonWork {
  /** The work, in `held` or `others`. */
  work_id: string;
  /** What they did in it; both for an author who reads their own book. */
  roles: PersonRole[];
  /** The formats the library or a store has it in; empty when none is known. */
  formats: WorkFormat[];
}

/** A person a page names with a count of shared books. */
export interface Collaborator extends EntityLink {
  /** Books on the page they are credited on. */
  works: number;
}

/** Where a biography or picture came from, for its credit line. */
export interface PersonCredit {
  /** Plugin key of the store or metadata provider that gave it. */
  provider: string;
  /** Who publishes it, such as `Wikipedia` or the store; absent for a store no longer here. */
  name?: string;
  /** The page it is from; absent for a patron who may not see store links. */
  url?: string;
  /** The person to credit for it, such as a photographer. */
  credit?: string;
  /** The licence it may be used under, such as `CC-BY-SA-4.0`. */
  licence?: string;
}

/** Who an author or narrator is, each part from the first source that has one. */
export interface PersonAbout {
  /** The biography; absent when no source has one. */
  biography?: {
    /** Plain text; a blank line separates paragraphs. */
    text: string;
    /** Where it came from; absent for one this library wrote. */
    source?: PersonCredit;
  };
  /** The picture; absent when no source has one. */
  picture?: {
    /** Same-origin path of the picture; see {@link coverSrc}. */
    image_path: string;
    /** Where it came from. */
    source: PersonCredit;
  };
  /** True while a lookup queued for this page runs: read it again when jobs change. */
  filling: boolean;
  /** True when the caller may write this library's own biography. */
  editable: boolean;
}

/** `GET /api/contributors/{id}`. */
export interface PersonPage {
  /** The person's id (the one it merged into, for a retired id). */
  id: string;
  /** Display name. */
  name: string;
  /** What a store says about them. */
  store: EntityStoreText;
  /** Their biography and picture, with where each came from. */
  about: PersonAbout;
  /** Their books the library holds, by title. */
  held: WorkSummary[];
  /** The series of their books, by name. */
  series: PersonSeries[];
  /** Their other books the pool knows, newest first. */
  others: Recommendation[];
  /**
   * The books in languages the viewer does not read, one group a language,
   * most books first; a book in none is in one of theirs or of no known one.
   */
  other_languages: LanguageGroup[];
  /** What each work of `held` and `others` is recorded as. */
  recordings: WorkRecordings[];
  /** What they did in each work of `held` and `others`, and its formats. */
  works: PersonWork[];
  /** The narrators of what they wrote, most works first, without themselves. */
  read_by: Collaborator[];
  /** The authors of what they read, most works first, without themselves. */
  reads: Collaborator[];
  /** The top genres of `others`, for someone who reads more than they write. */
  genres: { name: string; work_ids: string[] }[];
  /** The caller's follow of the person; absent when none. */
  follow?: Follow;
  /**
   * The average match of its books with the viewer's taste, 0 to 100;
   * absent when fewer than two are known.
   */
  taste_match?: number;
}

/** What a patron can follow: a series, or a person in everything they do. */
export type FollowKind = "series" | "person";

/** A series or person the caller follows (`GET /api/follows`). */
export interface Follow {
  /** What is followed. */
  kind: FollowKind;
  /** The series' or person's id (the one it merged into, for a retired id). */
  id: string;
  /** Display name. */
  name: string;
  /** Whether the caller is told about new titles. */
  notify: boolean;
  /**
   * The series track new entries are wished for in, as a {@link SeriesTrack}
   * `key`; absent when the follow wishes for nothing.
   */
  wish_track?: string;
  /** When the follow began (RFC 3339). */
  created_at: string;
}

/** What `POST /api/series/{id}/wish` did. */
export interface SeriesWishResult {
  /** The follow that keeps wishing for new entries. */
  follow: Follow;
  /** Wishes it made for entries the library lacks. */
  wished: number;
}

/** One tile of a Library browse list. */
export interface EntityTile extends EntityLink {
  /** Held works it names that the caller may see. */
  works: number;
  /** Same-origin paths of the covers of up to three of those works. */
  cover_paths: string[];
  /** Same-origin path of the person's picture; absent for a series. */
  picture_path?: string;
  /**
   * The average match of its books with the viewer's taste, 0 to 100;
   * absent when fewer than two are known.
   */
  taste_match?: number;
}

/** One page of a Library browse list. */
export interface EntityBrowsePage {
  /** The tiles, by name. */
  items: EntityTile[];
  /** Pass as `cursor` for the next page; absent on the last. */
  next_cursor?: string;
}

/** `GET /api/works/{work_id}/entities`: the names a title links. */
export interface WorkEntities {
  /** The work's series. */
  series: EntityLink[];
  /** Its authors. */
  authors: EntityLink[];
  /** Its narrators. */
  narrators: EntityLink[];
}

/**
 * Reads a series page.
 *
 * @param id - The series' id.
 * @param track - The `key` of the track to show; omit for the one the library
 *   holds most of.
 * @returns The page.
 */
export async function fetchSeriesPage(id: string, track?: string): Promise<SeriesPage> {
  const query = track ? `?track=${encodeURIComponent(track)}` : "";
  const res = await fetchRetryingBusy(`/api/series/${encodeURIComponent(id)}${query}`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Reads a person's page: what they wrote, read and host.
 *
 * @param id - The person's id.
 * @returns The page.
 */
export async function fetchPersonPage(id: string): Promise<PersonPage> {
  const res = await fetchRetryingBusy(`/api/contributors/${encodeURIComponent(id)}`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Writes this library's own biography of an author or narrator, which their
 * page shows before any other source's.
 *
 * @param id - The person's id.
 * @param text - The biography, as plain text.
 * @returns Resolves when it is saved.
 */
export async function saveBiography(id: string, text: string): Promise<void> {
  const res = await fetch(`/api/contributors/${encodeURIComponent(id)}/biography`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text }),
  });
  if (!res.ok) await parseJson(res);
}

/**
 * Removes this library's own biography of an author or narrator, so their
 * page shows what the stores and metadata sources say again.
 *
 * @param id - The person's id.
 * @returns Resolves when it is gone.
 */
export async function removeBiography(id: string): Promise<void> {
  const res = await fetch(`/api/contributors/${encodeURIComponent(id)}/biography`, {
    method: "DELETE",
    credentials: "include",
  });
  if (!res.ok) await parseJson(res);
}

/**
 * Lists what the caller follows, by kind and then name.
 *
 * @returns The follows.
 */
export async function fetchFollows(): Promise<Follow[]> {
  const res = await fetchRetryingBusy("/api/follows", { credentials: "include" });
  const body = await parseJson<{ follows: Follow[] }>(res);
  return body.follows;
}

/**
 * Follows a series or person, or changes an existing follow.
 *
 * @param kind - What to follow.
 * @param id - The series' or person's id.
 * @param choice - Whether to be told about new titles (default on) and, for a
 *   series, the track to keep wishing in.
 * @returns The follow as stored.
 */
export async function setFollow(
  kind: FollowKind,
  id: string,
  choice: { notify?: boolean; wish_track?: string } = {},
): Promise<Follow> {
  const res = await fetch(`/api/follows/${kind}/${encodeURIComponent(id)}`, {
    method: "PUT",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(choice),
  });
  return parseJson(res);
}

/**
 * Stops following a series or person.
 *
 * @param kind - What is followed.
 * @param id - The series' or person's id.
 * @returns Resolves when the follow is gone.
 */
export async function removeFollow(kind: FollowKind, id: string): Promise<void> {
  const res = await fetch(`/api/follows/${kind}/${encodeURIComponent(id)}`, {
    method: "DELETE",
    credentials: "include",
  });
  if (!res.ok) {
    await parseJson(res);
  }
}

/**
 * Wishes for every entry of a series the library lacks in one track, and
 * follows the series so new entries are wished for too.
 *
 * @param id - The series' id.
 * @param track - The track's `key`; omit for the series' default track.
 * @returns The follow and how many wishes it made.
 */
export async function wishForSeries(id: string, track?: string): Promise<SeriesWishResult> {
  const res = await fetch(`/api/series/${encodeURIComponent(id)}/wish`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(track ? { track } : {}),
  });
  return parseJson(res);
}

/** A genre or theme the books of a page share. */
export interface SharedLabel {
  /** Genre id, as the Library's genre filter takes it; absent for a theme. */
  id?: string;
  /** The words to show. */
  label: string;
  /** The page's books that carry it. */
  work_ids: string[];
}

/** One book of a similar series or person, for its cover. */
export interface SimilarCover {
  /** The book's work. */
  work_id: string;
  /** Its title. */
  title: string;
  /** Same-origin path of its cover; absent without one. */
  cover_path?: string;
}

/** A series or person like the one a page is about. */
export interface SimilarEntity extends EntityLink {
  /** A series' authors; empty for a person. */
  authors: EntityLink[];
  /** Same-origin path of a person's picture; absent for a series. */
  image_path?: string;
  /** Its books the caller may see, in the library and at the stores. */
  books: number;
  /** How many of those the library holds. */
  held: number;
  /** Up to five of its books for their covers. */
  covers: SimilarCover[];
  /** Genres and themes both share, at most three. */
  shared: string[];
  /**
   * The average match of its books with the viewer's taste, 0 to 100;
   * absent when fewer than two are known.
   */
  taste_match?: number;
}

/** What a series or person is known for, and the ones most like it. */
export interface SimilarEntities {
  /** What a person is compared as: the role with more of their books. Absent for a series. */
  role?: PersonRole;
  /** The genres and themes its books share, best first. */
  known_for: { genres: SharedLabel[]; themes: SharedLabel[] };
  /** `ready` when `similar` was looked up; otherwise why it is empty. */
  state: "ready" | "no_model" | "embedding";
  /** Whether asking again in a few seconds may list more. */
  pending: boolean;
  /** The most alike, closest first. */
  similar: SimilarEntity[];
}

/**
 * Reads what a series or person is known for and who or what is most like
 * it. Slower than the page itself, so ask once that is shown.
 *
 * @param kind - The kind of page.
 * @param id - The series' or person's id.
 * @returns The answer.
 */
export async function fetchSimilarEntities(kind: EntityKind, id: string): Promise<SimilarEntities> {
  const key = encodeURIComponent(id);
  const path =
    kind === "series" ? `/api/series/${key}/similar` : `/api/contributors/${key}/similar`;
  return parseJson(await fetchRetryingBusy(path, { credentials: "include" }));
}

/**
 * Reads one page of the Library's series, authors or narrators.
 *
 * @param kind - Which list.
 * @param format - Count only the works the library has in this format;
 *   `null` for every work.
 * @param cursor - The previous page's `next_cursor`.
 * @returns The page.
 */
export async function fetchLibraryEntities(
  kind: EntityListKind,
  format: WorkFormat | null,
  cursor?: string,
): Promise<EntityBrowsePage> {
  const sp = new URLSearchParams({ limit: "60" });
  if (format) sp.set("format", format);
  if (cursor) sp.set("cursor", cursor);
  const res = await fetchRetryingBusy(`/api/library/${kind}?${sp}`, {
    credentials: "include",
  });
  return parseJson(res);
}

/**
 * Reads the series, authors and narrators of a work, for name links.
 *
 * @param workId - The work.
 * @returns Its names with their page ids.
 */
export async function fetchWorkEntities(workId: string): Promise<WorkEntities> {
  const res = await fetchRetryingBusy(`/api/works/${encodeURIComponent(workId)}/entities`, {
    credentials: "include",
  });
  return parseJson(res);
}

/** What a patron lets the library keep about what its recommendations led to. */
export interface EngagementConsent {
  /** Record visits from messages and shelves, and what followed. */
  visits: boolean;
  /** Let those visits count a little toward their suggestions. */
  taste: boolean;
  /** Carry the open image in email to them. */
  opens: boolean;
}

/** {@link EngagementConsent} with what the library offers at all. */
export interface MyEngagement extends EngagementConsent {
  /** Whether the library records visits. */
  visits_offered: boolean;
  /** Whether the library estimates opens. */
  opens_offered: boolean;
}

/** The library's switches for recording visits and estimating opens. */
export interface EngagementSettings {
  /** Record visits, for the patrons who allow it. */
  visits: boolean;
  /** Estimate opens, for the patrons who allow it. */
  opens: boolean;
}

/** One campaign run of the engagement report. */
export interface EngagementRun {
  /** The campaign. */
  campaign: string;
  /** The run: an ISO week such as `2026-w52`. */
  run: string;
  /** Where it was shown. */
  surface: "email" | "discover";
  /** When it first counted anything (RFC 3339). */
  first_at: string;
  /** Patrons who allow visits and were shown something. */
  patrons: number;
  /** Places shown to them, or null for a run with too few patrons. */
  shown: number | null;
  /** What visits came to, or null for a run with too few patrons. */
  visits: {
    /** Confirmed visits. */
    visits: number;
    /** Books wished for after a visit. */
    wishes: number;
    /** Books that came in after a visit. */
    acquisitions: number;
    /** Books started after a visit. */
    starts: number;
    /** Books finished after a visit. */
    finishes: number;
  } | null;
  /** The open estimate, or null when there is none to show. */
  opens: {
    /** Messages sent with the image. */
    messages: number;
    /** Of those, how many had it loaded. */
    estimated: number;
  } | null;
}

/**
 * Sends `body` as JSON.
 *
 * @param method - The request's method.
 * @param url - The route.
 * @param body - What to send.
 * @returns The library's answer.
 */
function sendJson(method: "POST" | "PUT", url: string, body: unknown): Promise<Response> {
  return fetch(url, {
    method,
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
}

/**
 * Reads what the signed-in patron allows.
 *
 * @returns Their choices.
 */
export async function getMyEngagement(): Promise<MyEngagement> {
  return parseJson(await fetch("/api/me/engagement", { credentials: "include" }));
}

/**
 * Saves what the signed-in patron allows.
 *
 * @param consent - The whole choice. Turning visits off deletes what was
 *   recorded about them.
 * @returns The choices as saved.
 */
export async function putMyEngagement(consent: EngagementConsent): Promise<MyEngagement> {
  return parseJson(await sendJson("PUT", "/api/me/engagement", consent));
}

/**
 * Reports that the signed-in patron is using a page they opened from a
 * message. The library does not say whether it was recorded.
 *
 * @param visit - What the link said about itself, and the page's path.
 */
export async function reportVisit(visit: {
  /** `utm_campaign`. */
  campaign: string;
  /** `utm_id`. */
  run: string;
  /** `utm_content`. */
  placement: string;
  /** The page's path. */
  path: string;
}): Promise<void> {
  await sendJson("POST", "/api/me/engagement/visits", visit);
}

/**
 * Reports that the signed-in patron opened a book from a Discover shelf.
 *
 * @param shelf - The shelf's id.
 * @param workId - The book's work.
 */
export async function reportShelfVisit(shelf: string, workId: string): Promise<void> {
  await sendJson("POST", "/api/me/engagement/shelf-visits", { shelf, work_id: workId });
}

/**
 * Reads the library's switches.
 *
 * @returns The switches.
 */
export async function getEngagementSettings(): Promise<EngagementSettings> {
  return parseJson(await fetch("/api/engagement/settings", { credentials: "include" }));
}

/**
 * Saves the library's switches.
 *
 * @param settings - Both switches.
 */
export async function putEngagementSettings(settings: EngagementSettings): Promise<void> {
  const res = await sendJson("PUT", "/api/engagement/settings", settings);
  if (!res.ok) await parseJson(res);
}

/**
 * Reads the totals of the newest campaign runs.
 *
 * @returns The runs, newest first, and how many patrons a run needs before
 *   its visits are shown.
 */
export async function getEngagementReport(): Promise<{
  /** Fewest patrons a run needs. */
  min_patrons: number;
  /** The runs. */
  runs: EngagementRun[];
}> {
  return parseJson(await fetch("/api/engagement/report", { credentials: "include" }));
}
