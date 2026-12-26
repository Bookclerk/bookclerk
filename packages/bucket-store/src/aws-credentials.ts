/**
 * Where an AWS guest's access key comes from: the AWS default credential
 * chain, run inside the isolate over what the host hands it. The S3
 * destination and the CloudWatch observability destination share it.
 *
 * The sources, in order (the first that answers wins, as in the AWS SDKs):
 *
 * 1. The destination's own `access_key_id` / `secret_access_key` /
 *    `session_token` secrets.
 * 2. `HOST_ENV` `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY` /
 *    `AWS_SESSION_TOKEN` (the host reads them from
 *    `BOOKCLERK_PLUGIN_<ID>__<NAME>`, never from the bare AWS names).
 * 3. The profile `HOST_ENV.AWS_PROFILE` names (else `default`) in
 *    `HOST_FILES` `~/.aws/credentials` and `~/.aws/config`. A profile that
 *    `AWS_PROFILE` names must exist.
 * 4. The ECS container credentials endpoint, when
 *    `AWS_CONTAINER_CREDENTIALS_RELATIVE_URI` (or a `..._FULL_URI` on the
 *    endpoint's link-local address) is set.
 * 5. The EC2 instance metadata service (IMDSv2), unless
 *    `AWS_EC2_METADATA_DISABLED` is `true`.
 *
 * Temporary credentials (from the session token's source, ECS or IMDS) are
 * kept until five minutes before they expire and then fetched again. The
 * host re-reads `HOST_ENV` and `HOST_FILES` on every open, so rotated keys
 * reach a new chain without a restart.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

import { readReply } from "./body.ts";
import {
  AwsConfigError,
  MAX_INSTANCE_REPLY_BYTES,
  checkedKey,
  isProfileName,
  parseIni,
  parseInstanceCredentials,
  parseRoleList,
  resolveProfile,
  type AwsKey,
  type IniFile,
} from "./aws-config.ts";
import type { S3Credentials } from "./sigv4.ts";
import type { Fetcher } from "./store.ts";

/** The EC2 instance metadata service. */
export const IMDS_ORIGIN = "http://169.254.169.254";
/** The ECS container credentials endpoint. */
export const ECS_ORIGIN = "http://169.254.170.2";
/** How long before expiry temporary credentials are fetched again. */
export const REFRESH_BEFORE_MS = 5 * 60 * 1000;
/** How long one metadata call may take. */
const METADATA_DEADLINE_MS = 2_000;
/** The IMDSv2 session token's lifetime, in seconds. */
const IMDS_TOKEN_TTL_SECONDS = 21_600;
/** The shared credentials file's `HOST_FILES` key. */
export const CREDENTIALS_FILE = "~/.aws/credentials";
/** The shared config file's `HOST_FILES` key. */
export const CONFIG_FILE = "~/.aws/config";

/** What the chain reads. */
export interface ChainInputs {
  /** The destination's own secrets. */
  secrets: Readonly<Record<string, string>>;
  /** The approved host variables. */
  hostEnv: Readonly<Record<string, string | undefined>>;
  /** The approved host files. */
  hostFiles: Readonly<Record<string, string>>;
  /** Sends metadata requests (the isolate's `fetch`, or a test double). */
  fetch: Fetcher;
  /** The clock expiry is judged by; `Date.now` when absent. */
  now?: () => number;
  /**
   * What every error message starts with, naming the plugin (for example
   * `s3 destination`), so the operator sees which plugin's credentials
   * failed.
   */
  label: string;
}

/**
 * Prefixes a plugin error's message with the chain's label.
 *
 * @param label - {@link ChainInputs.label}.
 * @param err - What was thrown.
 * @returns The labelled error, or `err` itself when it is not a plugin
 *   error.
 */
function labelled(label: string, err: unknown): unknown {
  return err instanceof PluginError
    ? PluginError.fromWire(err.wireCode, `${label}: ${err.message}`, err.detailsText)
    : err;
}

