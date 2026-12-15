// src/index.ts
import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  connect,
  gelfMessage
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/cloud-telemetry/src/destination.ts
import {
  parseRecords
} from "@bookclerk/plugin-sdk/workerd";
var SettingsError = class extends Error {
  /** @param message - What to fix. */
  constructor(message) {
    super(message);
    this.name = "SettingsError";
  }
};
function approvedDestination(network, key) {
  const grant = network?.settings.find((setting) => setting.key === key);
  if (grant === void 0 || grant.state === "unset") throw new SettingsError(`set ${key}`);
  if (grant.state === "invalid") {
    throw new SettingsError(
      `${key} names no usable server${grant.error ? `: ${grant.error}` : ""}`
    );
  }
  if (grant.state === "pending") {
    throw new SettingsError(
      `${key}'s destination awaits approval in the plugin's network settings`
    );
  }
  return grant.destination ?? "";
}
function endpointUrl(value, key, path) {
  const text = value.trim();
  let url;
  try {
    url = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(text) ? text : `https://${text}`);
  } catch {
    throw new SettingsError(`${key} is not a URL`);
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    throw new SettingsError(`${key} must be an http:// or https:// URL`);
  }
  if (url.username !== "" || url.password !== "") {
    throw new SettingsError(`${key} must not hold a user name or password`);
  }
  url.hash = "";
  if (url.pathname === "/" || url.pathname === "") url.pathname = path;
  return url.toString();
}
function splitHostPort(destination) {
  const bad = () => new SettingsError("the server has no usable host and port");
  const colon = destination.lastIndexOf(":");
  if (colon < 0) throw bad();
  const host = destination.slice(0, colon);
  const port = destination.slice(colon + 1);
  let hostname;
  if (host.startsWith("[") && host.endsWith("]")) {
    hostname = host.slice(1, -1);
    if (!/^[0-9A-Fa-f:.]+$/.test(hostname)) throw bad();
  } else if (host !== "" && !/[:[\]]/.test(host)) {
    hostname = host;
  } else {
    throw bad();
  }
  if (!/^[0-9]{1,5}$/.test(port)) throw bad();
  const n = Number(port);
  if (n < 1 || n > 65535) throw bad();
  return { hostname, port: n };
}
function recordsOf(batch) {
  if (batch.encoding !== "records") {
    return { kind: "failed", value: `the host sent ${batch.encoding}; this plugin takes records` };
  }
  try {
    return parseRecords(batch.body);
  } catch (err) {
    return {
      kind: "failed",
      value: `the host's batch did not parse: ${err instanceof Error ? err.message : String(err)}`
    };
  }
}
function isOutcome(value) {
  return "kind" in value;
}

