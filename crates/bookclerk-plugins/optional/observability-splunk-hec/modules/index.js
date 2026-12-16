// src/index.ts
import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  hecBody,
  hecEvents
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

// src/hec.ts
var EVENT_PATH = "/services/collector/event";
function optional(value) {
  const text = (value ?? "").trim();
  return text === "" ? void 0 : text;
}
function resolveTarget(settings, network, userAgent) {
  approvedDestination(network, "url");
  const url = endpointUrl(settings.url ?? "", "url", EVENT_PATH);
  const token = (settings.token ?? "").trim();
  if (token === "") throw new SettingsError("set token, the collector token");
  if (!/^[\x21-\x7e]+$/.test(token)) throw new SettingsError("token must be printable ASCII");
  const event = {};
  const index = optional(settings.index);
  if (index !== void 0) event.index = index;
  const source = optional(settings.source);
  if (source !== void 0) event.source = source;
  const sourcetype = optional(settings.sourcetype);
  if (sourcetype !== void 0) event.sourcetype = sourcetype;
  const host = optional(settings.host);
  if (host !== void 0) event.host = host;
  return {
    url,
    headers: [
      ["user-agent", userAgent],
      ["authorization", `Splunk ${token}`]
    ],
    event
  };
}
var BUSY_CODES = /* @__PURE__ */ new Set([9, 23]);
function parseHecReply(bytes) {
  const none = { code: void 0, text: void 0, invalidEvent: void 0 };
  let parsed;
  try {
    parsed = JSON.parse(new TextDecoder("utf-8", { ignoreBOM: true }).decode(bytes));
  } catch {
    return none;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return none;
  const fields = parsed;
  const whole = (value) => typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : void 0;
  return {
    code: whole(fields["code"]),
    text: typeof fields["text"] === "string" ? fields["text"] : void 0,
    invalidEvent: whole(fields["invalid-event-number"])
  };
}
function hecOutcome(answer, count, nowMs = Date.now()) {
  const reply = answer.complete ? parseHecReply(answer.bytes) : parseHecReply(new Uint8Array());
  const invalid = reply.invalidEvent;
  if (answer.status === 400 && invalid !== void 0 && invalid > 0 && invalid < count) {
    return {
      kind: "partial",
      value: {
        rejectedRecords: count - invalid,
        message: clip(`HTTP 400: ${reply.text ?? "invalid event"} (event ${invalid})`)
      }
    };
  }
  if (reply.code !== void 0 && BUSY_CODES.has(reply.code) && answer.status >= 400) {
    const busy = httpOutcome({ ...answer, status: 503 }, nowMs);
    if (busy.kind === "retry") {
      return { kind: "retry", value: { ...busy.value, message: failureMessage(answer) } };
    }
  }
  return httpOutcome(answer, nowMs);
}

// src/version.ts
var VERSION = "0.1.0";

// src/index.ts
var ObservabilityDestination = class extends ObservabilityDestinationEntrypoint {
  /**
   * The instance's settings and secret.
   *
   * @returns The settings `hec.ts` reads.
   */
  settings() {
    const config = this.env.CONFIG;
    return {
      url: config.url,
      token: this.env.SECRETS["token"],
      index: config.index,
      source: config.source,
      sourcetype: config.sourcetype,
      host: config.host
    };
  }
  /**
   * The send target, or the settings error.
   *
   * @returns The target or the error.
   */
  target() {
    try {
      return resolveTarget(this.settings(), this.env.NETWORK, `bookclerk-splunk-hec/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return err;
      throw err;
    }
  }
  /**
   * Checks the settings without a request, so a probe never sends.
   *
   * @returns Ready with the collector URL, or the first thing to fix.
   */
  health() {
    const target = this.target();
    if (target instanceof SettingsError) {
      return Promise.resolve({ ok: false, detail: target.message });
    }
    return Promise.resolve({ ok: true, detail: `sends logs to ${target.url}` });
  }
  /**
   * Sends one batch of log records.
   *
   * @param batch - One records document.
   * @returns `failed` for settings that cannot work or a batch in another
   *   encoding, `retry` for a network failure, else what the collector's
   *   answer means.
   */
  async logs(batch) {
    const target = this.target();
    if (target instanceof SettingsError) return { kind: "failed", value: target.message };
    const doc = recordsOf(batch);
    if (isOutcome(doc)) return doc;
    if (doc.records.length === 0) return { kind: "ok" };
    const events = hecEvents(doc, target.event);
    return await postBody(
      {
        url: target.url,
        headers: target.headers,
        body: new TextEncoder().encode(hecBody(events)),
        contentType: "application/json",
        gzip: true
      },
      (answer) => hecOutcome(answer, events.length)
    );
  }
};
var SplunkHecPlugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "Splunk HTTP Event Collector" };
  }
};
export {
  ObservabilityDestination,
  SplunkHecPlugin as default
};