/** Builds the error the destination reports for missing or broken credentials. */
const invalid = (message: string): PluginError => PluginError.fromWire("invalid_params", message);

/**
 * A setting's text, trimmed, when it is set and not empty.
 *
 * @param value - The raw value.
 * @returns The text, or `undefined`.
 */
function text(value: string | undefined): string | undefined {
  const trimmed = value?.trim();
  return trimmed === undefined || trimmed === "" ? undefined : trimmed;
}

/**
 * The key from an id, secret and token, as a destination error when broken.
 *
 * @param source - Where they came from, for the error.
 * @param id - The access key id.
 * @param secret - The secret access key.
 * @param token - The session token.
 * @returns The key.
 * @throws {PluginError} `invalid_params` when they are broken.
 */
function keyFrom(source: string, id: string, secret: string, token: string | undefined): AwsKey {
  try {
    return checkedKey(id, secret, token);
  } catch (err) {
    if (err instanceof AwsConfigError) throw invalid(`${source}: ${err.message}`);
    throw err;
  }
}

/**
 * Parses one approved host file, as a destination error when broken.
 *
 * @param files - The approved host files.
 * @param name - The `HOST_FILES` key.
 * @returns The file, or `null` when it was not handed over.
 * @throws {PluginError} `invalid_params` for a file that does not parse.
 */
function iniFile(files: Readonly<Record<string, string>>, name: string): IniFile | null {
  const contents = files[name];
  if (contents === undefined) return null;
  try {
    return parseIni(contents);
  } catch (err) {
    if (err instanceof AwsConfigError) throw invalid(`${name}: ${err.message}`);
    throw err;
  }
}

/**
 * Fetches with a deadline, as `unavailable` when no reply comes.
 *
 * @param fetcher - Sends the request.
 * @param url - Where to.
 * @param init - The request.
 * @param what - The source, for errors.
 * @returns The reply.
 */
async function call(
  fetcher: Fetcher,
  url: string,
  init: RequestInit,
  what: string,
): Promise<Response> {
  const signal = AbortSignal.timeout(METADATA_DEADLINE_MS);
  try {
    return await fetcher(url, { ...init, signal, redirect: "manual" });
  } catch (err) {
    throw PluginError.fromWire(
      "unavailable",
      `${what}: ${signal.aborted ? "no reply before the deadline" : String(err)}`,
    );
  }
}

/**
 * Reads a metadata reply's body, as `unavailable` for a failed status or
 * a body that stalls, passes the deadline or breaks off: the endpoint may
 * answer the next time.
 *
 * @param reply - The reply.
 * @param what - The source, for errors.
 * @returns The body.
 */
async function body(reply: Response, what: string): Promise<Uint8Array> {
  let bytes: Uint8Array;
  try {
    bytes = await readReply(reply, MAX_INSTANCE_REPLY_BYTES);
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    throw PluginError.fromWire("unavailable", `${what}: the reply broke off (${reason})`);
  }
  if (!reply.ok) {
    throw PluginError.fromWire("unavailable", `${what}: HTTP ${reply.status}`);
  }
  return bytes;
}

/**
 * Reads instance credentials JSON, as `unavailable` when it is broken.
 *
 * @param bytes - The reply body.
 * @param what - The source, for errors.
 * @returns The temporary key.
 */