// node_modules/@bookclerk/cloud-telemetry/src/http.ts
import {
  MAX_OBSERVABILITY_MESSAGE_BYTES,
  gzip as gzip2,
  outcomeFromNetworkError as outcomeFromNetworkError2,
  parseRetryAfter
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/cloud-telemetry/src/send.ts
import {
  gzip,
  outcomeFromNetworkError,
  outcomeFromOtlpResponse
} from "@bookclerk/plugin-sdk/workerd";
var SEND_TIMEOUT_MS = 25e3;
var MAX_ANSWER_BYTES = 65536;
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
var MAX_REJECTED = Number.MAX_SAFE_INTEGER;

// node_modules/@bookclerk/cloud-telemetry/src/http.ts
var RETRY_STATUSES = /* @__PURE__ */ new Set([408, 429, 500, 502, 503, 504]);
async function postBody(post, judge, fetcher = (input, init) => fetch(input, init)) {
  const headers = new Headers([...post.headers]);
  headers.set("content-type", post.contentType);
  let body = post.body;
  if (post.gzip) {
    headers.set("content-encoding", "gzip");
    body = await gzip2(post.body);
  }
  let response;
  try {
    response = await fetcher(post.url, {
      method: "POST",
      headers,
      // A copy owns a plain ArrayBuffer, which `fetch` takes as a body.
      body: new Uint8Array(body),
      redirect: "manual",
      signal: AbortSignal.timeout(SEND_TIMEOUT_MS)
    });
  } catch (err) {
    return outcomeFromNetworkError2(err);
  }
  let read;
  try {
    read = await readPrefix(response, MAX_ANSWER_BYTES);
  } catch {
    read = { bytes: new Uint8Array(), complete: false };
  }
  return judge({
    status: response.status,
    retryAfter: response.headers.get("retry-after"),
    contentType: response.headers.get("content-type"),
    bytes: read.bytes.subarray(0, MAX_ANSWER_BYTES),
    complete: read.complete
  });
}
function httpOutcome(answer, nowMs = Date.now()) {
  if (answer.status >= 200 && answer.status < 300) return { kind: "ok" };
  const message = failureMessage(answer);
  if (RETRY_STATUSES.has(answer.status)) {
    const wait = parseRetryAfter(answer.retryAfter, nowMs);
    return {
      kind: "retry",
      value: wait === void 0 ? { message } : { retryAfterMs: wait, message }
    };
  }
  return { kind: "failed", value: message };
}
function failureMessage(answer) {
  const text = answerText(answer);
  return clip(text === "" ? `HTTP ${answer.status}` : `HTTP ${answer.status}: ${text}`);
}
function answerText(answer) {
  const text = new TextDecoder("utf-8", { ignoreBOM: true }).decode(
    answer.bytes.subarray(0, MAX_OBSERVABILITY_MESSAGE_BYTES * 2)
  );
  return text.replace(/[\s\x00-\x1f\x7f-\x9f]+/gu, " ").trim();
}
function clip(message) {
  const bytes = new TextEncoder().encode(message);
  if (bytes.length <= MAX_OBSERVABILITY_MESSAGE_BYTES) return message;
  let end = MAX_OBSERVABILITY_MESSAGE_BYTES;
  while (end > 0 && ((bytes[end] ?? 0) & 192) === 128) end--;
  return new TextDecoder().decode(bytes.subarray(0, end));
}

// node_modules/@bookclerk/cloud-telemetry/src/stream.ts
var StreamFailure = class extends Error {
  /** The outcome to report. */
  outcome;
  /**
   * @param outcome - The outcome to report.
   */
  constructor(outcome) {
    super(outcome.kind);
    this.outcome = outcome;
  }
};
function connectFailure(err) {
  const detail = err instanceof Error ? err.message : String(err);
  if (detail.includes("network_not_granted")) {
    return {
      kind: "failed",
      value: "the host refused the connection; approve the server's destination in the plugin's network settings"
    };
  }
  if (/certificate|handshake|tls/i.test(detail)) {
    return {
      kind: "failed",
      value: "the TLS handshake failed (the server's certificate must be valid for its name)"
    };
  }
  return { kind: "retry", value: { message: clip(`the server could not be reached: ${detail}`) } };
}
async function timed(limitMs, step, promise) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(
      () => reject(new StreamFailure({ kind: "retry", value: { message: `${step} took too long` } })),
      limitMs
    );
  });
  try {
    return await Promise.race([promise, timeout]);
  } finally {
    clearTimeout(timer);
  }
}
async function sendStream(connect2, target, payload, limitMs = SEND_TIMEOUT_MS) {
  let socket;
  try {
    socket = connect2(
      { hostname: target.hostname, port: target.port },
      { secureTransport: target.tls ? "on" : "off", allowHalfOpen: false }
    );
  } catch (err) {
    return connectFailure(err);
  }
  try {
    try {
      await timed(limitMs, "the connection", socket.opened);
    } catch (err) {
      if (err instanceof StreamFailure) throw err;
      throw new StreamFailure(connectFailure(err));
    }
    const writer = socket.writable.getWriter();
    try {
      await timed(limitMs, "the write", writer.write(payload));
      await timed(limitMs, "closing the connection", writer.close());
    } catch (err) {
      if (err instanceof StreamFailure) throw err;
      const detail = err instanceof Error ? err.message : String(err);
      throw new StreamFailure({
        kind: "retry",
        value: { message: clip(`the connection broke while sending: ${detail}`) }
      });
    }
    return { kind: "ok" };
  } catch (err) {
    if (err instanceof StreamFailure) return err.outcome;
    throw err;
  } finally {
    await socket.close().catch(() => void 0);
  }
}

