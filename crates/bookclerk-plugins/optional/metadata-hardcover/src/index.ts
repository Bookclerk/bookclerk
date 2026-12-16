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
  type RefreshCredentialsParams,
  type RefreshCredentialsResult,
  type ScanPage,
  type ScanParams,
  type SearchCatalogParams,
  type SignInRequest,
  type SignInResponse,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import { editions, lookup, search, type ClientOptions } from "./client.ts";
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
 * `storefront` entrypoint: links Hardcover accounts and keeps their sign-in
 * fresh. It lists no books yet; a scan answers an empty, complete pass.
 */
export class Storefront extends StorefrontEntrypoint<Env> {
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
          // Nothing to scan yet: the account is for lookups.
          scanEnabled: false,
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
   * Describes the plugin: it links accounts through the browser.
   *
   * @returns Display name and sign-in mode.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Hardcover", portalAuthMode: "oauth" };
  }
}
