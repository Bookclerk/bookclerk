// src/index.ts
import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/cloud-telemetry/src/oauth.ts
var MAX_TOKEN_REPLY_BYTES = 65536;
var MAX_ACCESS_TOKEN_CHARS = 16384;
var MAX_ERROR_TEXT_CHARS = 200;
var MAX_EXPIRES_IN_SECONDS = 86400;
var DEFAULT_EXPIRES_IN_SECONDS = 3600;
var REFRESH_BEFORE_MS = 5 * 60 * 1e3;
var TOKEN_TIMEOUT_MS = 1e4;
var TokenReplyError = class extends Error {
  name = "TokenReplyError";
};
var TokenError = class extends Error {
  name = "TokenError";
  /** Whether a later attempt may succeed. */
  retry;
  /**
   * @param message - What failed, for the operator; never a secret.
   * @param retry - Whether a later attempt may succeed.
   */
  constructor(message, retry) {
    super(message);
    this.retry = retry;
  }
};
var TOKEN_CHARS = /^[\x21-\x7e]+$/;
function parseTokenReply(bytes, nowMs) {
  if (bytes.length > MAX_TOKEN_REPLY_BYTES) throw new TokenReplyError("reply is too large");
  let reply;
  try {
    reply = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    throw new TokenReplyError("reply is not JSON");
  }
  if (typeof reply !== "object" || reply === null || Array.isArray(reply)) {
    throw new TokenReplyError("reply is not a JSON object");
  }
  const fields2 = reply;
  const token = fields2["access_token"];
  if (typeof token !== "string" || token === "") {
    throw new TokenReplyError("reply has no access_token");
  }
  if (token.length > MAX_ACCESS_TOKEN_CHARS || !TOKEN_CHARS.test(token)) {
    throw new TokenReplyError("access_token is not a bearer token");
  }
  const type = fields2["token_type"];
  if (type !== void 0 && (typeof type !== "string" || type.toLowerCase() !== "bearer")) {
    throw new TokenReplyError("token_type is not Bearer");
  }
  return { value: token, expiresAtMs: nowMs + expiresIn(fields2["expires_in"]) * 1e3 };
}
function expiresIn(value) {
  if (value === void 0) return DEFAULT_EXPIRES_IN_SECONDS;
  let seconds;
  if (typeof value === "number") seconds = value;
  else if (typeof value === "string" && /^[0-9]{1,12}$/.test(value)) seconds = Number(value);
  else throw new TokenReplyError("expires_in is not a number");
  if (!Number.isSafeInteger(seconds) || seconds <= 0) {
    throw new TokenReplyError("expires_in is not a positive whole number");
  }
  return Math.min(seconds, MAX_EXPIRES_IN_SECONDS);
}
function tokenErrorText(bytes) {
  if (bytes.length > MAX_TOKEN_REPLY_BYTES) return "";
  let reply;
  try {
    reply = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return "";
  }
  if (typeof reply !== "object" || reply === null || Array.isArray(reply)) return "";
  const fields2 = reply;
  const nested = typeof fields2["error"] === "object" && fields2["error"] !== null ? fields2["error"]["message"] : void 0;
  const parts = [
    typeof fields2["error"] === "string" ? fields2["error"] : nested,
    fields2["error_description"]
  ].filter((part) => typeof part === "string" && part.trim() !== "");
  return clean(parts.join(": "));
}
function clean(text2) {
  const visible = text2.replace(/[^\x20-\x7e]/g, " ").trim();
  return visible.length > MAX_ERROR_TEXT_CHARS ? `${visible.slice(0, MAX_ERROR_TEXT_CHARS - 1)}…` : visible;
}
async function readBounded(response, limit) {
  if (response.body === null) return new Uint8Array();
  const reader = response.body.getReader();
  const chunks = [];
  let length = 0;
  for (; ; ) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > limit) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return out;
}
async function requestToken(fetcher, url, init, what, nowMs = Date.now) {
  let response;
  let bytes;
  try {
    response = await fetcher(url, {
      ...init,
      redirect: "manual",
      signal: AbortSignal.timeout(TOKEN_TIMEOUT_MS)
    });
    bytes = await readBounded(response, MAX_TOKEN_REPLY_BYTES);
  } catch (err) {
    throw new TokenError(
      `${what}: ${err instanceof Error ? clean(err.message) : "network failure"}`,
      true
    );
  }
  const { status } = response;
  if (status >= 200 && status < 300) {
    if (bytes === null) throw new TokenError(`${what}: reply is too large`, false);
    try {
      return parseTokenReply(bytes, nowMs());
    } catch (err) {
      if (err instanceof TokenReplyError) throw new TokenError(`${what}: ${err.message}`, false);
      throw err;
    }
  }
  const detail = bytes === null ? "" : tokenErrorText(bytes);
  const retry = status === 408 || status === 429 || status >= 500;
  throw new TokenError(`${what}: HTTP ${status}${detail === "" ? "" : ` (${detail})`}`, retry);
}
var TokenCache = class {
  /** The cached token. */
  #token = null;
  /** The request in flight, shared by concurrent callers. */
  #pending = null;
  /** When the cached token was fetched. */
  #fetchedAtMs = 0;
  /** Requests a new token. */
  #fetchToken;
  /** The clock. */
  #now;
  /**
   * @param fetchToken - Requests a new token.
   * @param now - The clock.
   */
  constructor(fetchToken, now = Date.now) {
    this.#fetchToken = fetchToken;
    this.#now = now;
  }
  /**
   * A token that is good for a while yet.
   *
   * @returns The token's value.
   * @throws {TokenError} When a new token is needed and cannot be had.
   */
  async get() {
    return (await this.take()).value;
  }
  /**
   * A token that is good for a while yet, and whether it was fetched for
   * this call (or a concurrent one it joined) rather than taken from the
   * cache.
   *
   * @returns The token's value and whether it is fresh.
   * @throws {TokenError} When a new token is needed and cannot be had.
   */
  async take() {
    const token = this.#token;
    if (token !== null) {
      const margin = Math.min(REFRESH_BEFORE_MS, (token.expiresAtMs - this.#fetchedAtMs) / 2);
      if (token.expiresAtMs - margin > this.#now()) return { value: token.value, fresh: false };
    }
    this.#pending ??= (async () => {
      const startedAt = this.#now();
      try {
        const fresh = await this.#fetchToken();
        this.#token = fresh;
        this.#fetchedAtMs = startedAt;
        return fresh;
      } finally {
        this.#pending = null;
      }
    })();
    return { value: (await this.#pending).value, fresh: true };
  }
  /**
   * Forgets the cached token, after a receiver refused it.
   *
   * @param value - The refused token; a newer one cached since is kept.
   *   Omitted, the cached token is dropped whatever it is.
   */
  clear(value) {
    if (value === void 0 || this.#token?.value === value) this.#token = null;
  }
};
function tokenOutcome(err) {
  if (!(err instanceof TokenError)) throw err;
  return err.retry ? { kind: "retry", value: { message: err.message } } : { kind: "failed", value: err.message };
}
function afterTokenRefused(outcome, lease, tokens) {
  if (outcome.kind !== "failed" || !/^HTTP 401\b/.test(outcome.value)) return outcome;
  tokens.clear(lease.value);
  return lease.fresh ? outcome : { kind: "retry", value: { message: `${outcome.value}; signing in again` } };
}
var MAX_CACHED_SOURCES = 8;
function cachedSource(cache, key, make) {
  let value = cache.get(key);
  if (value === void 0) {
    value = make();
  } else {
    cache.delete(key);
  }
  cache.set(key, value);
  while (cache.size > MAX_CACHED_SOURCES) {
    const oldest = cache.keys().next();
    if (oldest.done === true) break;
    cache.delete(oldest.value);
  }
  return value;
}

// node_modules/@bookclerk/cloud-telemetry/src/send.ts
import {
  gzip,
  outcomeFromNetworkError,
  outcomeFromOtlpResponse
} from "@bookclerk/plugin-sdk/workerd";
var SEND_TIMEOUT_MS = 25e3;
var PROTOBUF = "application/x-protobuf";
var MAX_ANSWER_BYTES = 65536;
function unsupportedEncoding(batch) {
  return batch.encoding === "otlpProtobuf" ? void 0 : { kind: "failed", value: `the host sent ${batch.encoding}; this plugin sends protobuf` };
}
async function postOtlp(post, fetcher = (input, init) => fetch(input, init)) {
  let headers = new Headers([...post.headers]);
  headers.set("content-type", PROTOBUF);
  headers.set("content-encoding", "gzip");
  const body = new Uint8Array(await gzip(post.body));
  if (post.sign !== void 0) {
    const agent = headers.get("user-agent");
    headers.delete("user-agent");
    headers = new Headers([...await post.sign(headers, body)]);
    if (agent !== null) headers.set("user-agent", agent);
  }
  let response;
  try {
    response = await fetcher(post.url, {
      method: "POST",
      headers,
      body,
      redirect: "manual",
      signal: AbortSignal.timeout(SEND_TIMEOUT_MS)
    });
  } catch (err) {
    return outcomeFromNetworkError(err);
  }
  const { status, statusText, headers: answerHeaders } = response;
  let answer;
  try {
    answer = await readPrefix(response, MAX_ANSWER_BYTES);
  } catch {
    answer = { bytes: new Uint8Array(), complete: false };
  }
  if (!answer.complete && answer.bytes.length > MAX_ANSWER_BYTES && status >= 200 && status < 300) {
    const rejected = isJson(answerHeaders.get("content-type")) ? null : rejectedInPrefix(answer.bytes);
    if (rejected !== null && rejected > 0) {
      return {
        kind: "partial",
        value: {
          rejectedRecords: rejected,
          message: `the receiver's answer was over ${MAX_ANSWER_BYTES} bytes; its message was not read`
        }
      };
    }
    return { kind: "ok" };
  }
  return await outcomeFromOtlpResponse(
    new Response(answer.complete && answer.bytes.length > 0 ? answer.bytes : null, {
      status,
      statusText,
      headers: answerHeaders
    })
  );
}
async function readPrefix(response, limit) {
  if (response.body === null) return { bytes: new Uint8Array(), complete: true };
  const reader = response.body.getReader();
  const chunks = [];
  let length = 0;
  let complete = true;
  for (; ; ) {
    const { done, value } = await reader.read();
    if (done) break;
    const room = limit + 1 - length;
    const take = value.length > room ? value.subarray(0, room) : value;
    chunks.push(take);
    length += take.length;
    if (length > limit) {
      complete = false;
      await reader.cancel().catch(() => void 0);
      break;
    }
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return { bytes, complete };
}
function isJson(contentType) {
  return (contentType ?? "").split(";")[0]?.trim().toLowerCase() === "application/json";
}
var MAX_REJECTED = Number.MAX_SAFE_INTEGER;
function rejectedInPrefix(prefix) {
  let at = 0;
  while (at < prefix.length) {
    const key = varint(prefix, at);
    if (key === null) return null;
    const number = key.value >> 3n;
    const wire = Number(key.value & 7n);
    if (number === 0n) return null;
    if (number === 1n && wire === 2) {
      const length = varint(prefix, key.next);
      if (length === null) return null;
      const end = BigInt(length.next) + length.value;
      const stop = end < BigInt(prefix.length) ? Number(end) : prefix.length;
      return countIn(prefix.subarray(length.next, stop));
    }
    const next = skip(prefix, key.next, wire);
    if (next === null) return null;
    at = next;
  }
  return null;
}
function countIn(inner) {
  let count = null;
  let at = 0;
  while (at < inner.length) {
    const key = varint(inner, at);
    if (key === null) break;
    const number = key.value >> 3n;
    const wire = Number(key.value & 7n);
    if (number === 0n) break;
    if (number === 1n && wire === 0) {
      const value = varint(inner, key.next);
      if (value === null) break;
      count = value.value > BigInt(MAX_REJECTED) ? MAX_REJECTED : Number(value.value);
      at = value.next;
      continue;
    }
    const next = skip(inner, key.next, wire);
    if (next === null) break;
    at = next;
  }
  return count;
}
function skip(data, at, wire) {
  if (wire === 0) return varint(data, at)?.next ?? null;
  if (wire === 1 || wire === 5) {
    const end = at + (wire === 1 ? 8 : 4);
    return end <= data.length ? end : null;
  }
  if (wire === 2) {
    const length = varint(data, at);
    if (length === null || length.value > BigInt(data.length - length.next)) return null;
    return length.next + Number(length.value);
  }
  return null;
}
function varint(data, at) {
  let value = 0n;
  for (let i = 0; i < 10; i++) {
    const byte = data[at + i];
    if (byte === void 0) return null;
    value |= BigInt(byte & 127) << BigInt(7 * i);
    if ((byte & 128) === 0) return { value: BigInt.asUintN(64, value), next: at + i + 1 };
  }
  return null;
}

// src/account.ts
var TOKEN_URI = "https://oauth2.googleapis.com/token";
var SCOPE = "https://www.googleapis.com/auth/cloud-platform";
var METADATA_TOKEN_URL = "http://169.254.169.254/computeMetadata/v1/instance/service-accounts/default/token";
var MAX_KEY_CHARS = 16384;
var ASSERTION_LIFETIME_SECONDS = 3600;
var KeyError = class extends Error {
  name = "KeyError";
};
var PROJECT_ID = /^[a-z][a-z0-9-]{4,28}[a-z0-9]$/;
function field(fields2, name) {
  const value = fields2[name];
  if (typeof value !== "string" || value.trim() === "") {
    throw new KeyError(`the service account key has no ${name}`);
  }
  return value.trim();
}
function parseServiceAccountKey(text2) {
  if (text2.length > MAX_KEY_CHARS) throw new KeyError("the service account key is too long");
  let parsed;
  try {
    parsed = JSON.parse(text2);
  } catch {
    throw new KeyError("the service account key is not JSON; paste the whole key file");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new KeyError("the service account key is not a JSON object");
  }
  const fields2 = parsed;
  if (fields2["type"] !== "service_account") {
    throw new KeyError("the key is not a service account key (type service_account)");
  }
  const tokenUri = fields2["token_uri"];
  if (tokenUri !== void 0 && tokenUri !== TOKEN_URI) {
    throw new KeyError(`the key's token_uri must be ${TOKEN_URI}`);
  }
  const clientEmail = field(fields2, "client_email");
  if (!/^[\x21-\x7e]{1,256}$/.test(clientEmail) || !clientEmail.includes("@")) {
    throw new KeyError("the key's client_email is not an account");
  }
  const privateKeyId = field(fields2, "private_key_id");
  if (!/^[A-Za-z0-9]{1,128}$/.test(privateKeyId)) {
    throw new KeyError("the key's private_key_id is malformed");
  }
  const projectId = field(fields2, "project_id");
  if (!PROJECT_ID.test(projectId)) throw new KeyError("the key's project_id is malformed");
  return {
    clientEmail,
    privateKeyId,
    privateKey: pemToDer(field(fields2, "private_key")),
    projectId
  };
}
function pemToDer(pem) {
  const match = /^-----BEGIN PRIVATE KEY-----([A-Za-z0-9+/=\s]+)-----END PRIVATE KEY-----$/.exec(
    pem.trim()
  );
  if (match === null) throw new KeyError("the key's private_key is not a PEM PRIVATE KEY");
  let binary;
  try {
    binary = atob((match[1] ?? "").replace(/\s+/g, ""));
  } catch {
    throw new KeyError("the key's private_key is not base64");
  }
  const der = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) der[i] = binary.charCodeAt(i);
  return der;
}
function base64url(bytes) {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
async function importSigner(key) {
  try {
    return await crypto.subtle.importKey(
      "pkcs8",
      key.privateKey,
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
      false,
      ["sign"]
    );
  } catch {
    throw new KeyError("the key's private_key is not an RSA key");
  }
}
async function signedAssertion(key, nowMs) {
  const encoder = new TextEncoder();
  const iat = Math.floor(nowMs / 1e3);
  const header = { alg: "RS256", typ: "JWT", kid: key.privateKeyId };
  const claims = {
    iss: key.clientEmail,
    scope: SCOPE,
    aud: TOKEN_URI,
    iat,
    exp: iat + ASSERTION_LIFETIME_SECONDS
  };
  const unsigned = `${base64url(encoder.encode(JSON.stringify(header)))}.${base64url(
    encoder.encode(JSON.stringify(claims))
  )}`;
  const signer = await importSigner(key);
  const signature = await crypto.subtle.sign("RSASSA-PKCS1-v1_5", signer, encoder.encode(unsigned));
  return `${unsigned}.${base64url(new Uint8Array(signature))}`;
}
async function keyToken(key, fetcher, now = Date.now) {
  const body = new URLSearchParams({
    grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer",
    assertion: await signedAssertion(key, now())
  });
  return requestToken(
    fetcher,
    TOKEN_URI,
    {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: body.toString()
    },
    "Google token",
    now
  );
}
function metadataToken(fetcher, now = Date.now) {
  return requestToken(
    fetcher,
    METADATA_TOKEN_URL,
    { method: "GET", headers: { "metadata-flavor": "Google" } },
    "Compute Engine metadata token",
    now
  );
}

// src/google.ts
var SettingsError = class extends Error {
  name = "SettingsError";
};
var REGION = /^[a-z]+-[a-z]+[0-9]{1,2}$/;
var FALLBACK_INSTANCE = "bookclerkd";
function text(value, key) {
  if (value === void 0 || value === null) return void 0;
  if (typeof value !== "string") throw new SettingsError(`${key} must be text`);
  const trimmed = value.trim();
  return trimmed === "" ? void 0 : trimmed;
}
function projectOf(settings, keyProject) {
  const project = text(settings.projectId, "project_id") ?? keyProject;
  if (project === void 0) {
    throw new SettingsError("set project_id: without a service account key it has no default");
  }
  if (!PROJECT_ID.test(project)) throw new SettingsError("project_id is not a project ID");
  return project;
}
function resolveTarget(settings, keyProject, signal, userAgent) {
  const project = projectOf(settings, keyProject);
  const quota = text(settings.quotaProject, "quota_project") ?? project;
  if (!PROJECT_ID.test(quota)) throw new SettingsError("quota_project is not a project ID");
  const region = text(settings.region, "region");
  if (region !== void 0 && !REGION.test(region)) {
    throw new SettingsError("region is not a Google Cloud region, such as europe-west1");
  }
  const host = region === void 0 ? "telemetry.googleapis.com" : `telemetry.${region}.rep.googleapis.com`;
  const attributes = [["gcp.project_id", project]];
  if (signal === "metrics") {
    attributes.push(["cloud.region", region ?? "global"]);
    attributes.push(["service.instance.id", FALLBACK_INSTANCE]);
  }
  return {
    url: `https://${host}/v1/${signal}`,
    headers: [
      ["user-agent", userAgent],
      ["x-goog-user-project", quota]
    ],
    attributes
  };
}

// node_modules/@bookclerk/cloud-telemetry/src/resource.ts
var ProtobufError = class extends Error {
  name = "ProtobufError";
};
var MAX_VARINT_BYTES = 10;
function readVarint(bytes, at) {
  let value = 0;
  let scale = 1;
  for (let i = 0; i < MAX_VARINT_BYTES; i++) {
    const byte = bytes[at + i];
    if (byte === void 0) throw new ProtobufError("varint runs off the end");
    value += (byte & 127) * scale;
    if (!Number.isSafeInteger(value)) throw new ProtobufError("varint is too large");
    if ((byte & 128) === 0) return [value, at + i + 1];
    scale *= 128;
  }
  throw new ProtobufError("varint is too long");
}
function fields(bytes) {
  const out = [];
  let at = 0;
  while (at < bytes.length) {
    const start = at;
    const [tag, afterTag] = readVarint(bytes, at);
    const number = Math.floor(tag / 8);
    const wire = tag % 8;
    if (number === 0) throw new ProtobufError("field number 0");
    let payload = afterTag;
    let end;
    switch (wire) {
      case 0:
        end = readVarint(bytes, afterTag)[1];
        break;
      case 1:
        end = afterTag + 8;
        break;
      case 2: {
        const [length, afterLength] = readVarint(bytes, afterTag);
        payload = afterLength;
        end = afterLength + length;
        break;
      }
      case 5:
        end = afterTag + 4;
        break;
      default:
        throw new ProtobufError(`wire type ${wire} is not supported`);
    }
    if (end > bytes.length) throw new ProtobufError("field runs off the end");
    out.push({ number, wire, start, payload, end });
    at = end;
  }
  return out;
}
function varint2(value) {
  const out = [];
  let rest = value;
  while (rest >= 128) {
    out.push(rest % 128 | 128);
    rest = Math.floor(rest / 128);
  }
  out.push(rest);
  return out;
}
function delimited(number, payload) {
  const head = [...varint2(number * 8 + 2), ...varint2(payload.length)];
  const out = new Uint8Array(head.length + payload.length);
  out.set(head);
  out.set(payload, head.length);
  return out;
}
function concat(parts) {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}
var ENCODER = new TextEncoder();
function keyValue(key, value) {
  return concat([
    delimited(1, ENCODER.encode(key)),
    delimited(2, delimited(1, ENCODER.encode(value)))
  ]);
}
function resourceKeys(resource) {
  const keys = /* @__PURE__ */ new Set();
  const decoder = new TextDecoder();
  for (const attribute of fields(resource)) {
    if (attribute.number !== 1 || attribute.wire !== 2) continue;
    const kv = resource.subarray(attribute.payload, attribute.end);
    for (const part of fields(kv)) {
      if (part.number === 1 && part.wire === 2) {
        keys.add(decoder.decode(kv.subarray(part.payload, part.end)));
      }
    }
  }
  return keys;
}
function withResourceAttributes(body, attributes) {
  const parts = [];
  let changed = false;
  for (const entry of fields(body)) {
    if (entry.number !== 1 || entry.wire !== 2) {
      parts.push(body.subarray(entry.start, entry.end));
      continue;
    }
    const inner = body.subarray(entry.payload, entry.end);
    const present = /* @__PURE__ */ new Set();
    for (const field2 of fields(inner)) {
      if (field2.number === 1 && field2.wire === 2) {
        for (const key of resourceKeys(inner.subarray(field2.payload, field2.end))) present.add(key);
      }
    }
    const added = attributes.filter(([key]) => !present.has(key)).map(([key, value]) => delimited(1, keyValue(key, value)));
    if (added.length === 0) {
      parts.push(body.subarray(entry.start, entry.end));
      continue;
    }
    changed = true;
    parts.push(delimited(1, concat([inner, delimited(1, concat(added))])));
  }
  return changed ? concat(parts) : body;
}

// src/version.ts
var VERSION = "0.1.0";

// src/index.ts
var isolateFetch = (input, init) => fetch(input, init);
var sources = /* @__PURE__ */ new Map();
function tokensFor(credentials, key) {
  return cachedSource(
    sources,
    credentials,
    () => new TokenCache(
      key === void 0 ? () => metadataToken(isolateFetch) : () => keyToken(key, isolateFetch)
    )
  );
}
var ObservabilityDestination = class extends ObservabilityDestinationEntrypoint {
  /**
   * The instance's settings.
   *
   * @returns The settings `google.ts` reads.
   */
  settings() {
    const config = this.env.CONFIG;
    return {
      projectId: config.project_id,
      quotaProject: config.quota_project,
      region: config.region
    };
  }
  /**
   * The service account key, when one is set.
   *
   * @returns The key's text and its parsed parts, or empty and `undefined`.
   * @throws {KeyError} When the key is set but unusable.
   */
  key() {
    const credentials = (this.env.SECRETS["credentials"] ?? "").trim();
    return {
      credentials,
      key: credentials === "" ? void 0 : parseServiceAccountKey(credentials)
    };
  }
  /**
   * Checks the key and settings without a request, so a probe never sends:
   * the key is parsed and its private key imported for signing.
   *
   * @returns Ready, or the first thing to fix.
   */
  async health() {
    try {
      const { key } = this.key();
      resolveTarget(this.settings(), key?.projectId, "metrics", "");
      if (key !== void 0) await importSigner(key);
      return {
        ok: true,
        detail: key === void 0 ? "uses the instance's service account" : `signs in as ${key.clientEmail}`
      };
    } catch (err) {
      if (err instanceof SettingsError || err instanceof KeyError) {
        return { ok: false, detail: err.message };
      }
      throw err;
    }
  }
  /**
   * Sends one batch of log records.
   *
   * @param batch - One `ExportLogsServiceRequest`.
   * @returns What became of it.
   */
  logs(batch) {
    return this.send("logs", batch);
  }
  /**
   * Sends one batch of spans.
   *
   * @param batch - One `ExportTraceServiceRequest`.
   * @returns What became of it.
   */
  traces(batch) {
    return this.send("traces", batch);
  }
  /**
   * Sends one batch of metric data points.
   *
   * @param batch - One `ExportMetricsServiceRequest`.
   * @returns What became of it.
   */
  metrics(batch) {
    return this.send("metrics", batch);
  }
  /**
   * Posts one batch.
   *
   * @param signal - The batch's signal.
   * @param batch - The batch.
   * @returns `failed` for a key or settings that cannot work, `retry` for
   *   a network failure or a token endpoint that is briefly unavailable,
   *   else what the Telemetry API's answer means.
   */
  async send(signal, batch) {
    const unsupported = unsupportedEncoding(batch);
    if (unsupported !== void 0) return unsupported;
    let target;
    let tokens;
    let body;
    try {
      const { credentials, key } = this.key();
      target = resolveTarget(
        this.settings(),
        key?.projectId,
        signal,
        `bookclerk-google-cloud/${VERSION}`
      );
      tokens = tokensFor(credentials, key);
      body = withResourceAttributes(batch.body, target.attributes);
    } catch (err) {
      if (err instanceof SettingsError || err instanceof KeyError) {
        return { kind: "failed", value: err.message };
      }
      if (err instanceof ProtobufError) {
        return { kind: "failed", value: `the host's batch did not parse: ${err.message}` };
      }
      throw err;
    }
    let token;
    try {
      token = await tokens.take();
    } catch (err) {
      if (err instanceof KeyError) return { kind: "failed", value: err.message };
      return tokenOutcome(err);
    }
    const outcome = await postOtlp({
      url: target.url,
      headers: [...target.headers, ["authorization", `Bearer ${token.value}`]],
      body
    });
    return afterTokenRefused(outcome, token, tokens);
  }
};
var GoogleCloudPlugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "Google Cloud Observability" };
  }
};
export {
  ObservabilityDestination,
  GoogleCloudPlugin as default
};
