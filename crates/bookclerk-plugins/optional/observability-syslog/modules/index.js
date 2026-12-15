// src/index.ts
import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  connect,
  syslogFrame,
  syslogLine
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
var MAX_REJECTED = Number.MAX_SAFE_INTEGER;

// node_modules/@bookclerk/cloud-telemetry/src/http.ts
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
function concat(parts) {
  let length = 0;
  for (const part of parts) length += part.length;
  const out = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

// src/syslog.ts
import {
  SYSLOG_MIN_MAX_BYTES
} from "@bookclerk/plugin-sdk/workerd";
var FACILITIES = {
  user: 1,
  daemon: 3,
  local0: 16,
  local1: 17,
  local2: 18,
  local3: 19,
  local4: 20,
  local5: 21,
  local6: 22,
  local7: 23
};
var MAX_MESSAGE_BYTES = 65536;
function optional(value) {
  const text = (value ?? "").trim();
  return text === "" ? void 0 : text;
}
function resolveTarget(settings, network) {
  const { hostname, port } = splitHostPort(approvedDestination(network, "server"));
  const facility = Object.hasOwn(FACILITIES, settings.facility) ? FACILITIES[settings.facility] : void 0;
  if (facility === void 0) throw new SettingsError("facility is not one the plugin knows");
  const maxBytes = settings.maxBytes;
  if (!Number.isInteger(maxBytes) || maxBytes < SYSLOG_MIN_MAX_BYTES || maxBytes > MAX_MESSAGE_BYTES) {
    throw new SettingsError(`max_bytes must be ${SYSLOG_MIN_MAX_BYTES} to ${MAX_MESSAGE_BYTES}`);
  }
  const options = { facility, maxBytes };
  const host = optional(settings.hostname);
  if (host !== void 0) options.hostname = host;
  const appName = optional(settings.appName);
  if (appName !== void 0) options.appName = appName;
  const msgid = optional(settings.msgid);
  if (msgid !== void 0) options.msgid = msgid;
  return { stream: { hostname, port, tls: settings.tls }, options };
}

// src/index.ts
var ObservabilityDestination = class _ObservabilityDestination extends ObservabilityDestinationEntrypoint {
  /** Where sockets come from; tests replace it. */
  static connect = connect;
  /**
   * The instance's settings.
   *
   * @returns The settings `syslog.ts` reads.
   */
  settings() {
    const config = this.env.CONFIG;
    return {
      tls: config.tls,
      facility: config.facility,
      hostname: config.hostname,
      appName: config.app_name,
      msgid: config.msgid,
      maxBytes: config.max_bytes
    };
  }
  /**
   * The receiver and message options, or the settings error.
   *
   * @returns The target or the error.
   */
  target() {
    try {
      return resolveTarget(this.settings(), this.env.NETWORK);
    } catch (err) {
      if (err instanceof SettingsError) return err;
      throw err;
    }
  }
  /**
   * Checks the settings without connecting, so a probe never sends.
   *
   * @returns Ready with the receiver, or the first thing to fix.
   */
  health() {
    const target = this.target();
    if (target instanceof SettingsError) {
      return Promise.resolve({ ok: false, detail: target.message });
    }
    const { hostname, port, tls } = target.stream;
    const where = hostname.includes(":") ? `[${hostname}]:${port}` : `${hostname}:${port}`;
    return Promise.resolve({
      ok: true,
      detail: `sends logs to ${where} over ${tls ? "TLS" : "plain TCP"}`
    });
  }
  /**
   * Writes one batch of log records.
   *
   * @param batch - One records document.
   * @returns `failed` for settings that cannot work, a batch in another
   *   encoding or a receiver the host refused; `retry` for a connection
   *   that failed or broke; `ok` once every message was written.
   */
  async logs(batch) {
    const target = this.target();
    if (target instanceof SettingsError) return { kind: "failed", value: target.message };
    const doc = recordsOf(batch);
    if (isOutcome(doc)) return doc;
    if (doc.records.length === 0) return { kind: "ok" };
    const frames = doc.records.map(
      (record) => syslogFrame(syslogLine(record, doc.resource, target.options))
    );
    return await sendStream(_ObservabilityDestination.connect, target.stream, concat(frames));
  }
};
var SyslogPlugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "Syslog" };
  }
};
export {
  ObservabilityDestination,
  SyslogPlugin as default
};
