/**
 * The guided setup: with a pasted Cloudflare API token it creates (or
 * reuses) the bucket and mints an account token scoped to that bucket
 * alone, whose S3 credentials the destination keeps (the token id is the
 * access key id; the SHA-256 of its value is the secret). The pasted token
 * is not stored. A later setup deletes the token the earlier one minted.
 */

import {
  PluginError,
  provisioned,
  type DeprovisionRequest,
  type ProvisionGrant,
  type Provisioned,
  type ProvisionRequest,
} from "@bookclerk/plugin-sdk/workerd";

import { readReply } from "@bookclerk/bucket-store/body";
import {
  ApiReplyError,
  BUCKET_ITEM_WRITE,
  MAX_API_REPLY_BYTES,
  bucketNameProblem,
  bucketResource,
  findPermissionGroup,
  isHexId,
  parseAccounts,
  parseBucketCreated,
  parseDone,
  parseMintedToken,
  tokenRequest,
} from "./cloudflare-api.ts";
import { sha256Hex } from "@bookclerk/bucket-store/hash";
import { API_BASE } from "./queue.ts";
import type { Fetcher } from "@bookclerk/bucket-store/store";

/** How long a call may wait for its reply. */
const DEADLINE_MS = 30_000;

/** The jurisdictions a bucket may be created in. */
export const JURISDICTIONS = ["default", "eu", "fedramp"] as const;
/** One jurisdiction. */
export type Jurisdiction = (typeof JURISDICTIONS)[number];

/**
 * Reads the jurisdiction setting.
 *
 * @param value - The setting (unset means `default`).
 * @returns The jurisdiction, or `null` for any other value.
 */
export function parseJurisdiction(value: unknown): Jurisdiction | null {
  if (value === undefined || value === null || value === "") return "default";
  return JURISDICTIONS.find((j) => j === value) ?? null;
}

/**
 * The S3 endpoint of a bucket in `jurisdiction`.
 *
 * @param account - The account id, lower case.
 * @param jurisdiction - The jurisdiction.
 * @returns The endpoint origin.
 */
export function endpointFor(account: string, jurisdiction: Jurisdiction): string {
  switch (jurisdiction) {
    case "default":
      return `https://${account}.r2.cloudflarestorage.com`;
    case "eu":
      return `https://${account}.eu.r2.cloudflarestorage.com`;
    case "fedramp":
      return `https://${account}.fedramp.r2.cloudflarestorage.com`;
  }
}

/**
 * The pasted token a grant carries.
 *
 * @param grant - The grant.
 * @returns The token, or `null` when there is none.
 */
export function grantToken(grant: ProvisionGrant): string | null {
  if (grant.kind === "none") return null;
  const token = (grant.token ?? "").trim();
  return token === "" ? null : token;
}

/**
 * The plugin error for a failed call.
 *
 * @param step - What the setup was doing.
 * @param status - The HTTP status.
 * @param err - What the reply came to.
 * @returns The error.
 */
function refusal(step: string, status: number, err: ApiReplyError): PluginError {
  const code =
    status === 401
      ? "unauthorized"
      : status === 403
        ? "forbidden"
        : status === 429
          ? "rate_limited"
          : status >= 400 && status <= 499
            ? "invalid_params"
            : "unavailable";
  return PluginError.fromWire(code, `could not ${step}: ${err.message}`);
}

/** What the setup reads from the instance as stored so far. */
export interface SetupState {
  /** The instance settings. */
  config: Record<string, unknown>;
  /** The instance secrets. */
  secrets: Record<string, string>;
}

/** The guided setup for one instance. */
export class R2Provisioning {
  /** The API base. */
  readonly #apiBase: string;
  /** Sends requests. */
  readonly #fetch: Fetcher;
  /** The instance as stored so far. */
  readonly #state: SetupState;

