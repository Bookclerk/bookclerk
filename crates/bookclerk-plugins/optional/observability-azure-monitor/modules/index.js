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
  const fields = reply;
  const token = fields["access_token"];
  if (typeof token !== "string" || token === "") {
    throw new TokenReplyError("reply has no access_token");
  }
  if (token.length > MAX_ACCESS_TOKEN_CHARS || !TOKEN_CHARS.test(token)) {
    throw new TokenReplyError("access_token is not a bearer token");
  }
  const type = fields["token_type"];
  if (type !== void 0 && (typeof type !== "string" || type.toLowerCase() !== "bearer")) {
    throw new TokenReplyError("token_type is not Bearer");
  }
  return { value: token, expiresAtMs: nowMs + expiresIn(fields["expires_in"]) * 1e3 };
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
  const fields = reply;
  const nested = typeof fields["error"] === "object" && fields["error"] !== null ? fields["error"]["message"] : void 0;
  const parts = [
    typeof fields["error"] === "string" ? fields["error"] : nested,
    fields["error_description"]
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
  constructor(fetchToken2, now = Date.now) {
    this.#fetchToken = fetchToken2;
    this.#now = now;
  }
  /**
   * A token that is good for a while yet.
   *
   * @returns The token's value.
   * @throws {TokenError} When a new token is needed and cannot be had.
   */
  async get() {
    const token = this.#token;
    if (token !== null) {
      const margin = Math.min(REFRESH_BEFORE_MS, (token.expiresAtMs - this.#fetchedAtMs) / 2);
      if (token.expiresAtMs - margin > this.#now()) return token.value;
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
    return (await this.#pending).value;
  }
  /** Forgets the cached token, after a receiver refused it. */
  clear() {
    this.#token = null;
  }
};
function tokenOutcome(err) {
  if (!(err instanceof TokenError)) throw err;
  return err.retry ? { kind: "retry", value: { message: err.message } } : { kind: "failed", value: err.message };
}
function afterTokenRefused(outcome, batch, tokens) {
  if (outcome.kind !== "failed" || !/^HTTP 401\b/.test(outcome.value)) return outcome;
  tokens.clear();
  return batch.attempt <= 1 ? { kind: "retry", value: { message: `${outcome.value}; signing in again` } } : outcome;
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
  if (post.sign !== void 0) headers = new Headers([...await post.sign(headers, body)]);
  try {
    const response = await fetcher(post.url, {
      method: "POST",
      headers,
      body,
      redirect: "manual",
      signal: AbortSignal.timeout(SEND_TIMEOUT_MS)
    });
    const answer = await readBounded(response, MAX_ANSWER_BYTES);
    const { status, statusText, headers: answerHeaders } = response;
    return await outcomeFromOtlpResponse(
      new Response(answer === null || answer.length === 0 ? null : answer, {
        status,
        statusText,
        headers: answerHeaders
      })
    );
  } catch (err) {
    return outcomeFromNetworkError(err);
  }
}

// src/azure.ts
var SettingsError = class extends Error {
  name = "SettingsError";
};
var MissingEndpointError = class extends SettingsError {
};
var RESOURCE = "https://monitor.azure.com";
var LOGS_STREAM = "Microsoft-OTLP-Logs";
var TRACES_STREAM = "Microsoft-OTLP-Traces";
var DEFAULT_METRICS_STREAM = "Custom-Metrics-Otel";
var DCR_ID = /^dcr-[0-9a-f]{32}$/;
var METRICS_STREAM = /^Custom-Metrics-[A-Za-z][A-Za-z0-9_-]{0,99}$/;
var GUID = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;
var TENANT_DOMAIN = /^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
var LABEL = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;
function text(value, key) {
  if (value === void 0 || value === null) return void 0;
  if (typeof value !== "string") throw new SettingsError(`${key} must be text`);
  const trimmed = value.trim();
  return trimmed === "" ? void 0 : trimmed;
}
function endpoint(value, key, suffix) {
  const raw = text(value, key);
  if (raw === void 0) return void 0;
  const host = raw.replace(/^https:\/\//i, "").replace(/\/+$/, "").toLowerCase();
  const labels = host.split(".");
  if (!host.endsWith(`.${suffix}`) || labels.length > 10 || !labels.every((label) => LABEL.test(label))) {
    throw new SettingsError(`${key} must be an https endpoint under ${suffix}`);
  }
  return `https://${host}`;
}
function dcrOf(settings) {
  const id = text(settings.dcrId, "dcr_id")?.toLowerCase();
  if (id === void 0) throw new SettingsError("set dcr_id, the rule's immutable ID");
  if (!DCR_ID.test(id)) {
    throw new SettingsError("dcr_id must be the rule's immutable ID: dcr- and 32 hex digits");
  }
  return id;
}
function resolveTarget(settings, signal, userAgent) {
  const dcr = dcrOf(settings);
  let origin;
  let stream;
  if (signal === "metrics") {
    origin = endpoint(
      settings.metricsEndpoint,
      "metrics_endpoint",
      "metrics.ingest.monitor.azure.com"
    );
    if (origin === void 0)
      throw new MissingEndpointError("set metrics_endpoint to send metrics");
    stream = text(settings.metricsStream, "metrics_stream") ?? DEFAULT_METRICS_STREAM;
    if (!METRICS_STREAM.test(stream)) {
      throw new SettingsError("metrics_stream must be a Custom-Metrics- stream of the rule");
    }
  } else {
    origin = endpoint(settings.logsEndpoint, "logs_endpoint", "ingest.monitor.azure.com");
    if (origin === void 0) throw new MissingEndpointError(`set logs_endpoint to send ${signal}`);
    if (origin.endsWith(".metrics.ingest.monitor.azure.com")) {
      throw new SettingsError("logs_endpoint is a metrics endpoint; use the logs ingestion one");
    }
    stream = signal === "logs" ? LOGS_STREAM : TRACES_STREAM;
  }
  return {
    url: `${origin}/datacollectionRules/${dcr}/streams/${stream}/otlp/v1/${signal}`,
    headers: [["user-agent", userAgent]]
  };
}
function sendableSignals(settings) {
  const signals = [];
  for (const signal of ["logs", "traces", "metrics"]) {
    try {
      resolveTarget(settings, signal, "");
      signals.push(signal);
    } catch (err) {
      if (!(err instanceof MissingEndpointError)) throw err;
    }
  }
  if (signals.length === 0) throw new SettingsError("set logs_endpoint, metrics_endpoint or both");
  return signals;
}
function signInOf(settings) {
  const tenantId = text(settings.tenantId, "tenant_id");
  const clientId = text(settings.clientId, "client_id");
  const clientSecret = text(settings.clientSecret, "client_secret");
  if (clientId !== void 0 && !GUID.test(clientId)) {
    throw new SettingsError("client_id must be a GUID");
  }
  if (tenantId === void 0 && clientSecret === void 0) {
    return { kind: "managedIdentity", clientId: clientId?.toLowerCase() };
  }
  if (tenantId === void 0 || clientId === void 0 || clientSecret === void 0) {
    throw new SettingsError(
      "set tenant_id, client_id and client_secret together, or none of them for a managed identity"
    );
  }
  if (!GUID.test(tenantId) && !TENANT_DOMAIN.test(tenantId.toLowerCase())) {
    throw new SettingsError("tenant_id must be a GUID or the tenant's domain");
  }
  return { kind: "clientSecret", tenantId: tenantId.toLowerCase(), clientId, clientSecret };
}

// src/token.ts
var AUTHORITY = "https://login.microsoftonline.com";
var IMDS_TOKEN_URL = "http://169.254.169.254/metadata/identity/oauth2/token";
function fetchToken(signIn, fetcher, now = Date.now) {
  if (signIn.kind === "clientSecret") {
    const form = new URLSearchParams({
      grant_type: "client_credentials",
      client_id: signIn.clientId,
      client_secret: signIn.clientSecret,
      scope: `${RESOURCE}/.default`
    });
    return requestToken(
      fetcher,
      `${AUTHORITY}/${encodeURIComponent(signIn.tenantId)}/oauth2/v2.0/token`,
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: form.toString()
      },
      "Entra ID token",
      now
    );
  }
  const query = new URLSearchParams({ "api-version": "2018-02-01", resource: RESOURCE });
  if (signIn.clientId !== void 0) query.set("client_id", signIn.clientId);
  return requestToken(
    fetcher,
    `${IMDS_TOKEN_URL}?${query.toString()}`,
    { method: "GET", headers: { metadata: "true" } },
    "managed identity token",
    now
  );
}

// src/version.ts
var VERSION = "0.1.0";

// src/index.ts
var isolateFetch = (input, init) => fetch(input, init);
var sources = /* @__PURE__ */ new Map();
function tokensFor(signIn) {
  return cachedSource(
    sources,
    JSON.stringify(signIn),
    () => new TokenCache(() => fetchToken(signIn, isolateFetch))
  );
}
var ObservabilityDestination = class extends ObservabilityDestinationEntrypoint {
  /**
   * The instance's settings and secret.
   *
   * @returns The settings `azure.ts` reads.
   */
  settings() {
    const config = this.env.CONFIG;
    return {
      logsEndpoint: config.logs_endpoint,
      metricsEndpoint: config.metrics_endpoint,
      dcrId: config.dcr_id,
      metricsStream: config.metrics_stream,
      tenantId: config.tenant_id,
      clientId: config.client_id,
      clientSecret: this.env.SECRETS["client_secret"]
    };
  }
  /**
   * Checks the settings without a request, so a probe never sends.
   *
   * @returns Ready with the signals and sign-in it will use, or the first
   *   thing to fix.
   */
  health() {
    try {
      const settings = this.settings();
      const signals = sendableSignals(settings);
      const signIn = signInOf(settings);
      const how = signIn.kind === "clientSecret" ? "an app registration" : "the machine's managed identity";
      return Promise.resolve({ ok: true, detail: `sends ${signals.join(", ")} with ${how}` });
    } catch (err) {
      if (err instanceof SettingsError) return Promise.resolve({ ok: false, detail: err.message });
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
   * @returns `failed` for settings that cannot work, `retry` for a network
   *   failure or a token endpoint that is briefly unavailable, else what
   *   Azure Monitor's answer means.
   */
  async send(signal, batch) {
    const unsupported = unsupportedEncoding(batch);
    if (unsupported !== void 0) return unsupported;
    let target;
    let tokens;
    try {
      const settings = this.settings();
      target = resolveTarget(settings, signal, `bookclerk-azure-monitor/${VERSION}`);
      tokens = tokensFor(signInOf(settings));
    } catch (err) {
      if (err instanceof SettingsError) return { kind: "failed", value: err.message };
      throw err;
    }
    let token;
    try {
      token = await tokens.get();
    } catch (err) {
      return tokenOutcome(err);
    }
    const outcome = await postOtlp({
      url: target.url,
      headers: [...target.headers, ["authorization", `Bearer ${token}`]],
      body: batch.body
    });
    return afterTokenRefused(outcome, batch, tokens);
  }
};
var AzureMonitorPlugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "Azure Monitor" };
  }
};
export {
  ObservabilityDestination,
  AzureMonitorPlugin as default
};