function instanceKey(bytes: Uint8Array, what: string): AwsKey {
  try {
    return parseInstanceCredentials(bytes);
  } catch (err) {
    // The reader fails only with an `AwsConfigError` (its fuzz target checks).
    throw PluginError.fromWire(
      "unavailable",
      `${what}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
}

/** Fetches a key from one source each time the cached one runs out. */
type Fetch = () => Promise<AwsKey>;

/**
 * The URL of the ECS credentials endpoint the host variables name, or
 * `null` when they name none.
 *
 * @param env - The approved host variables.
 * @returns The URL.
 * @throws {PluginError} `invalid_params` for a full URI off the endpoint's
 *   address or a relative URI that is not a path.
 */
export function containerCredentialsUrl(
  env: Readonly<Record<string, string | undefined>>,
): string | null {
  const relative = text(env["AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"]);
  if (relative !== undefined) {
    if (!relative.startsWith("/") || relative.startsWith("//") || /[\s#]/.test(relative)) {
      throw invalid("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI must be a path");
    }
    return `${ECS_ORIGIN}${relative}`;
  }
  const full = text(env["AWS_CONTAINER_CREDENTIALS_FULL_URI"]);
  if (full === undefined) return null;
  let url: URL;
  try {
    url = new URL(full);
  } catch {
    throw invalid("AWS_CONTAINER_CREDENTIALS_FULL_URI is not a URL");
  }
  // Only the endpoint the network grant covers.
  if (url.origin !== ECS_ORIGIN || url.username !== "" || url.password !== "") {
    throw invalid(`AWS_CONTAINER_CREDENTIALS_FULL_URI must be on ${ECS_ORIGIN}`);
  }
  return url.toString();
}

/**
 * Picks the source of the chain that answers first (without network for
 * every source but the last two).
 *
 * @param inputs - What the chain reads.
 * @returns How to fetch the key: a fixed key, or a fetch from a metadata
 *   endpoint whose key carries its expiry.
 * @throws {PluginError} `invalid_params` for a broken or unsupported
 *   source, or none at all.
 */
function pick(inputs: ChainInputs): Fetch {
  const { secrets, hostEnv, hostFiles } = inputs;
  const ownId = text(secrets["access_key_id"]);
  const ownSecret = text(secrets["secret_access_key"]);
  if (ownId !== undefined || ownSecret !== undefined) {
    if (ownId === undefined || ownSecret === undefined) {
      throw invalid("set both the access key id and the secret access key, or neither");
    }
    const key = keyFrom("access key", ownId, ownSecret, text(secrets["session_token"]));
    return () => Promise.resolve(key);
  }
  const envId = text(hostEnv["AWS_ACCESS_KEY_ID"]);
  const envSecret = text(hostEnv["AWS_SECRET_ACCESS_KEY"]);
  if (envId !== undefined && envSecret !== undefined) {
    const key = keyFrom("AWS_ACCESS_KEY_ID", envId, envSecret, text(hostEnv["AWS_SESSION_TOKEN"]));
    return () => Promise.resolve(key);
  }
  const named = text(hostEnv["AWS_PROFILE"]);
  if (named !== undefined && !isProfileName(named))
    throw invalid("AWS_PROFILE is not a profile name");
  const profile = named ?? "default";
  const credentials = iniFile(hostFiles, CREDENTIALS_FILE);
  const config = iniFile(hostFiles, CONFIG_FILE);
  let answer;
  try {
    answer = resolveProfile(credentials, config, profile);
  } catch (err) {
    if (err instanceof AwsConfigError) throw invalid(`profile ${profile}: ${err.message}`);
    throw err;
  }
  switch (answer.kind) {
    case "key": {
      const key = answer.key;
      return () => Promise.resolve(key);
    }
    case "unsupported":
      throw invalid(`profile ${profile} uses ${answer.what}, which this destination cannot run`);
    case "missing":
      if (named !== undefined) {
        throw invalid(`AWS_PROFILE names ${profile}, which no approved ~/.aws file has`);
      }
      break;
    case "noKey":
      // A region-only profile: an instance or container role still answers,
      // as it does for the AWS SDKs.
      if (named !== undefined) {
        throw invalid(`profile ${profile} has no access key, role or other credentials`);
      }
      break;
  }
  const container = containerCredentialsUrl(hostEnv);
  if (container !== null) {
    const token = text(hostEnv["AWS_CONTAINER_AUTHORIZATION_TOKEN"]);
    if (token !== undefined && !/^[\x20-\x7e]{1,4096}$/.test(token)) {
      throw invalid("AWS_CONTAINER_AUTHORIZATION_TOKEN is not a header value");
    }
    return async () => {
      const headers: Record<string, string> = {};
      if (token !== undefined) headers["authorization"] = token;
      const reply = await call(inputs.fetch, container, { headers }, "container credentials");
      return instanceKey(await body(reply, "container credentials"), "container credentials");
    };
  }
  if (text(hostEnv["AWS_EC2_METADATA_DISABLED"])?.toLowerCase() === "true") {
    throw invalid(
      "no AWS credentials: set an access key, or approve the AWS variables or ~/.aws files the host shares",
    );
  }
  return () => imdsKey(inputs.fetch);
}

/**
 * Fetches the instance role's temporary key from IMDSv2.
 *
 * @param fetcher - Sends the requests.
 * @returns The key.
 */
async function imdsKey(fetcher: Fetcher): Promise<AwsKey> {
  const what = "instance metadata";
  let tokenReply: Response;
  try {
    tokenReply = await call(
      fetcher,
      `${IMDS_ORIGIN}/latest/api/token`,
      {
        method: "PUT",
        headers: { "x-aws-ec2-metadata-token-ttl-seconds": String(IMDS_TOKEN_TTL_SECONDS) },
      },
      what,
    );
  } catch (err) {
    // `call` fails only with a `PluginError`.
    throw invalid(
      `no AWS credentials: set an access key, approve the AWS variables or ~/.aws files the host shares, or run on an instance with a role (${err instanceof Error ? err.message : String(err)})`,
    );
  }
  const token = new TextDecoder().decode(await body(tokenReply, what)).trim();
  if (!/^[\x21-\x7e]{1,4096}$/.test(token)) {
    throw PluginError.fromWire("unavailable", `${what}: unusable session token`);
  }
  const headers = { "x-aws-ec2-metadata-token": token };
  const base = `${IMDS_ORIGIN}/latest/meta-data/iam/security-credentials/`;
  const listed = await call(fetcher, base, { headers }, what);
  if (listed.status === 404) {
    await listed.body?.cancel();
    throw invalid("no AWS credentials: the instance has no IAM role");
  }
  let role: string;
  try {
    role = parseRoleList(new TextDecoder().decode(await body(listed, what)));
  } catch (err) {
    if (err instanceof AwsConfigError) throw invalid(`${what}: ${err.message}`);
    throw err;
  }
  const reply = await call(fetcher, `${base}${encodeURIComponent(role)}`, { headers }, what);
  return instanceKey(await body(reply, what), what);
}

/**
 * The chain as the store's credential source.
 *
 * The source is picked now, so a broken or missing setting is reported
 * when the destination is built; a metadata source is only asked on the
 * first request.
 *
 * @param inputs - What the chain reads.
 * @returns The source: it hands out the cached key, and fetches a new one
 *   when none is cached or the cached one expires within
 *   {@link REFRESH_BEFORE_MS}. Concurrent callers share one fetch.
 * @throws {PluginError} `invalid_params` for a broken, unsupported or
 *   missing source.
 */
export function credentialChain(inputs: ChainInputs): () => Promise<S3Credentials> {
  let pickedKey: Fetch;
  try {
    pickedKey = pick(inputs);
  } catch (err) {
    throw labelled(inputs.label, err);
  }
  const fetchKey = (): Promise<AwsKey> =>
    pickedKey().catch((err: unknown) => {
      throw labelled(inputs.label, err);
    });
  const now = inputs.now ?? Date.now;
  let cached: AwsKey | null = null;
  let pending: Promise<AwsKey> | null = null;
  return async () => {
    const fresh =
      cached !== null &&
      (cached.expiresAtMs === undefined || cached.expiresAtMs - REFRESH_BEFORE_MS > now());
    if (!fresh) {
      pending ??= fetchKey().finally(() => {
        pending = null;
      });
      cached = await pending;
    }
    const key = cached as AwsKey;
    const out: S3Credentials = {
      accessKeyId: key.accessKeyId,
      secretAccessKey: key.secretAccessKey,
    };
    if (key.sessionToken !== undefined) out.sessionToken = key.sessionToken;
    return out;
  };
}