  /**
   * A setup.
   *
   * @param state - The instance's settings and secrets so far.
   * @param fetcher - How requests are sent.
   * @param apiBase - The API base; {@link API_BASE} when absent.
   */
  constructor(state: SetupState, fetcher: Fetcher, apiBase = API_BASE) {
    this.#apiBase = apiBase.replace(/\/+$/, "");
    this.#fetch = fetcher;
    this.#state = state;
  }

  /**
   * The id of the token an earlier setup minted, when one is recorded.
   *
   * @returns The id, lower case, or `null`.
   */
  #previousToken(): string | null {
    const id = (this.#state.secrets["access_key_id"] ?? "").trim().toLowerCase();
    return isHexId(id) ? id : null;
  }

  /**
   * The jurisdiction setting.
   *
   * @returns It.
   * @throws {PluginError} `invalid_params` for an unknown one.
   */
  #jurisdiction(): Jurisdiction {
    const jurisdiction = parseJurisdiction(this.#state.config["jurisdiction"]);
    if (jurisdiction === null) {
      throw PluginError.fromWire("invalid_params", "r2 setup: unknown jurisdiction");
    }
    return jurisdiction;
  }

  /**
   * Calls the API.
   *
   * @param token - The bearer token.
   * @param method - HTTP method.
   * @param path - Path under the API base.
   * @param init - Extra headers and a JSON body.
   * @returns The status and the bounded body.
   */
  async #call(
    token: string,
    method: string,
    path: string,
    init: { headers?: Record<string, string>; body?: unknown } = {},
  ): Promise<{ status: number; bytes: Uint8Array }> {
    const abort = new AbortController();
    const timer = setTimeout(() => {
      abort.abort();
    }, DEADLINE_MS);
    const headers: Record<string, string> = { authorization: `Bearer ${token}`, ...init.headers };
    const request: RequestInit = { method, headers, signal: abort.signal, redirect: "manual" };
    if (init.body !== undefined) {
      headers["content-type"] = "application/json";
      request.body = JSON.stringify(init.body);
    }
    try {
      const reply = await this.#fetch(`${this.#apiBase}${path}`, request);
      return { status: reply.status, bytes: await readReply(reply, MAX_API_REPLY_BYTES) };
    } catch (err) {
      if (err instanceof PluginError) throw err;
      throw PluginError.fromWire(
        "unavailable",
        `the Cloudflare API: ${abort.signal.aborted ? "no reply before the deadline" : String(err)}`,
      );
    } finally {
      clearTimeout(timer);
    }
  }

  /**
   * The account the setup works in: the setting, else the only account
   * the token reaches.
   *
   * @param token - The pasted token.
   * @returns The account id, lower case.
   */
  async #account(token: string): Promise<string> {
    const given = String(this.#state.config["account_id"] ?? "").trim();
    if (given !== "") {
      if (!isHexId(given)) {
        throw PluginError.fromWire("invalid_params", "Cloudflare account id must be 32 hex digits");
      }
      return given.toLowerCase();
    }
    const { status, bytes } = await this.#call(token, "GET", "/accounts");
    let accounts: ReturnType<typeof parseAccounts>;
    try {
      accounts = parseAccounts(bytes);
    } catch (err) {
      if (err instanceof ApiReplyError) throw refusal("list accounts", status, err);
      throw err;
    }
    if (accounts.length === 1) return (accounts[0] as { id: string }).id;
    throw PluginError.fromWire(
      "invalid_params",
      accounts.length === 0
        ? "the token can see no account; enter the account ID"
        : `the token can see ${accounts.length} accounts; enter the account ID of the one to use`,
    );
  }

  /**
   * Creates (or reuses) the bucket and mints its token.
   *
   * @param request - The grant.
   * @returns The settings and S3 credentials to store, and a summary.
   */
  async provision(request: ProvisionRequest): Promise<Provisioned> {
    const token = grantToken(request.grant);
    if (token === null) {
      throw PluginError.fromWire("invalid_params", "the guided setup needs a Cloudflare API token");
    }
    const bucket = String(this.#state.config["bucket"] ?? "").trim();
    if (bucket === "") throw PluginError.fromWire("invalid_params", "choose a bucket name");
    const problem = bucketNameProblem(bucket);
    if (problem !== null) throw PluginError.fromWire("invalid_params", problem);
    const jurisdiction = this.#jurisdiction();
    const account = await this.#account(token);
    const base = `/accounts/${account}`;
    const summary: string[] = [];
    const step = <T>(name: string, status: number, read: () => T): T => {
      try {
        return read();
      } catch (err) {
        if (err instanceof ApiReplyError) throw refusal(name, status, err);
        throw err;
      }
    };

    const created = await this.#call(token, "POST", `${base}/r2/buckets`, {
      body: { name: bucket },
      ...(jurisdiction === "default" ? {} : { headers: { "cf-r2-jurisdiction": jurisdiction } }),
    });
    const outcome = step("create the bucket", created.status, () =>
      parseBucketCreated(created.bytes),
    );
    summary.push(
      outcome === "created" ? `Created bucket ${bucket}` : `Using your existing bucket ${bucket}`,
    );

    const groups = await this.#call(
      token,
      "GET",
      `${base}/tokens/permission_groups?name=${encodeURIComponent(BUCKET_ITEM_WRITE)}`,
    );
    const group = step("read the token permissions", groups.status, () =>
      findPermissionGroup(groups.bytes, BUCKET_ITEM_WRITE),
    );
    if (group === null) {
      throw PluginError.fromWire(
        "forbidden",
        `the token cannot grant "${BUCKET_ITEM_WRITE}"; give it Account API Tokens Edit`,
      );
    }

    const mintedReply = await this.#call(token, "POST", `${base}/tokens`, {
      body: tokenRequest(
        `Bookclerk ${bucket}`,
        group,
        bucketResource(account, jurisdiction, bucket),
      ),
    });
    const minted = step("create the bucket's token", mintedReply.status, () =>
      parseMintedToken(mintedReply.bytes),
    );
    summary.push(`Created an API token that can read and write only ${bucket}`);

    const previous = this.#previousToken();
    if (previous !== null && previous !== minted.id) {
      const deleted = await this.#call(token, "DELETE", `${base}/tokens/${previous}`);
      try {
        parseDone(deleted.bytes);
        summary.push("Deleted the token an earlier setup created");
      } catch (err) {
        if (!(err instanceof ApiReplyError)) throw err;
        // Already gone: nothing to delete.
        if (deleted.status !== 404) {
          summary.push(
            `Could not delete the earlier token ${previous}; delete it in the Cloudflare dashboard`,
          );
        }
      }
    }

    return provisioned({
      settings: { account_id: account, bucket, jurisdiction },
      secrets: { access_key_id: minted.id, secret_access_key: await sha256Hex(minted.value) },
      summary,
    });
  }

  /**
   * Deletes the token the setup minted. Nothing recorded is nothing to do.
   *
   * @param request - The grant.
   * @returns Resolves once the token is gone.
   */
  async deprovision(request: DeprovisionRequest): Promise<void> {
    const previous = this.#previousToken();
    if (previous === null) return;
    const token = grantToken(request.grant);
    if (token === null) {
      throw PluginError.fromWire(
        "unauthorized",
        "deleting the bucket's token needs a Cloudflare API token with Account API Tokens Edit",
      );
    }
    const account = String(this.#state.config["account_id"] ?? "").trim();
    if (account === "") throw PluginError.fromWire("invalid_params", "the account ID is not set");
    if (!isHexId(account)) {
      throw PluginError.fromWire("invalid_params", "Cloudflare account id must be 32 hex digits");
    }
    const { status, bytes } = await this.#call(
      token,
      "DELETE",
      `/accounts/${account.toLowerCase()}/tokens/${previous}`,
    );
    try {
      parseDone(bytes);
    } catch (err) {
      if (!(err instanceof ApiReplyError)) throw err;
      if (status === 404) return;
      throw refusal("delete the bucket's token", status, err);
    }
  }
}