// src/gelf.ts
var GELF_PATH = "/gelf";
var RESERVED_HEADERS = /* @__PURE__ */ new Set([
  "content-type",
  "content-encoding",
  "content-length",
  "host",
  "transfer-encoding",
  "user-agent",
  "connection"
]);
function optional(value) {
  const text = (value ?? "").trim();
  return text === "" ? void 0 : text;
}
function resolveTarget(settings, network, userAgent) {
  const options = {};
  const host = optional(settings.host);
  if (host !== void 0) options.host = host;
  switch (settings.transport) {
    case "tcp": {
      const { hostname, port } = splitHostPort(approvedDestination(network, "server"));
      return { transport: "tcp", stream: { hostname, port, tls: settings.tls }, options };
    }
    case "http": {
      approvedDestination(network, "url");
      const url = endpointUrl(settings.url ?? "", "url", GELF_PATH);
      const headers = [["user-agent", userAgent]];
      const value = optional(settings.authValue);
      if (value !== void 0) {
        const name = optional(settings.authHeader) ?? "Authorization";
        if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(name)) {
          throw new SettingsError("auth_header is not a header name");
        }
        if (RESERVED_HEADERS.has(name.toLowerCase())) {
          throw new SettingsError(`auth_header may not be ${name}`);
        }
        if (!/^[\x20-\x7e]+$/.test(value)) {
          throw new SettingsError("auth_value must be printable ASCII");
        }
        headers.push([name, value]);
      }
      return { transport: "http", url, headers, options };
    }
    default:
      throw new SettingsError("transport must be http or tcp");
  }
}
var NEWLINE = 10;
var NUL = 0;
function joinMessages(messages, transport) {
  const encoder = new TextEncoder();
  const parts = messages.map((message) => encoder.encode(message));
  let length = 0;
  for (const part of parts) length += part.length + 1;
  if (transport === "http" && length > 0) length -= 1;
  const out = new Uint8Array(length);
  let at = 0;
  parts.forEach((part, index) => {
    out.set(part, at);
    at += part.length;
    if (transport === "tcp") {
      out[at++] = NUL;
    } else if (index < parts.length - 1) {
      out[at++] = NEWLINE;
    }
  });
  return out;
}

// src/version.ts
var VERSION = "0.1.0";

// src/index.ts
var ObservabilityDestination = class _ObservabilityDestination extends ObservabilityDestinationEntrypoint {
  /** Where sockets come from; tests replace it. */
  static connect = connect;
  /**
   * The instance's settings and secret.
   *
   * @returns The settings `gelf.ts` reads.
   */
  settings() {
    const config = this.env.CONFIG;
    return {
      transport: config.transport,
      url: config.url,
      authHeader: config.auth_header,
      authValue: this.env.SECRETS["auth_value"],
      tls: config.tls,
      host: config.host
    };
  }
  /**
   * The target, or the settings error.
   *
   * @returns The target or the error.
   */
  target() {
    try {
      return resolveTarget(this.settings(), this.env.NETWORK, `bookclerk-gelf/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return err;
      throw err;
    }
  }
  /**
   * Checks the settings without a request, so a probe never sends.
   *
   * @returns Ready with the input, or the first thing to fix.
   */
  health() {
    const target = this.target();
    if (target instanceof SettingsError) {
      return Promise.resolve({ ok: false, detail: target.message });
    }
    if (target.transport === "http") {
      return Promise.resolve({ ok: true, detail: `posts logs to ${target.url}` });
    }
    const { hostname, port, tls } = target.stream;
    const where = hostname.includes(":") ? `[${hostname}]:${port}` : `${hostname}:${port}`;
    return Promise.resolve({
      ok: true,
      detail: `sends logs to ${where} over ${tls ? "TLS" : "plain TCP"}`
    });
  }
  /**
   * Sends one batch of log records.
   *
   * @param batch - One records document.
   * @returns `failed` for settings that cannot work or a batch in another
   *   encoding, else what the input's answer or the connection means.
   */
  async logs(batch) {
    const target = this.target();
    if (target instanceof SettingsError) return { kind: "failed", value: target.message };
    const doc = recordsOf(batch);
    if (isOutcome(doc)) return doc;
    if (doc.records.length === 0) return { kind: "ok" };
    const messages = doc.records.map(
      (record) => JSON.stringify(gelfMessage(record, doc.resource, target.options))
    );
    const payload = joinMessages(messages, target.transport);
    if (target.transport === "tcp") {
      return await sendStream(_ObservabilityDestination.connect, target.stream, payload);
    }
    return await postBody(
      {
        url: target.url,
        headers: target.headers,
        body: payload,
        contentType: "application/json",
        gzip: true
      },
      (answer) => httpOutcome(answer)
    );
  }
};
var GelfPlugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "GELF (Graylog)" };
  }
};
export {
  ObservabilityDestination,
  GelfPlugin as default
};
