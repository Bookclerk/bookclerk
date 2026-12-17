/**
 * Hardcover metadata provider (workerd guest).
 *
 * Exports the `metadata` and `storefront` entrypoints `plugin.toml`
 * declares. The storefront side only links a Hardcover account through the
 * sign-in relay (`link.ts`) and keeps its sign-in fresh; lookups then run
 * as the account the instance's `lookup_account` setting names, whose
 * sealed sign-in the host hands over on each call. The work happens in
 * `client.ts`, `hardcover.ts` and `link.ts`; this module adapts their typed
 * failures to `PluginError`.
 */

import {
  BookclerkEntrypoint,
  MetadataEntrypoint,
  PluginError,
  StorefrontEntrypoint,
  type AccountCredential,
  type CatalogHit,
  type HealthOk,
  type LoginCompleteParams,
  type LoginParams,
  type LoginResult,
  type LoginStartResult,
  type MetadataEditions,
  type MetadataEditionsParams,
  type MetadataLookupParams,
  type MetadataRecord,
  type MetadataSearchParams,
  type PluginDescribe,
  type PersonalFields,
  type PersonalStateEntry,
  type ReadPersonalStateParams,
  type ReadPersonalStateResult,
  type RefreshCredentialsParams,
  type RefreshCredentialsResult,
  type WritePersonalStateParams,
  type WritePersonalStateResult,
  type ScanPage,
  type ScanParams,
  type SearchCatalogParams,
  type SignInRequest,
  type SignInResponse,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import {
  editions,
  lookup,
  readPersonal,
  search,
  writePersonal,
  type ClientOptions,
} from "./client.ts";
import { NOT_LINKED, ProviderFailure } from "./hardcover.ts";
import { complete, refresh, request, start, type LinkOptions } from "./link.ts";
import { decodeCredentials, encodeCredentials } from "./signin.ts";
import { VERSION } from "./version.ts";

/** How the link reaches the network from the isolate. */
const LINK: LinkOptions = {
  fetch: (url, init) => fetch(url, init),
  version: VERSION,
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now: () => Date.now(),
};

/**
 * The access token a call's credential carries.
 *
 * @param credential - The lookup account's sealed sign-in, from the host.
 * @returns The token, or `undefined` when no account is linked.
 */
export function accessToken(credential: AccountCredential | undefined): string | undefined {
  if (credential === undefined || credential.accountId === "") return undefined;
  return decodeCredentials(credential.credentials)?.accessToken;
}

/**
 * Runs `call`, turning a `ProviderFailure` into a `PluginError` with its code.
 *
 * @param call - The provider work.
 * @returns What `call` returns.
 * @throws {PluginError} When `call` fails.
 */
async function guarded<T>(call: () => Promise<T>): Promise<T> {
  try {
    return await call();
  } catch (err) {
    if (err instanceof ProviderFailure) {
      const details =
        err.retryAfterMs === undefined ? "" : JSON.stringify({ retryAfterMs: err.retryAfterMs });
      throw PluginError.fromWire(err.code, err.message, details);
    }
    throw err;
  }
}

/**
 * Hardcover's logo for Accounts and Settings; the host downloads it and
 * serves its own copy, so the browser never loads it from Google.
 */
export const LOGO_URL = "https://www.google.com/s2/favicons?domain=hardcover.app&sz=128";

/**
 * The parts of a patron's own state Hardcover keeps and the plugin syncs:
 * shelf, half-star rating, review and reading dates. Hardcover has no
 * listening position, narration or story ratings, or finished flag apart
 * from the `read` shelf.
 */
export const PERSONAL_FIELDS: PersonalFields = {
  position: false,
  finished: false,
  ratings: true,
  review: true,
  readingStatus: true,
  readingDates: true,
};

/**
 * An entry with only the asked fields filled; the rest read as not
 * reported.
 *
 * @param entry - The full entry.
 * @param fields - The fields the host asked for.
 * @returns The trimmed entry.
 */
export function onlyFields(entry: PersonalStateEntry, fields: PersonalFields): PersonalStateEntry {
  const out: PersonalStateEntry = {
    productId: entry.productId,
    finished: "unknown",
    readingStatus: fields.readingStatus ? entry.readingStatus : "unknown",
  };
  if (entry.storeRef !== undefined) out.storeRef = entry.storeRef;
  if (fields.readingStatus && entry.readingStatusChangedAtUnixMs !== undefined) {
    out.readingStatusChangedAtUnixMs = entry.readingStatusChangedAtUnixMs;
  }
  if (fields.ratings) {
    if (entry.ratingSteps !== undefined) out.ratingSteps = entry.ratingSteps;
    if (entry.ratingsChangedAtUnixMs !== undefined) {
      out.ratingsChangedAtUnixMs = entry.ratingsChangedAtUnixMs;
    }
  }
  if (fields.review) {
    if (entry.reviewText !== undefined) out.reviewText = entry.reviewText;
    if (entry.reviewChangedAtUnixMs !== undefined) {
      out.reviewChangedAtUnixMs = entry.reviewChangedAtUnixMs;
    }
  }
  if (fields.readingDates) {
    if (entry.startedOn !== undefined) out.startedOn = entry.startedOn;
    if (entry.finishedOn !== undefined) out.finishedOn = entry.finishedOn;
    if (entry.readingDatesChangedAtUnixMs !== undefined) {
      out.readingDatesChangedAtUnixMs = entry.readingDatesChangedAtUnixMs;
    }
  }
  return out;
}

/** `metadata` entrypoint: lookups, title searches and edition placement against Hardcover. */
export class Metadata extends MetadataEntrypoint<Env> {
  /**
   * How one call reaches Hardcover.
   *
   * @param credential - The lookup account's sign-in, from the host.
   * @returns Client options for the call.
   */
  private options(credential: AccountCredential | undefined): ClientOptions {
    return {
      fetch: (url, init) => fetch(url, init),
      version: VERSION,
      accessToken: accessToken(credential),
    };
  }

  /**
   * Reports ready without a request, so a probe never spends the account's
   * rate budget. The host hands the linked account over on each lookup, so
   * a lookup without one fails as unauthorized and says how to link one.
   *
   * @returns Always ready.
   */
  override health(): Promise<HealthOk> {
    return Promise.resolve({ ok: true, detail: "" });
  }

  /**
   * Records for the editions the given ISBNs and ASINs name.
   *
   * @param params - Identifiers, marketplace (ignored) and result cap.
   * @returns Matching records.
   */
  override lookup(params: MetadataLookupParams): Promise<MetadataRecord[]> {
    return guarded(() => lookup(this.options(params.credential), params));
  }

  /**
   * Records whose title overlaps `params.title`.
   *
   * @param params - Title, author, language (ignored) and result cap.
   * @returns Matching records.
   */
  override search(params: MetadataSearchParams): Promise<MetadataRecord[]> {
    return guarded(() => search(this.options(params.credential), params));
  }

  /**
   * For each asked ISBN or ASIN, its book's editions in the wanted carriers
   * and the ISBNs of the editions whose carrier Hardcover does not record.
   *
   * @param params - Up to 50 identifiers and the wanted carriers.
   * @returns One group per identifier Hardcover could place.
   */
  override editions(params: MetadataEditionsParams): Promise<MetadataEditions> {
    return guarded(() => editions(this.options(params.credential), params));
  }
}

/**
 * `storefront` entrypoint: links Hardcover accounts, keeps their sign-in
 * fresh, and syncs the patron's shelves, ratings, reviews and reading
 * dates. It lists no books; a scan answers an empty, complete pass, after
 * which the host syncs the patron's state.
 */
export class Storefront extends StorefrontEntrypoint<Env> {
  /**
   * How one call reaches Hardcover as the call's account.
   *
   * @param credential - The account's sealed sign-in, from the host.
   * @returns Client options for the call.
   */
  private options(credential: AccountCredential): ClientOptions {
    return {
      fetch: (url, init) => fetch(url, init),
      version: VERSION,
      accessToken: accessToken(credential),
    };
  }

  /**
   * The patron's Hardcover state for the titles the host names by their
   * identifiers: one entry per title Hardcover places, with the book id as
   * its reference, and no shelf for a placed book the patron has not
   * added. A call by product ids alone (no titles) answers nothing.
   *
   * @param params - The account, its sign-in, the titles and the fields.
   * @returns The entries, on one page.
   */
  override readPersonalState(params: ReadPersonalStateParams): Promise<ReadPersonalStateResult> {
    return guarded(async () => {
      const entries =
        params.titles.length === 0
          ? []
          : await readPersonal(this.options(params.credential), params.titles);
      return {
        entries: entries.map((entry) => onlyFields(entry, params.fields)),
        nextCursor: "",
        syncToken: "",
      };
    });
  }

  /**
   * Saves the patron's changes on Hardcover: a shelf change adds, moves or
   * removes the book, a rating or review changes its row, and dates go to
   * the latest read.
   *
   * @param params - The account, its sign-in and the changes.
   * @returns One outcome per change.
   */
  override writePersonalState(params: WritePersonalStateParams): Promise<WritePersonalStateResult> {
    return guarded(async () => {
      const today = new Date().toISOString().slice(0, 10);
      const outcomes = await writePersonal(this.options(params.credential), params.changes, today);
      return { outcomes };
    });
  }

  /**
   * Registers a sign-in with the relay.
   *
   * @param params - The host's sign-in offer.
   * @returns The session and the relay's confirm page.
   */
  override loginStart(params: LoginParams): Promise<LoginStartResult> {
    return guarded(() => start(LINK, { path: params.signIn.path, origin: params.signIn.origin }));
  }

  /**
   * Answers the browser the relay sends back with the code.
   *
   * @param params - One browser request under the sign-in path.
   * @returns A "you can close this tab" page, or 404.
   */
  override loginRequest(params: SignInRequest): Promise<SignInResponse> {
    const answer = request(params.sessionId, params.target);
    return Promise.resolve({
      status: answer.status,
      headers: [
        { name: "content-type", value: "text/html; charset=utf-8" },
        { name: "cache-control", value: "no-store" },
      ],
      body: answer.body,
    });
  }

  /**
   * Waits for the code, trades it for tokens and names the account.
   *
   * @param params - The session `loginStart` returned.
   * @returns The Hardcover account and its sealed sign-in.
   */
  override loginComplete(params: LoginCompleteParams): Promise<LoginResult> {
    return guarded(async () => {
      const { me, credentials } = await complete(LINK, params.sessionId);
      return {
        account: {
          accountId: me.id,
          source: "hardcover",
          marketplace: "",
          ...(me.username === "" ? {} : { label: me.username }),
          // A scan lists no books, but the sync of the patron's shelves
          // runs after it.
          scanEnabled: true,
        },
        credentials: encodeCredentials(credentials),
      };
    });
  }

  /**
   * Renews the sign-in when it expires within the asked window.
   *
   * @param params - The account's sign-in and the window.
   * @returns The renewed sign-in, if any, and when it expires.
   */
  override refreshCredentials(params: RefreshCredentialsParams): Promise<RefreshCredentialsResult> {
    return guarded(async () => {
      const stored = decodeCredentials(params.credentials);
      if (stored === undefined) throw new ProviderFailure("unauthorized", NOT_LINKED);
      const renewed = await refresh(LINK, stored, Number(params.refreshWithinMs));
      const now = renewed ?? stored;
      return {
        ...(renewed === undefined ? {} : { refreshedCredentials: encodeCredentials(renewed) }),
        validUntilUnixMs: now.expiresAtMs,
      };
    });
  }

  /**
   * An empty, complete pass: the account lists no books yet.
   *
   * @param _params - The account and paging fields (unused).
   * @returns No books.
   */
  override scan(_params: ScanParams): Promise<ScanPage> {
    return Promise.resolve({
      books: [],
      removed: [],
      nextCursor: "",
      syncToken: "",
      complete: true,
      storePages: 0,
    });
  }

  /**
   * No store catalog: Hardcover's books come through the `metadata`
   * entrypoint, so a catalog search finds nothing here.
   *
   * @param _params - The search (unused).
   * @returns No hits.
   */
  override searchCatalog(_params: SearchCatalogParams): Promise<CatalogHit[]> {
    return Promise.resolve([]);
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class HardcoverPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin: it links accounts through the browser and syncs a
   * patron's shelves by the identifiers of their titles, rating in half
   * stars.
   *
   * @returns Display name, brand, sign-in mode and personal-state support.
   */
  override async describe(): Promise<PluginDescribe> {
    return {
      displayName: "Hardcover",
      portalAuthMode: "oauth",
      // Hardcover's own colors (its night background and indigo book) and
      // logo, fetched and re-served by the host like every brand icon.
      brand: {
        id: "hardcover",
        name: "Hardcover",
        bg: "#111828",
        fg: "#EEF2FE",
        accent: "#6366F1",
        iconUrl: LOGO_URL,
      },
      catalog: {
        detailByIsbn: false,
        priceByIsbn: false,
        priceByAsin: false,
        detailByProductId: false,
        qualityOffers: false,
        seriesListing: false,
        contributorListing: false,
        relatedListing: false,
        feeds: false,
        personalReads: PERSONAL_FIELDS,
        personalWrites: PERSONAL_FIELDS,
        personalMatch: "identifiers",
        ratingScale: { kind: "halfStars", steps: 0 },
      },
    };
  }
}
