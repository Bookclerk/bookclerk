// src/index.ts
import {
  BookclerkEntrypoint,
  StorageEntrypoint,
  streamCopy
} from "@bookclerk/plugin-sdk/workerd";

// src/destination.ts
import {
  FEATURE_SCALAR_LIMITS,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STREAMS,
  ObjectStoreDestination,
  PluginError as PluginError5,
  QueueFeed
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/aws-credentials.ts
import { PluginError as PluginError2 } from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/body.ts
import { PluginError } from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/hash.ts
var HEX_DIGITS = "0123456789abcdef";
var ENCODER = new TextEncoder();
function hex(bytes) {
  let out = "";
  for (const byte of bytes) {
    out += HEX_DIGITS.charAt(byte >> 4) + HEX_DIGITS.charAt(byte & 15);
  }
  return out;
}
function fnv1a64Hex(text3) {
  const prime = 0x100000001b3n;
  const mask = 0xffffffffffffffffn;
  let hash = 0xcbf29ce484222325n;
  for (const byte of ENCODER.encode(text3)) {
    hash = (hash ^ BigInt(byte)) * prime & mask;
  }
  return hash.toString(16).padStart(16, "0");
}
function parseSha256Hex(text3) {
  const trimmed = text3.trim();
  if (!/^[0-9a-fA-F]{64}$/.test(trimmed)) return null;
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = Number.parseInt(trimmed.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}
function bytesOf(input) {
  if (typeof input === "string") return ENCODER.encode(input);
  const copy = new Uint8Array(input.length);
  copy.set(input);
  return copy;
}
async function sha256Hex(input) {
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytesOf(input))));
}
async function hmacSha256(key, message) {
  const imported = await crypto.subtle.importKey(
    "raw",
    bytesOf(key),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"]
  );
  return new Uint8Array(await crypto.subtle.sign("HMAC", imported, bytesOf(message)));
}
var Sha256Stream = class {
  /** The digest stream's writer. */
  #writer;
  /** The digest, once the stream closes. */
  #digest;
  /** Opens a digest. */
  constructor() {
    const Digest = crypto.DigestStream;
    if (Digest === void 0) throw new Error("crypto.DigestStream is not available");
    const stream = new Digest("SHA-256");
    this.#writer = stream.getWriter();
    this.#digest = stream.digest;
  }
  /**
   * Feeds the next bytes.
   *
   * @param bytes - The bytes, in order.
   * @returns Resolves once they are taken.
   */
  async update(bytes) {
    if (bytes.length > 0) await this.#writer.write(bytes);
  }
  /**
   * Ends the input.
   *
   * @returns The digest, as lower-case hex.
   */
  async finish() {
    await this.#writer.close();
    return hex(new Uint8Array(await this.#digest));
  }
};

// node_modules/@bookclerk/bucket-store/src/body.ts
var BODY_IDLE_MS = 6e4;
function remote(what, detail) {
  const text3 = detail instanceof Error ? detail.message : String(detail);
  return PluginError.fromWire("internal", `object store ${what}: ${text3}`);
}
async function nextChunk(reader, what) {
  let timer;
  const stall = new Promise((_, reject) => {
    timer = setTimeout(() => {
      reject(remote(what, "the reply stalled"));
    }, BODY_IDLE_MS);
  });
  try {
    return await Promise.race([reader.read(), stall]);
  } finally {
    clearTimeout(timer);
  }
}
async function readReply(reply, limit) {
  if (reply.body === null) return new Uint8Array(0);
  const reader = reply.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    for (; ; ) {
      const { done, value } = await nextChunk(reader, "reply");
      if (done) break;
      const room = limit + 1 - total;
      const take = value.length > room ? value.subarray(0, room) : value;
      chunks.push(take);
      total += take.length;
      if (total > limit) {
        await reader.cancel().catch(() => void 0);
        break;
      }
    }
  } finally {
    reader.releaseLock();
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return out;
}
async function readPart(source, size) {
  const part = new Uint8Array(size);
  let filled = 0;
  while (filled < size) {
    if (source.carry.length === 0) {
      const { done, value } = await source.reader.read();
      if (done) break;
      source.carry = value;
      continue;
    }
    const take = Math.min(size - filled, source.carry.length);
    part.set(source.carry.subarray(0, take), filled);
    source.carry = source.carry.subarray(take);
    filled += take;
  }
  return filled === size ? part : part.slice(0, filled);
}
var BodyTally = class {
  /** Bytes seen. */
  total = 0;
  /** SHA-256 of the bytes seen. */
  #hasher = new Sha256Stream();
  /** Declared length, when there is one. */
  #expected;
  /** The most bytes an upload may hold. */
  #cap;
  /**
   * Starts a tally.
   *
   * @param expected - The declared length.
   * @param cap - The largest object the store can write.
   */
  constructor(expected, cap) {
    this.#expected = expected;
    this.#cap = cap;
  }
  /**
   * Adds the next bytes.
   *
   * @param bytes - The bytes.
   * @returns Resolves once hashed.
   * @throws {PluginError} When the body outgrows its declared length or the
   *   largest object.
   */
  async take(bytes) {
    const next = this.total + bytes.length;
    if (this.#expected !== void 0 && next > this.#expected) {
      throw PluginError.fromWire(
        "internal",
        `integrity: upload exceeded declared length ${this.#expected}`
      );
    }
    if (next > this.#cap) {
      throw PluginError.fromWire("payload_too_large", `upload exceeded ${this.#cap} bytes`);
    }
    await this.#hasher.update(bytes);
    this.total = next;
  }
  /**
   * Checks the whole body against the declared length and digest.
   *
   * @param expectedSha - The declared SHA-256, as hex.
   * @returns The body's SHA-256, as hex.
   * @throws {PluginError} When the body differs from what was declared.
   */
  async finish(expectedSha) {
    const digest = await this.#hasher.finish();
    if (expectedSha !== void 0 && expectedSha !== digest) {
      throw PluginError.fromWire("internal", "integrity: upload sha256 does not match the body");
    }
    if (this.#expected !== void 0 && this.total !== this.#expected) {
      throw PluginError.fromWire(
        "internal",
        `integrity: upload body was ${this.total} bytes, declared ${this.#expected}`
      );
    }
    return digest;
  }
};
function sizedBody(body2, expected) {
  if (expected === 0) {
    if (body2 !== null) void body2.cancel().catch(() => void 0);
    return new Blob([]).stream();
  }
  const reader = body2?.getReader();
  let read = 0;
  return new ReadableStream({
    async pull(controller) {
      if (reader === void 0) {
        controller.error(remote("download", "the reply has no body"));
        return;
      }
      const { done, value } = await nextChunk(reader, "download");
      if (done) {
        if (read < expected) {
          controller.error(remote("download", "the download ended before its Content-Length"));
        } else {
          controller.close();
        }
        return;
      }
      const room = expected - read;
      const take = value.length > room ? value.subarray(0, room) : value;
      read += take.length;
      if (take.length > 0) controller.enqueue(take);
      if (read >= expected) {
        await reader.cancel().catch(() => void 0);
        controller.close();
      }
    },
    async cancel(reason) {
      await reader?.cancel(reason).catch(() => void 0);
    }
  });
}
async function discard(body2) {
  if (body2 !== null) await body2.cancel().catch(() => void 0);
}

// node_modules/@bookclerk/bucket-store/src/aws-config.ts
var MAX_INI_BYTES = 64 * 1024;
var MAX_INI_SECTIONS = 256;
var MAX_INI_KEYS = 256;
var MAX_INSTANCE_REPLY_BYTES = 16 * 1024;
var MAX_ACCESS_KEY_ID_CHARS = 128;
var MAX_SECRET_KEY_CHARS = 256;
var MAX_SESSION_TOKEN_CHARS = 8192;
var MAX_PROFILE_CHARS = 128;
var AwsConfigError = class extends Error {
  /** What went wrong. */
  kind;
  /**
   * An error.
   *
   * @param kind - What went wrong.
   * @param message - Detail for the operator (never a secret).
   */
  constructor(kind, message) {
    super(message);
    this.kind = kind;
    this.name = "AwsConfigError";
  }
};
function headerToken(value, max) {
  return value.length > 0 && value.length <= max && /^[\x21-\x7e]+$/.test(value);
}
function checkedKey(accessKeyId, secretAccessKey, sessionToken) {
  if (!headerToken(accessKeyId, MAX_ACCESS_KEY_ID_CHARS)) {
    throw new AwsConfigError("bad_key", "the access key id is empty or not a valid header value");
  }
  if (!headerToken(secretAccessKey, MAX_SECRET_KEY_CHARS)) {
    throw new AwsConfigError("bad_key", "the secret access key is empty or too long");
  }
  const key = { accessKeyId, secretAccessKey };
  if (sessionToken !== void 0 && sessionToken !== "") {
    if (!headerToken(sessionToken, MAX_SESSION_TOKEN_CHARS)) {
      throw new AwsConfigError("bad_key", "the session token is too long or not a header value");
    }
    key.sessionToken = sessionToken;
  }
  return key;
}
function parseIni(text3) {
  if (text3.length > MAX_INI_BYTES) {
    throw new AwsConfigError("too_large", `the file is over ${MAX_INI_BYTES} bytes`);
  }
  const out = /* @__PURE__ */ new Map();
  let section = null;
  let keyIndent = null;
  let lineNumber = 0;
  for (const raw of text3.split(/\r?\n/)) {
    lineNumber++;
    const line = raw.replace(/^﻿/, "");
    const trimmed = line.trim();
    if (trimmed === "" || trimmed.startsWith("#") || trimmed.startsWith(";")) continue;
    const indent = /^[ \t]*/.exec(line)?.[0].length ?? 0;
    if (keyIndent !== null && indent > keyIndent) {
      continue;
    }
    if (trimmed.startsWith("[")) {
      const close = trimmed.indexOf("]");
      const rest = close < 0 ? "" : trimmed.slice(close + 1).trim();
      if (close < 0 || rest !== "" && !rest.startsWith("#") && !rest.startsWith(";")) {
        throw new AwsConfigError("malformed", `line ${lineNumber}: unclosed section header`);
      }
      const name = trimmed.slice(1, close).trim().replace(/\s+/g, " ");
      if (name === "") throw new AwsConfigError("malformed", `line ${lineNumber}: empty section`);
      let found = out.get(name);
      if (found === void 0) {
        if (out.size >= MAX_INI_SECTIONS) {
          throw new AwsConfigError("too_large", `more than ${MAX_INI_SECTIONS} sections`);
        }
        found = /* @__PURE__ */ new Map();
        out.set(name, found);
      }
      section = found;
      keyIndent = null;
      continue;
    }
    const eq = trimmed.indexOf("=");
    if (eq <= 0) throw new AwsConfigError("malformed", `line ${lineNumber}: expected key = value`);
    if (section === null) continue;
    keyIndent = indent;
    const key = trimmed.slice(0, eq).trim().toLowerCase();
    let value = trimmed.slice(eq + 1).trim();
    const comment = value.search(/[ \t][#;]/);
    if (comment >= 0) value = value.slice(0, comment).trim();
    if (key === "") throw new AwsConfigError("malformed", `line ${lineNumber}: empty key`);
    if (!section.has(key) && section.size >= MAX_INI_KEYS) {
      throw new AwsConfigError("too_large", `a section has more than ${MAX_INI_KEYS} keys`);
    }
    section.set(key, value);
  }
  return out;
}
function isProfileName(name) {
  return name.length > 0 && name.length <= MAX_PROFILE_CHARS && name === name.trim() && /^[\x20-\x7e]+$/.test(name) && !/[[\]]/.test(name);
}
var ROLE_KEYS = ["role_arn", "source_profile", "credential_source"];
var SSO_KEYS = ["sso_session", "sso_start_url", "sso_account_id", "sso_role_name"];
function resolveProfile(credentials, config, profile) {
  const fromCredentials = credentials?.get(profile);
  const fromConfig = config?.get(profile === "default" ? "default" : `profile ${profile}`) ?? (profile === "default" ? config?.get("profile default") : void 0);
  if (fromCredentials === void 0 && fromConfig === void 0) return { kind: "missing" };
  const sections = [fromCredentials, fromConfig].filter(
    (s) => s !== void 0
  );
  const read = (key) => {
    for (const section of sections) {
      const value = section.get(key);
      if (value !== void 0 && value !== "") return value;
    }
    return void 0;
  };
  if (ROLE_KEYS.some((key) => read(key) !== void 0)) {
    return { kind: "unsupported", what: "assuming a role (role_arn)" };
  }
  if (SSO_KEYS.some((key) => read(key) !== void 0)) {
    return { kind: "unsupported", what: "IAM Identity Center (SSO)" };
  }
  if (read("web_identity_token_file") !== void 0) {
    return { kind: "unsupported", what: "a web identity token" };
  }
  const id = read("aws_access_key_id");
  const secret = read("aws_secret_access_key");
  if (id !== void 0 && secret !== void 0) {
    return { kind: "key", key: checkedKey(id, secret, read("aws_session_token")) };
  }
  if (id !== void 0 || secret !== void 0) {
    throw new AwsConfigError(
      "malformed",
      `profile ${profile} has only one of aws_access_key_id and aws_secret_access_key`
    );
  }
  if (read("credential_process") !== void 0) {
    return { kind: "unsupported", what: "credential_process" };
  }
  return { kind: "noKey" };
}
function parseInstanceCredentials(bytes) {
  if (bytes.length > MAX_INSTANCE_REPLY_BYTES) {
    throw new AwsConfigError("too_large", `the reply is over ${MAX_INSTANCE_REPLY_BYTES} bytes`);
  }
  let value;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    throw new AwsConfigError("malformed", "the credentials reply is not JSON");
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new AwsConfigError("malformed", "the credentials reply is not an object");
  }
  const record = value;
  const code = record["Code"];
  if (code !== void 0 && code !== "Success") {
    throw new AwsConfigError(
      "malformed",
      `the credentials reply says ${typeof code === "string" ? code.slice(0, 64) : "not Success"}`
    );
  }
  const text3 = (name) => {
    const field = record[name];
    if (typeof field !== "string") {
      throw new AwsConfigError("malformed", `the credentials reply has no ${name}`);
    }
    return field;
  };
  const key = checkedKey(text3("AccessKeyId"), text3("SecretAccessKey"), text3("Token"));
  const expires = Date.parse(text3("Expiration"));
  if (!Number.isFinite(expires) || expires <= 0) {
    throw new AwsConfigError("malformed", "the credentials reply has an unreadable Expiration");
  }
  key.expiresAtMs = expires;
  return key;
}
function parseRoleList(text3) {
  if (text3.length > MAX_INSTANCE_REPLY_BYTES) {
    throw new AwsConfigError("too_large", `the reply is over ${MAX_INSTANCE_REPLY_BYTES} bytes`);
  }
  const role = text3.split(/\r?\n/).map((line) => line.trim()).find((line) => line !== "");
  if (role === void 0 || !/^[A-Za-z0-9+=,.@_-]{1,64}$/.test(role)) {
    throw new AwsConfigError("malformed", "the instance has no usable IAM role");
  }
  return role;
}

// node_modules/@bookclerk/bucket-store/src/aws-credentials.ts
var IMDS_ORIGIN = "http://169.254.169.254";
var ECS_ORIGIN = "http://169.254.170.2";
var REFRESH_BEFORE_MS = 5 * 60 * 1e3;
var METADATA_DEADLINE_MS = 2e3;
var IMDS_TOKEN_TTL_SECONDS = 21600;
var CREDENTIALS_FILE = "~/.aws/credentials";
var CONFIG_FILE = "~/.aws/config";
function labelled(label, err) {
  return err instanceof PluginError2 ? PluginError2.fromWire(err.wireCode, `${label}: ${err.message}`, err.detailsText) : err;
}
var invalid = (message) => PluginError2.fromWire("invalid_params", message);
function text(value) {
  const trimmed = value?.trim();
  return trimmed === void 0 || trimmed === "" ? void 0 : trimmed;
}
function keyFrom(source, id, secret, token2) {
  try {
    return checkedKey(id, secret, token2);
  } catch (err) {
    if (err instanceof AwsConfigError) throw invalid(`${source}: ${err.message}`);
    throw err;
  }
}
function iniFile(files, name) {
  const contents = files[name];
  if (contents === void 0) return null;
  try {
    return parseIni(contents);
  } catch (err) {
    if (err instanceof AwsConfigError) throw invalid(`${name}: ${err.message}`);
    throw err;
  }
}
async function call(fetcher, url, init, what) {
  const signal = AbortSignal.timeout(METADATA_DEADLINE_MS);
  try {
    return await fetcher(url, { ...init, signal, redirect: "manual" });
  } catch (err) {
    throw PluginError2.fromWire(
      "unavailable",
      `${what}: ${signal.aborted ? "no reply before the deadline" : String(err)}`
    );
  }
}
async function body(reply, what) {
  let bytes;
  try {
    bytes = await readReply(reply, MAX_INSTANCE_REPLY_BYTES);
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    throw PluginError2.fromWire("unavailable", `${what}: the reply broke off (${reason})`);
  }
  if (!reply.ok) {
    throw PluginError2.fromWire("unavailable", `${what}: HTTP ${reply.status}`);
  }
  return bytes;
}
function instanceKey(bytes, what) {
  try {
    return parseInstanceCredentials(bytes);
  } catch (err) {
    throw PluginError2.fromWire(
      "unavailable",
      `${what}: ${err instanceof Error ? err.message : String(err)}`
    );
  }
}
function containerCredentialsUrl(env) {
  const relative = text(env["AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"]);
  if (relative !== void 0) {
    if (!relative.startsWith("/") || relative.startsWith("//") || /[\s#]/.test(relative)) {
      throw invalid("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI must be a path");
    }
    return `${ECS_ORIGIN}${relative}`;
  }
  const full = text(env["AWS_CONTAINER_CREDENTIALS_FULL_URI"]);
  if (full === void 0) return null;
  let url;
  try {
    url = new URL(full);
  } catch {
    throw invalid("AWS_CONTAINER_CREDENTIALS_FULL_URI is not a URL");
  }
  if (url.origin !== ECS_ORIGIN || url.username !== "" || url.password !== "") {
    throw invalid(`AWS_CONTAINER_CREDENTIALS_FULL_URI must be on ${ECS_ORIGIN}`);
  }
  return url.toString();
}
function pick(inputs) {
  const { secrets, hostEnv, hostFiles } = inputs;
  const ownId = text(secrets["access_key_id"]);
  const ownSecret = text(secrets["secret_access_key"]);
  if (ownId !== void 0 || ownSecret !== void 0) {
    if (ownId === void 0 || ownSecret === void 0) {
      throw invalid("set both the access key id and the secret access key, or neither");
    }
    const key = keyFrom("access key", ownId, ownSecret, text(secrets["session_token"]));
    return () => Promise.resolve(key);
  }
  const envId = text(hostEnv["AWS_ACCESS_KEY_ID"]);
  const envSecret = text(hostEnv["AWS_SECRET_ACCESS_KEY"]);
  if (envId !== void 0 && envSecret !== void 0) {
    const key = keyFrom("AWS_ACCESS_KEY_ID", envId, envSecret, text(hostEnv["AWS_SESSION_TOKEN"]));
    return () => Promise.resolve(key);
  }
  const named = text(hostEnv["AWS_PROFILE"]);
  if (named !== void 0 && !isProfileName(named))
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
      if (named !== void 0) {
        throw invalid(`AWS_PROFILE names ${profile}, which no approved ~/.aws file has`);
      }
      break;
    case "noKey":
      if (named !== void 0) {
        throw invalid(`profile ${profile} has no access key, role or other credentials`);
      }
      break;
  }
  const container = containerCredentialsUrl(hostEnv);
  if (container !== null) {
    const token2 = text(hostEnv["AWS_CONTAINER_AUTHORIZATION_TOKEN"]);
    if (token2 !== void 0 && !/^[\x20-\x7e]{1,4096}$/.test(token2)) {
      throw invalid("AWS_CONTAINER_AUTHORIZATION_TOKEN is not a header value");
    }
    return async () => {
      const headers = {};
      if (token2 !== void 0) headers["authorization"] = token2;
      const reply = await call(inputs.fetch, container, { headers }, "container credentials");
      return instanceKey(await body(reply, "container credentials"), "container credentials");
    };
  }
  if (text(hostEnv["AWS_EC2_METADATA_DISABLED"])?.toLowerCase() === "true") {
    throw invalid(
      "no AWS credentials: set an access key, or approve the AWS variables or ~/.aws files the host shares"
    );
  }
  return () => imdsKey(inputs.fetch);
}
async function imdsKey(fetcher) {
  const what = "instance metadata";
  let tokenReply;
  try {
    tokenReply = await call(
      fetcher,
      `${IMDS_ORIGIN}/latest/api/token`,
      {
        method: "PUT",
        headers: { "x-aws-ec2-metadata-token-ttl-seconds": String(IMDS_TOKEN_TTL_SECONDS) }
      },
      what
    );
  } catch (err) {
    throw invalid(
      `no AWS credentials: set an access key, approve the AWS variables or ~/.aws files the host shares, or run on an instance with a role (${err instanceof Error ? err.message : String(err)})`
    );
  }
  const token2 = new TextDecoder().decode(await body(tokenReply, what)).trim();
  if (!/^[\x21-\x7e]{1,4096}$/.test(token2)) {
    throw PluginError2.fromWire("unavailable", `${what}: unusable session token`);
  }
  const headers = { "x-aws-ec2-metadata-token": token2 };
  const base = `${IMDS_ORIGIN}/latest/meta-data/iam/security-credentials/`;
  const listed = await call(fetcher, base, { headers }, what);
  if (listed.status === 404) {
    await listed.body?.cancel();
    throw invalid("no AWS credentials: the instance has no IAM role");
  }
  let role;
  try {
    role = parseRoleList(new TextDecoder().decode(await body(listed, what)));
  } catch (err) {
    if (err instanceof AwsConfigError) throw invalid(`${what}: ${err.message}`);
    throw err;
  }
  const reply = await call(fetcher, `${base}${encodeURIComponent(role)}`, { headers }, what);
  return instanceKey(await body(reply, what), what);
}
function credentialChain(inputs) {
  let pickedKey;
  try {
    pickedKey = pick(inputs);
  } catch (err) {
    throw labelled(inputs.label, err);
  }
  const fetchKey = () => pickedKey().catch((err) => {
    throw labelled(inputs.label, err);
  });
  const now = inputs.now ?? Date.now;
  let cached = null;
  let pending = null;
  return async () => {
    const fresh = cached !== null && (cached.expiresAtMs === void 0 || cached.expiresAtMs - REFRESH_BEFORE_MS > now());
    if (!fresh) {
      pending ??= fetchKey().finally(() => {
        pending = null;
      });
      cached = await pending;
    }
    const key = cached;
    const out = {
      accessKeyId: key.accessKeyId,
      secretAccessKey: key.secretAccessKey
    };
    if (key.sessionToken !== void 0) out.sessionToken = key.sessionToken;
    return out;
  };
}

// src/s3-events.ts
var MAX_EVENT_MESSAGE_BYTES = 1024 * 1024;
var MAX_EVENT_RECORDS = 256;
var MAX_EVENT_KEY_BYTES = 1024;
var MAX_RECEIVE_REPLY_BYTES = 24 * 1024 * 1024;
var MAX_RECEIVE_MESSAGES = 10;
var MAX_RECEIPT_BYTES = 4096;
var MAX_SQS_ERROR_CHARS = 512;
var STRICT_UTF8 = new TextDecoder("utf-8", { fatal: true });
var ENCODER2 = new TextEncoder();
var EventParseError = class extends Error {
  /** Why. */
  kind;
  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param message - Detail.
   */
  constructor(kind, message) {
    super(message);
    this.name = "EventParseError";
    this.kind = kind;
  }
};
var ReceiveReplyError = class extends Error {
  /** Why. */
  kind;
  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param message - Detail.
   */
  constructor(kind, message) {
    super(message);
    this.name = "ReceiveReplyError";
    this.kind = kind;
  }
};
function isObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function json(bytes) {
  try {
    return JSON.parse(STRICT_UTF8.decode(bytes));
  } catch {
    return void 0;
  }
}
function required(object, name) {
  const value = object[name];
  if (typeof value !== "string") throw new EventParseError("malformed", `${name} is not a string`);
  return value;
}
function optional(object, name) {
  const value = object[name];
  if (value === void 0 || value === null) return null;
  if (typeof value !== "string") throw new EventParseError("malformed", `${name} is not a string`);
  return value;
}
function optionalSize(object, name) {
  const value = object[name];
  if (value === void 0 || value === null) return null;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new EventParseError("malformed", `${name} is not a byte count`);
  }
  return value;
}
function child(object, name) {
  const value = object[name];
  if (!isObject(value)) throw new EventParseError("malformed", `${name} is not an object`);
  return value;
}
function quotedEtag(etag) {
  return etag.length >= 2 && etag.startsWith('"') && etag.endsWith('"') ? etag : `"${etag}"`;
}
function eventFor(fullKey, effect, scope, fields, time, sequencer) {
  if (!fullKey.startsWith(scope.prefix)) return null;
  const key = fullKey.slice(scope.prefix.length);
  if (key === "") return null;
  let change;
  switch (effect) {
    case "ignored":
      return null;
    case "removed":
      change = { key, kind: "removed" };
      break;
    case "changed":
      change = { key, kind: "changed" };
      break;
    case "upserted": {
      change = { key, kind: "upserted" };
      if (fields.size !== null) {
        const info = { key, size: fields.size };
        if (fields.etag !== null && fields.etag !== "") {
          info.etag = quotedEtag(fields.etag);
          info.signature = info.etag;
        }
        if (fields.versionId !== null && fields.versionId !== "") info.versionId = fields.versionId;
        change.info = info;
      }
      break;
    }
  }
  return { change, time, sequencer };
}
function recordEffect(eventName, versionId) {
  const name = eventName.startsWith("s3:") ? eventName.slice(3) : eventName;
  const colon = name.indexOf(":");
  const family = colon < 0 ? name : name.slice(0, colon);
  const action = colon < 0 ? "" : name.slice(colon + 1);
  const versioned = versionId !== null && versionId !== "";
  if (family === "ObjectCreated") {
    if (["Put", "Post", "Copy", "CompleteMultipartUpload"].includes(action)) return "upserted";
    return "changed";
  }
  if (family === "ObjectRemoved" || family === "LifecycleExpiration") {
    if (action === "DeleteMarkerCreated") return "removed";
    if (action === "Delete") return versioned ? "changed" : "removed";
    return "changed";
  }
  if ([
    "ObjectTagging",
    "ObjectAcl",
    "LifecycleTransition",
    "IntelligentTiering",
    "ObjectAccessed",
    "s3"
  ].includes(family)) {
    return "ignored";
  }
  return "changed";
}
function bridgeEffect(detailType, deletionType, versionId) {
  switch (detailType) {
    case "Object Created":
      return "upserted";
    case "Object Deleted":
      return deletionType === "Permanently Deleted" && versionId !== null && versionId !== "" ? "changed" : "removed";
    case "Object Tags Added":
    case "Object Tags Deleted":
    case "Object ACL Updated":
    case "Object Storage Class Changed":
    case "Object Access Tier Changed":
    case "Object Restore Initiated":
    case "Object Restore Expired":
      return "ignored";
    default:
      return "changed";
  }
}
function hexValue(byte) {
  if (byte === void 0) return null;
  if (byte >= 48 && byte <= 57) return byte - 48;
  if (byte >= 97 && byte <= 102) return byte - 97 + 10;
  if (byte >= 65 && byte <= 70) return byte - 65 + 10;
  return null;
}
function decodeFormBytes(encoded) {
  const input = ENCODER2.encode(encoded);
  const out = [];
  let clean2 = true;
  let i = 0;
  while (i < input.length) {
    const byte = input[i];
    if (byte === 43) {
      out.push(32);
      i += 1;
    } else if (byte === 37) {
      const hi = hexValue(input[i + 1]);
      const lo = hexValue(input[i + 2]);
      if (hi !== null && lo !== null) {
        out.push(hi << 4 | lo);
        i += 3;
      } else {
        clean2 = false;
        out.push(37);
        i += 1;
      }
    } else {
      out.push(byte);
      i += 1;
    }
  }
  return { bytes: Uint8Array.from(out), clean: clean2 };
}
function startsWithBytes(bytes, prefix) {
  if (prefix.length > bytes.length) return false;
  for (let i = 0; i < prefix.length; i++) if (bytes[i] !== prefix[i]) return false;
  return true;
}
function validKey(bytes, clean2) {
  if (!clean2 || bytes.length > MAX_EVENT_KEY_BYTES || bytes.includes(0)) {
    throw new EventParseError("bad_key", "notification record has an unreadable key");
  }
  try {
    return STRICT_UTF8.decode(bytes);
  } catch {
    throw new EventParseError("bad_key", "notification record has an unreadable key");
  }
}
function recordsEvents(records, scope) {
  if (!Array.isArray(records)) throw new EventParseError("malformed", "Records is not a list");
  const read = records.map((value) => {
    if (!isObject(value)) throw new EventParseError("malformed", "a record is not an object");
    const s3 = child(value, "s3");
    const object = child(s3, "object");
    return {
      eventName: required(value, "eventName"),
      eventTime: optional(value, "eventTime"),
      bucket: required(child(s3, "bucket"), "name"),
      key: required(object, "key"),
      fields: {
        size: optionalSize(object, "size"),
        etag: optional(object, "eTag"),
        versionId: optional(object, "versionId")
      },
      sequencer: optional(object, "sequencer")
    };
  });
  if (read.length > MAX_EVENT_RECORDS) {
    throw new EventParseError("too_many_records", `more than ${MAX_EVENT_RECORDS} records`);
  }
  const prefix = ENCODER2.encode(scope.prefix);
  const out = [];
  for (const record of read) {
    if (record.bucket !== scope.bucket) continue;
    const { bytes, clean: clean2 } = decodeFormBytes(record.key);
    if (!startsWithBytes(bytes, prefix)) continue;
    const key = validKey(bytes, clean2);
    const event = eventFor(
      key,
      recordEffect(record.eventName, record.fields.versionId),
      scope,
      record.fields,
      record.eventTime,
      record.sequencer
    );
    if (event !== null) out.push(event);
  }
  return out;
}
function bridgeEvents(event, scope) {
  const detailType = required(event, "detail-type");
  const time = optional(event, "time");
  const detail = child(event, "detail");
  const deletionType = optional(detail, "deletion-type");
  const bucket = required(child(detail, "bucket"), "name");
  const object = child(detail, "object");
  const key = required(object, "key");
  const fields = {
    size: optionalSize(object, "size"),
    etag: optional(object, "etag"),
    versionId: optional(object, "version-id")
  };
  const sequencer = optional(object, "sequencer");
  if (bucket !== scope.bucket || !key.startsWith(scope.prefix)) return [];
  if (ENCODER2.encode(key).length > MAX_EVENT_KEY_BYTES || key.includes("\0")) {
    throw new EventParseError("bad_key", "notification record has an unreadable key");
  }
  const parsed = eventFor(
    key,
    bridgeEffect(detailType, deletionType, fields.versionId),
    scope,
    fields,
    time,
    sequencer
  );
  return parsed === null ? [] : [parsed];
}
function parseAtDepth(body2, scope, depth) {
  if (body2.length > MAX_EVENT_MESSAGE_BYTES) {
    throw new EventParseError(
      "too_large",
      `notification message is over ${MAX_EVENT_MESSAGE_BYTES} bytes`
    );
  }
  const value = json(body2);
  if (value === void 0) throw new EventParseError("malformed", "the message is not JSON");
  if (!isObject(value)) throw new EventParseError("malformed", "not a JSON object");
  const member = (name) => value[name] === null ? void 0 : value[name];
  if (member("Records") !== void 0) return recordsEvents(value["Records"], scope);
  const event = member("Event");
  if (event !== void 0) {
    if (event === "s3:TestEvent") return [];
    throw new EventParseError("malformed", "unknown S3 message");
  }
  const kind = member("Type");
  if (kind !== void 0) {
    if (kind !== "Notification" || depth > 0) {
      throw new EventParseError("malformed", "unexpected SNS message");
    }
    return parseAtDepth(ENCODER2.encode(required(value, "Message")), scope, depth + 1);
  }
  if (member("source") === "aws.s3") return bridgeEvents(value, scope);
  throw new EventParseError("malformed", "not an S3 event");
}
function parseS3Event(body2, scope) {
  return parseAtDepth(body2, scope, 0);
}
function parseReceiveReply(reply) {
  if (reply.length > MAX_RECEIVE_REPLY_BYTES) {
    throw new ReceiveReplyError(
      "too_large",
      `receive reply is over ${MAX_RECEIVE_REPLY_BYTES} bytes`
    );
  }
  const value = json(reply);
  if (!isObject(value))
    throw new ReceiveReplyError("malformed", "receive reply is not a JSON object");
  const listed = value["Messages"];
  if (listed === void 0 || listed === null) return [];
  if (!Array.isArray(listed)) throw new ReceiveReplyError("malformed", "Messages is not a list");
  if (listed.length > MAX_RECEIVE_MESSAGES) {
    throw new ReceiveReplyError(
      "too_many_messages",
      `receive reply lists more than ${MAX_RECEIVE_MESSAGES} messages`
    );
  }
  return listed.map((message) => {
    if (!isObject(message)) throw new ReceiveReplyError("malformed", "a message is not an object");
    const body2 = message["Body"];
    const receipt = message["ReceiptHandle"];
    if (typeof body2 !== "string" || typeof receipt !== "string") {
      throw new ReceiveReplyError("malformed", "a message has no body or receipt handle");
    }
    if (receipt === "" || ENCODER2.encode(receipt).length > MAX_RECEIPT_BYTES || !/^[\x21-\x7e]+$/.test(receipt)) {
      throw new ReceiveReplyError("malformed", "bad receipt handle");
    }
    return { body: ENCODER2.encode(body2), receipt };
  });
}
function sqsErrorText(reply) {
  const value = json(reply.length > MAX_RECEIVE_REPLY_BYTES ? new Uint8Array(0) : reply);
  if (!isObject(value)) return "";
  const type = value["__type"];
  const message = value["message"] ?? value["Message"];
  const code = typeof type === "string" ? type.split("#").pop() ?? "" : "";
  const text3 = typeof message === "string" ? message : "";
  const said = code === "" ? text3 : text3 === "" ? code : `${code}: ${text3}`;
  return Array.from(said.replace(/[\u0000-\u001f\u007f]/g, " ")).slice(0, MAX_SQS_ERROR_CHARS).join("");
}

// src/sqs.ts
import {
  PluginError as PluginError3,
  QUEUE_LEASE_MS
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/sigv4.ts
var EMPTY_SHA256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
var ENCODER3 = new TextEncoder();
function percent(byte) {
  return `%${byte.toString(16).toUpperCase().padStart(2, "0")}`;
}
function uriEncode(text3, keepSlash) {
  let out = "";
  for (const byte of ENCODER3.encode(text3)) {
    const unreserved = byte >= 65 && byte <= 90 || byte >= 97 && byte <= 122 || byte >= 48 && byte <= 57 || byte === 45 || byte === 46 || byte === 95 || byte === 126;
    if (unreserved || keepSlash && byte === 47) out += String.fromCharCode(byte);
    else out += percent(byte);
  }
  return out;
}
function objectPath(bucket, key) {
  return key === "" ? `/${uriEncode(bucket, false)}` : `/${uriEncode(bucket, false)}/${uriEncode(key, true)}`;
}
function canonicalQuery(url) {
  const pairs = [];
  for (const [name, value] of url.searchParams) {
    pairs.push([uriEncode(name, false), uriEncode(value, false)]);
  }
  pairs.sort(
    (a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0
  );
  return pairs.map(([name, value]) => `${name}=${value}`).join("&");
}
function amzDate(now) {
  return now.toISOString().replace(/[-:]/g, "").replace(/\.\d{3}/, "");
}
function canonicalRequest(input, headers) {
  const names = Object.keys(headers).sort();
  const lines = names.map(
    (name) => `${name}:${(headers[name] ?? "").trim().replace(/ +/g, " ")}
`
  );
  const signedHeaders = names.join(";");
  const request = [
    input.method,
    // The URL keeps the path exactly as built (already encoded once).
    input.url.pathname,
    canonicalQuery(input.url),
    lines.join(""),
    signedHeaders,
    input.payloadSha256
  ].join("\n");
  return { request, signedHeaders };
}
async function signRequest(input, credentials) {
  const date = amzDate(input.now);
  const day = date.slice(0, 8);
  const headers = {};
  for (const [name, value] of Object.entries(input.headers)) headers[name.toLowerCase()] = value;
  headers["host"] = input.url.host;
  headers["x-amz-date"] = date;
  headers["x-amz-content-sha256"] = input.payloadSha256;
  if (credentials.sessionToken !== void 0 && credentials.sessionToken !== "") {
    headers["x-amz-security-token"] = credentials.sessionToken;
  }
  const service = input.service ?? "s3";
  const { request, signedHeaders } = canonicalRequest(input, headers);
  const scope = `${day}/${input.region}/${service}/aws4_request`;
  const toSign = ["AWS4-HMAC-SHA256", date, scope, await sha256Hex(request)].join("\n");
  let key = await hmacSha256(ENCODER3.encode(`AWS4${credentials.secretAccessKey}`), day);
  key = await hmacSha256(key, input.region);
  key = await hmacSha256(key, service);
  key = await hmacSha256(key, "aws4_request");
  const signature = hex(await hmacSha256(key, toSign));
  headers["authorization"] = `AWS4-HMAC-SHA256 Credential=${credentials.accessKeyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`;
  delete headers["host"];
  return headers;
}

// src/sqs.ts
var DEADLINE_MS = 6e4;
var RECEIVE_WAIT_SECONDS = 1;
var BATCH = 10;
function queueRegion(host) {
  let region = null;
  if (host.startsWith("sqs.")) {
    const rest = host.slice(4);
    if (rest.endsWith(".amazonaws.com")) region = rest.slice(0, -".amazonaws.com".length);
    else if (rest.endsWith(".amazonaws.com.cn"))
      region = rest.slice(0, -".amazonaws.com.cn".length);
  }
  if (region === null && host.endsWith(".queue.amazonaws.com")) {
    region = host.slice(0, -".queue.amazonaws.com".length);
  }
  return region !== null && /^[a-z0-9-]+$/.test(region) ? region : null;
}
function parseQueueUrl(url) {
  const invalid2 = (why) => PluginError3.fromWire("invalid_params", `notification queue URL ${why}`);
  if (!url.startsWith("https://")) throw invalid2("must start with https://");
  const rest = url.slice("https://".length);
  const slash = rest.indexOf("/");
  if (slash < 0) throw invalid2("needs an account and a queue name");
  const host = rest.slice(0, slash);
  const path = rest.slice(slash + 1);
  const region = queueRegion(host);
  if (region === null) {
    throw invalid2("must be an Amazon SQS queue (https://sqs.<region>.amazonaws.com/...)");
  }
  const split = path.indexOf("/");
  if (split < 0) throw invalid2("needs an account and a queue name");
  const account = path.slice(0, split);
  const name = path.slice(split + 1);
  if (!/^[0-9]{12}$/.test(account)) throw invalid2("needs a 12-digit account id");
  const base = name.endsWith(".fifo") ? name.slice(0, -5) : name;
  if (base === "" || name.length > 80 || !/^[A-Za-z0-9_-]+$/.test(base)) {
    throw invalid2("has an invalid queue name");
  }
  return { url, origin: `https://${host}`, region };
}
var SqsQueue = class {
  /** The queue. */
  #queue;
  /** Where the access key comes from. */
  #credentials;
  /** Sends requests. */
  #fetch;
  /** The clock requests are signed with. */
  #now;
  /**
   * A queue client. Nothing is sent until the first call.
   *
   * @param queue - The checked queue URL.
   * @param credentials - The access key source.
   * @param fetcher - How requests are sent.
   * @param now - The signing clock; the system clock when absent.
   */
  constructor(queue, credentials, fetcher, now) {
    this.#queue = queue;
    this.#credentials = credentials;
    this.#fetch = fetcher;
    this.#now = now ?? (() => /* @__PURE__ */ new Date());
  }
  /**
   * Signs and posts one call, and reads its reply.
   *
   * @param action - The SQS action, such as `ReceiveMessage`.
   * @param body - The JSON request.
   * @returns The reply body.
   */
  async #post(action, body2) {
    const payload = new TextEncoder().encode(JSON.stringify(body2));
    const url = new URL(`${this.#queue.origin}/`);
    const headers = await signRequest(
      {
        method: "POST",
        url,
        headers: {
          "content-type": "application/x-amz-json-1.0",
          "x-amz-target": `AmazonSQS.${action}`
        },
        payloadSha256: await sha256Hex(payload),
        region: this.#queue.region,
        service: "sqs",
        now: this.#now()
      },
      await this.#credentials()
    );
    const signal = AbortSignal.timeout(DEADLINE_MS);
    let reply;
    try {
      reply = await this.#fetch(url.toString(), {
        method: "POST",
        headers,
        body: payload,
        signal,
        redirect: "manual"
      });
    } catch (err) {
      throw PluginError3.fromWire(
        "unavailable",
        `notification queue ${action}: ${signal.aborted ? "no reply before the deadline" : String(err)}`
      );
    }
    const bytes = await readReply(reply, MAX_RECEIVE_REPLY_BYTES);
    if (reply.ok) return bytes;
    const detail = sqsErrorText(bytes);
    const code = reply.status === 401 || reply.status === 403 ? "forbidden" : reply.status >= 500 || reply.status === 429 ? "unavailable" : "internal";
    throw PluginError3.fromWire(
      code,
      `notification queue ${action}: HTTP ${reply.status}${detail === "" ? "" : ` ${detail}`}`
    );
  }
  /**
   * Leases up to `max` messages.
   *
   * @param max - Most messages.
   * @returns The messages; SQS reports no drops, so `missed` is false.
   */
  async receive(max) {
    const bytes = await this.#post("ReceiveMessage", {
      QueueUrl: this.#queue.url,
      MaxNumberOfMessages: Math.min(Math.max(max, 1), MAX_RECEIVE_MESSAGES),
      VisibilityTimeout: Math.floor(QUEUE_LEASE_MS / 1e3),
      WaitTimeSeconds: RECEIVE_WAIT_SECONDS
    });
    try {
      const messages = parseReceiveReply(bytes);
      return {
        messages: messages.map((message) => ({ body: message.body, receipt: message.receipt })),
        missed: false
      };
    } catch (err) {
      throw PluginError3.fromWire(
        "internal",
        `notification queue ReceiveMessage: ${err instanceof Error ? err.message : String(err)}`
      );
    }
  }
  /**
   * Sends one batch action per ten receipts. Entries SQS refuses (an
   * expired receipt) are let go: their messages come back, and the feed's
   * changes are hints, so a repeat is harmless.
   *
   * @param action - `DeleteMessageBatch` or `ChangeMessageVisibilityBatch`.
   * @param receipts - The receipts.
   * @param extra - Fields every entry carries.
   * @returns Resolves once sent.
   */
  async #batch(action, receipts, extra) {
    for (let start = 0; start < receipts.length; start += BATCH) {
      const entries = receipts.slice(start, start + BATCH).map((receipt, index) => ({ Id: String(index), ReceiptHandle: receipt, ...extra }));
      await this.#post(action, { QueueUrl: this.#queue.url, Entries: entries });
    }
  }
  /**
   * Deletes handled messages.
   *
   * @param receipts - Their receipt handles.
   * @returns Resolves once sent.
   */
  delete(receipts) {
    return this.#batch("DeleteMessageBatch", receipts, {});
  }
  /**
   * Makes messages visible again at once.
   *
   * @param receipts - Their receipt handles.
   * @returns Resolves once sent.
   */
  release(receipts) {
    return this.#batch("ChangeMessageVisibilityBatch", receipts, { VisibilityTimeout: 0 });
  }
};

// node_modules/@bookclerk/bucket-store/src/store.ts
import {
  PluginError as PluginError4
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/s3-xml.ts
var MAX_S3_REPLY_BYTES = 4 * 1024 * 1024;
var MAX_XML_DEPTH = 16;
var MAX_XML_ELEMENTS = 2e4;
var MAX_KEY_BYTES = 1024;
var MAX_TOKEN_BYTES = 2048;
var MAX_ERROR_TEXT_CHARS = 200;
var STRICT_UTF82 = new TextDecoder("utf-8", { fatal: true });
var ENCODER4 = new TextEncoder();
var S3ReplyError = class extends Error {
  /**
   * Creates the error.
   *
   * @param message - What was wrong.
   */
  constructor(message) {
    super(message);
    this.name = "S3ReplyError";
  }
};
function decodeEntities(raw) {
  if (!raw.includes("&")) return raw;
  return raw.replace(/&([^;&]{0,16});?/g, (whole, body2) => {
    if (!whole.endsWith(";")) throw new S3ReplyError("an entity is not terminated");
    switch (body2) {
      case "amp":
        return "&";
      case "lt":
        return "<";
      case "gt":
        return ">";
      case "quot":
        return '"';
      case "apos":
        return "'";
      default:
        break;
    }
    let code;
    if (/^#x[0-9a-fA-F]{1,6}$/.test(body2)) code = Number.parseInt(body2.slice(2), 16);
    else if (/^#[0-9]{1,7}$/.test(body2)) code = Number.parseInt(body2.slice(1), 10);
    else throw new S3ReplyError(`unknown entity &${body2.slice(0, 16)};`);
    const allowed = code === 9 || code === 10 || code === 13 || code >= 32 && code <= 55295 || code >= 57344 && code <= 65533 || code >= 65536 && code <= 1114111;
    if (!allowed) throw new S3ReplyError(`character reference ${code} is not allowed`);
    return String.fromCodePoint(code);
  });
}
function localName(raw) {
  if (!/^[A-Za-z_][\w.:-]*$/.test(raw)) return null;
  const colon = raw.lastIndexOf(":");
  return colon < 0 ? raw : raw.slice(colon + 1);
}
function parseXml(bytes) {
  if (bytes.length > MAX_S3_REPLY_BYTES) {
    throw new S3ReplyError(`the reply is over ${MAX_S3_REPLY_BYTES} bytes`);
  }
  let text3;
  try {
    text3 = STRICT_UTF82.decode(bytes);
  } catch {
    throw new S3ReplyError("the reply is not UTF-8");
  }
  if (text3.startsWith("\uFEFF")) text3 = text3.slice(1);
  const stack = [];
  let root = null;
  let elements = 0;
  let at = 0;
  const outside = (chunk) => {
    if (chunk.trim() !== "") throw new S3ReplyError("text outside the root element");
  };
  const addText = (chunk) => {
    const top = stack[stack.length - 1];
    if (top === void 0) outside(chunk);
    else top.text += chunk;
  };
  while (at < text3.length) {
    const open = text3.indexOf("<", at);
    if (open < 0) {
      addText(decodeEntities(text3.slice(at)));
      break;
    }
    if (open > at) addText(decodeEntities(text3.slice(at, open)));
    if (text3.startsWith("<!--", open)) {
      const end = text3.indexOf("-->", open + 4);
      if (end < 0) throw new S3ReplyError("a comment is not closed");
      at = end + 3;
      continue;
    }
    if (text3.startsWith("<![CDATA[", open)) {
      const end = text3.indexOf("]]>", open + 9);
      if (end < 0) throw new S3ReplyError("a CDATA section is not closed");
      if (stack.length === 0) throw new S3ReplyError("CDATA outside the root element");
      addText(text3.slice(open + 9, end));
      at = end + 3;
      continue;
    }
    if (text3.startsWith("<?", open)) {
      const end = text3.indexOf("?>", open + 2);
      if (end < 0) throw new S3ReplyError("a processing instruction is not closed");
      at = end + 2;
      continue;
    }
    if (text3.startsWith("<!", open)) throw new S3ReplyError("a DOCTYPE or declaration is not read");
    const close = text3.indexOf(">", open + 1);
    if (close < 0) throw new S3ReplyError("a tag is not closed");
    const inner = text3.slice(open + 1, close);
    at = close + 1;
    if (inner.startsWith("/")) {
      const name2 = localName(inner.slice(1).trim());
      const top = stack.pop();
      if (top === void 0 || name2 === null || name2 !== top.name) {
        throw new S3ReplyError("a closing tag does not match");
      }
      if (stack.length === 0) {
        if (root !== null) throw new S3ReplyError("more than one root element");
        root = top;
      }
      continue;
    }
    const selfClosing = inner.endsWith("/");
    const body2 = selfClosing ? inner.slice(0, -1) : inner;
    const space = body2.search(/\s/);
    const name = localName(space < 0 ? body2 : body2.slice(0, space));
    if (name === null) throw new S3ReplyError("a tag has no name");
    if (root !== null) throw new S3ReplyError("more than one root element");
    elements += 1;
    if (elements > MAX_XML_ELEMENTS) throw new S3ReplyError("the reply has too many elements");
    const element = { name, children: [], text: "" };
    const parent = stack[stack.length - 1];
    if (parent !== void 0) parent.children.push(element);
    if (selfClosing) {
      if (parent === void 0) root = element;
      continue;
    }
    stack.push(element);
    if (stack.length > MAX_XML_DEPTH) throw new S3ReplyError("the reply nests too deeply");
  }
  if (stack.length > 0) throw new S3ReplyError("an element is not closed");
  if (root === null) throw new S3ReplyError("the reply has no root element");
  return root;
}
function child2(element, name) {
  return element.children.find((c) => c.name === name);
}
function childText(element, name) {
  return child2(element, name)?.text;
}
function token(value, what) {
  const trimmed = (value ?? "").trim();
  if (trimmed === "" || ENCODER4.encode(trimmed).length > MAX_TOKEN_BYTES) {
    throw new S3ReplyError(`${what} is empty or too long`);
  }
  if (/[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) {
    throw new S3ReplyError(`${what} holds a control character`);
  }
  return trimmed;
}
function keyProblem(key) {
  if (key === "") return "the key is empty";
  if (ENCODER4.encode(key).length > MAX_KEY_BYTES) return `the key is over ${MAX_KEY_BYTES} bytes`;
  if (/[\u0000-\u001f\u007f-\u009f]/.test(key)) return "the key holds a control character";
  return null;
}
function count(value, what) {
  const trimmed = (value ?? "").trim();
  if (!/^[0-9]{1,16}$/.test(trimmed)) throw new S3ReplyError(`${what} is not a whole number`);
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed)) throw new S3ReplyError(`${what} is too large`);
  return parsed;
}
function isoMs(value) {
  const trimmed = (value ?? "").trim();
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?(Z|[+-]\d{2}:\d{2})$/.test(trimmed)) {
    return void 0;
  }
  const ms = Date.parse(trimmed);
  return Number.isFinite(ms) && ms >= 0 ? ms : void 0;
}
function quoted(etag) {
  return etag.length >= 2 && etag.startsWith('"') && etag.endsWith('"') ? etag : `"${etag}"`;
}
function expectRoot(root, name) {
  if (root.name === name) return;
  if (root.name === "Error") {
    const error = readError(root);
    throw new S3ReplyError(`the store refused: ${error.code} ${error.message}`.trim());
  }
  throw new S3ReplyError(`expected <${name}>, got <${root.name}>`);
}
function parseListResult(bytes, maxKeys) {
  const root = parseXml(bytes);
  expectRoot(root, "ListBucketResult");
  const objects = [];
  for (const entry of root.children) {
    if (entry.name !== "Contents") continue;
    if (objects.length >= maxKeys) {
      throw new S3ReplyError(`the page lists more than the ${maxKeys} objects asked for`);
    }
    const key = childText(entry, "Key");
    if (key === void 0) throw new S3ReplyError("a listed object has no key");
    const problem = keyProblem(key);
    if (problem !== null) throw new S3ReplyError(`a listed key is unusable: ${problem}`);
    const object = { key, size: count(childText(entry, "Size"), "a listed size") };
    const etag = childText(entry, "ETag");
    if (etag !== void 0 && etag.trim() !== "") object.etag = quoted(token(etag, "an ETag"));
    const modified = isoMs(childText(entry, "LastModified"));
    if (modified !== void 0) object.modifiedAtMs = modified;
    objects.push(object);
  }
  const truncated = (childText(root, "IsTruncated") ?? "false").trim();
  if (truncated !== "true" && truncated !== "false") {
    throw new S3ReplyError("IsTruncated is neither true nor false");
  }
  const out = { objects };
  if (truncated === "true") {
    out.nextToken = token(childText(root, "NextContinuationToken"), "the continuation token");
  }
  return out;
}
function parseUploadId(bytes) {
  const root = parseXml(bytes);
  expectRoot(root, "InitiateMultipartUploadResult");
  return token(childText(root, "UploadId"), "the upload id");
}
function parseResultEtag(bytes, rootName) {
  const root = parseXml(bytes);
  expectRoot(root, rootName);
  return quoted(token(childText(root, "ETag"), "the ETag"));
}
function clean(value) {
  return [...value ?? ""].map((c) => {
    const code = c.codePointAt(0) ?? 0;
    return code < 32 || code >= 127 && code <= 159 ? " " : c;
  }).slice(0, MAX_ERROR_TEXT_CHARS).join("").trim();
}
function readError(root) {
  return { code: clean(childText(root, "Code")), message: clean(childText(root, "Message")) };
}
function parseErrorReply(bytes) {
  try {
    const root = parseXml(bytes);
    if (root.name === "Error") return readError(root);
  } catch (err) {
    if (!(err instanceof S3ReplyError)) throw err;
  }
  return { code: "", message: "" };
}
function escapeXml(text3) {
  return text3.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&apos;");
}
function completeBody(etags) {
  const parts = etags.map(
    (etag, i) => `<Part><PartNumber>${i + 1}</PartNumber><ETag>${escapeXml(etag)}</ETag></Part>`
  ).join("");
  return `<CompleteMultipartUpload>${parts}</CompleteMultipartUpload>`;
}

// node_modules/@bookclerk/bucket-store/src/store.ts
var ATTEMPTS = 4;
var MULTIPART_PART_SIZE = 8 * 1024 * 1024;
var MAX_PARTS = 1e4;
var PART_REQUEST_BUDGET = 900;
var MAX_PART_BYTES = 64 * 1024 * 1024;
var MAX_OBJECT_BYTES = MAX_PART_BYTES * PART_REQUEST_BUDGET;
var COPY_OBJECT_MAX_BYTES = 5 * 1024 * 1024 * 1024;
var COPY_PART_BYTES = 1024 * 1024 * 1024;
var MAX_EMPTY_HOPS = 8;
var SEND_DEADLINE_MS = 3e5;
var MAX_SIDECAR_BYTES = 4096;
var SIDECAR_FOLDER = ".bookclerk-integrity/";
var PROBE_MISMATCH = '"bookclerk-probe-mismatch"';
var fail = (code, message) => PluginError4.fromWire(code, message);
function normalizePrefix(prefix) {
  let trimmed = prefix.trim();
  while (trimmed.startsWith("/")) trimmed = trimmed.slice(1);
  if (trimmed === "") return "";
  return trimmed.endsWith("/") ? trimmed : `${trimmed}/`;
}
function partSizeFor(floor, declared) {
  let size = floor;
  if (declared !== void 0 && declared > size * PART_REQUEST_BUDGET) {
    const mib = 1024 * 1024;
    size = Math.max(size, Math.ceil(declared / PART_REQUEST_BUDGET / mib) * mib);
  }
  if (size > MAX_PART_BYTES) {
    throw fail("payload_too_large", `object length ${declared ?? 0} is too large for one write`);
  }
  return size;
}
function headerSafe(value) {
  return value === value.trim() && /^[\x20-\x7e]*$/.test(value);
}
function sidecarKey(fullKey, etag) {
  return `${fullKey}${SIDECAR_FOLDER}${hex(new TextEncoder().encode(etag))}.json`;
}
function isSidecar(fullKey) {
  return fullKey.includes(SIDECAR_FOLDER);
}
function deleteCondition(etag) {
  const value = quoted(etag);
  return /^"[\x21\x23-\x29\x2b\x2d-\x7e]+"$/.test(value) ? value : null;
}
function parseSidecar(bytes, etag) {
  let value;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value;
  if (record["etag"] !== etag) return null;
  const out = { etag };
  if (typeof record["sha256_hex"] === "string") out.sha256_hex = record["sha256_hex"];
  if (typeof record["commit_token"] === "string") out.commit_token = record["commit_token"];
  return out;
}
function httpDateMs(value) {
  if (value === null) return void 0;
  const ms = Date.parse(value);
  return Number.isFinite(ms) && ms >= 0 ? ms : void 0;
}
function conditionHeaders(condition) {
  if (condition === null) return {};
  return condition.kind === "ifNoneMatch" ? { "if-none-match": "*" } : { "if-match": condition.etag };
}
function virtualHostable(bucket) {
  return /^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/.test(bucket);
}
function refusedPrecondition(reply) {
  return reply.status === 412 || reply.status === 409;
}
function inconclusive(reply) {
  const { status } = reply;
  return status === 401 || status === 403 || status === 429 || status >= 500 && status !== 501;
}
var BucketStore = class {
  /** Copies run on the service. */
  serverCopy = true;
  /**
   * Conditional writes are atomic where the service enforces them; on a
   * store a probe finds does not, each checks first (see the module docs).
   */
  conditionalWrites = "atomic";
  /** UTF-8 bytes of the prefix. */
  prefixBytes;
  /** The bucket's name. */
  bucket;
  /** The normalized prefix (empty or ending in `/`). */
  prefix;
  /** The origin requests go to (with the bucket in front when virtual). */
  #origin;
  /** Whether the bucket is in the host name rather than the path. */
  #virtual;
  /** Where the access key comes from. */
  #credentials;
  /** The region requests are signed for. */
  #region;
  /** The service's name in errors. */
  #label;
  /** Whether write conditions need the probe first. */
  #probeConditions;
  /** The probe's answer, once asked. */
  #conditionsHold = null;
  /** Whether a delete's `If-Match` needs its own probe first. */
  #probeDeletes;
  /** The delete probe's answer, once asked. */
  #deletesHold = null;
  /** What the store runs on. */
  #runtime;
  /**
   * A store for a bucket. Nothing is sent until the first call.
   *
   * @param settings - Endpoint, bucket, prefix, key and how to address it.
   * @param runtime - `fetch` and the test knobs.
   * @throws {PluginError} `invalid_params` for an endpoint that is not a
   *   plain https origin (or http, with `allowHttp`), an empty bucket or
   *   key, or a prefix no key could be stored under.
   */
  constructor(settings, runtime) {
    const label = settings.label ?? "S3";
    let endpoint;
    try {
      endpoint = new URL(settings.endpoint);
    } catch {
      throw fail("invalid_params", `the ${label} endpoint is not a URL`);
    }
    if (endpoint.protocol !== "https:" && (endpoint.protocol !== "http:" || settings.allowHttp !== true) || endpoint.username !== "" || endpoint.password !== "" || endpoint.search !== "" || endpoint.hash !== "" || endpoint.pathname !== "/" && endpoint.pathname !== "") {
      throw fail(
        "invalid_params",
        `the ${label} endpoint must be a plain ${settings.allowHttp === true ? "http(s)" : "https"} origin`
      );
    }
    const bucket = settings.bucket.trim();
    if (bucket === "") throw fail("invalid_params", `the ${label} bucket is empty`);
    const credentials = settings.credentials;
    if (typeof credentials !== "function") {
      if (credentials.accessKeyId === "" || credentials.secretAccessKey === "") {
        throw fail("invalid_params", `the ${label} access key is empty`);
      }
    }
    const prefix = normalizePrefix(settings.prefix);
    if (prefix !== "") {
      const problem = keyProblem(prefix);
      if (problem !== null) throw fail("invalid_params", `${label} prefix: ${problem}`);
    }
    this.#virtual = settings.addressing === "virtual" && virtualHostable(bucket);
    this.#origin = this.#virtual ? `${endpoint.protocol}//${bucket}.${endpoint.host}` : endpoint.origin;
    this.#credentials = typeof credentials === "function" ? credentials : () => Promise.resolve(credentials);
    this.#region = settings.region ?? "auto";
    this.#label = label;
    this.#probeConditions = settings.conditions === "probe";
    this.#probeDeletes = settings.deleteConditions !== "enforced";
    this.#runtime = runtime;
    this.bucket = bucket;
    this.prefix = prefix;
    this.prefixBytes = new TextEncoder().encode(prefix).length;
  }
  // -------------------------------------------------------------------------
  // Plumbing
  // -------------------------------------------------------------------------
  /**
   * Waits before try `attempt + 1`: 250 ms, 500 ms, 1 s.
   *
   * @param attempt - The try that failed, from 1.
   * @returns Resolves after the wait.
   */
  async #backoff(attempt) {
    const ms = 250 * 2 ** Math.min(Math.max(attempt - 1, 0), 4);
    const sleep = this.#runtime.sleep ?? ((wait) => new Promise((resolve) => {
      setTimeout(resolve, wait);
    }));
    await sleep(ms);
  }
  /**
   * The full key of a host key.
   *
   * @param key - The host key.
   * @returns The prefixed key.
   * @throws {PluginError} `invalid_params` for a key the service cannot
   *   hold or a reply could not carry back.
   */
  #full(key) {
    const full = `${this.prefix}${key}`;
    const problem = keyProblem(full);
    if (problem !== null) throw fail("invalid_params", `${key}: ${problem}`);
    if (full.split("/").some((segment) => segment === "." || segment === "..")) {
      throw fail("invalid_params", `${key}: a dot segment would be resolved away`);
    }
    return full;
  }
  /**
   * Signs and sends one request, trying a retryable one again on a 5xx, a
   * 429 or a network failure.
   *
   * @param call - The request.
   * @returns The last reply.
   */
  async #send(call2) {
    const path = this.#virtual ? call2.key === "" ? "/" : `/${uriEncode(call2.key, true)}` : objectPath(this.bucket, call2.key);
    const url = new URL(`${this.#origin}${path}`);
    for (const [name, value] of call2.query ?? []) url.searchParams.append(name, value);
    const payload = call2.body === void 0 ? EMPTY_SHA256 : await sha256Hex(call2.body);
    for (let attempt = 1; ; attempt++) {
      let credentials;
      try {
        credentials = await this.#credentials();
      } catch (err) {
        if (err instanceof PluginError4) throw err;
        throw remote(call2.what, err);
      }
      const headers = await signRequest(
        {
          method: call2.method,
          url,
          headers: call2.headers ?? {},
          payloadSha256: payload,
          region: this.#region,
          now: (this.#runtime.now ?? (() => /* @__PURE__ */ new Date()))()
        },
        credentials
      );
      const abort = new AbortController();
      const timer = setTimeout(() => {
        abort.abort();
      }, SEND_DEADLINE_MS);
      let reply = null;
      let failure = null;
      try {
        const init = {
          method: call2.method,
          headers,
          signal: abort.signal,
          redirect: "manual"
        };
        if (call2.body !== void 0) init.body = call2.body;
        reply = await this.#runtime.fetch(url.toString(), init);
      } catch (err) {
        failure = abort.signal.aborted ? "no reply before the deadline" : err;
      } finally {
        clearTimeout(timer);
      }
      const retryable = reply === null || reply.status === 429 || reply.status >= 500 && reply.status <= 599;
      if (!call2.retry || !retryable || attempt >= ATTEMPTS) {
        if (reply === null) throw remote(call2.what, failure);
        return reply;
      }
      if (reply !== null) await discard(reply.body);
      await this.#backoff(attempt);
    }
  }
  /**
   * The error a failed reply stands for.
   *
   * @param reply - The reply (status not 2xx).
   * @param what - The operation.
   * @param key - The host key, when the call was about one object.
   * @returns The error.
   */
  async #failure(reply, what, key) {
    const error = parseErrorReply(await readReply(reply, MAX_S3_REPLY_BYTES));
    const said = `${this.#label} ${what}: ${reply.status}${error.code === "" ? "" : ` ${error.code}`}${error.message === "" ? "" : ` ${error.message}`}`;
    if (reply.status === 404 && error.code === "NoSuchBucket") {
      return fail("internal", `${said} (the bucket ${this.bucket} does not exist)`);
    }
    if (reply.status === 404) return fail("not_found", key ?? said);
    if (reply.status === 412) return fail("conflict", `${key ?? what}: precondition failed`);
    if (reply.status === 401 || reply.status === 403) return fail("forbidden", said);
    if (reply.status === 429) return fail("rate_limited", said);
    if (error.code === "EntityTooLarge") return fail("payload_too_large", said);
    if (reply.status >= 500) return fail("unavailable", said);
    return fail("internal", said);
  }
  /**
   * Reads a successful reply with an `s3-xml` reader.
   *
   * @param reply - The reply.
   * @param what - The operation.
   * @param parse - The reader.
   * @returns What the reader returns.
   */
  async #parse(reply, what, parse) {
    const bytes = await readReply(reply, MAX_S3_REPLY_BYTES);
    try {
      return parse(bytes);
    } catch (err) {
      if (err instanceof S3ReplyError) throw remote(what, err.message);
      throw err;
    }
  }
  /**
   * The quoted ETag a reply carries.
   *
   * @param reply - The reply.
   * @param what - The operation.
   * @returns The ETag.
   */
  #etagOf(reply, what) {
    const etag = (reply.headers.get("etag") ?? "").trim();
    if (etag === "" || !headerSafe(etag)) throw remote(what, "the reply has no usable ETag");
    return quoted(etag);
  }
  /**
   * The digest and token a sidecar holds for `fullKey` at `etag`.
   *
   * @param fullKey - The object's full key.
   * @param etag - Its ETag now.
   * @returns The record, or `null`.
   */
  async #readSidecar(fullKey, etag) {
    const reply = await this.#send({
      method: "GET",
      key: sidecarKey(fullKey, etag),
      retry: true,
      what: "read integrity"
    });
    if (reply.status === 404) {
      await discard(reply.body);
      return null;
    }
    if (!reply.ok) throw await this.#failure(reply, "read integrity");
    return parseSidecar(await readReply(reply, MAX_SIDECAR_BYTES), etag);
  }
  /**
   * Records a body's digest and token in a sidecar bound to its ETag.
   *
   * @param fullKey - The object's full key.
   * @param record - The record.
   * @returns Resolves once stored.
   */
  async #writeSidecar(fullKey, record) {
    if (record.sha256_hex === void 0 && record.commit_token === void 0) return;
    const body2 = new TextEncoder().encode(JSON.stringify(record));
    const reply = await this.#send({
      method: "PUT",
      key: sidecarKey(fullKey, record.etag),
      headers: { "content-type": "application/json" },
      body: body2,
      retry: true,
      what: "write integrity"
    });
    if (!reply.ok) throw await this.#failure(reply, "write integrity");
    await discard(reply.body);
  }
  /**
   * Removes every sidecar of `fullKey`, and the older single-file record.
   *
   * @param fullKey - The object's full key.
   * @returns Resolves once they are gone.
   */
  async #dropSidecars(fullKey) {
    if (isSidecar(fullKey)) return;
    const folder = `${fullKey}${SIDECAR_FOLDER}`;
    let token2;
    for (let page = 0; page < 64; page++) {
      const query = [
        ["list-type", "2"],
        ["prefix", folder],
        ["max-keys", "1000"]
      ];
      if (token2 !== void 0) query.push(["continuation-token", token2]);
      const reply = await this.#send({ method: "GET", key: "", query, retry: true, what: "list" });
      if (!reply.ok) throw await this.#failure(reply, "list");
      const listed = await this.#parse(reply, "list", (bytes) => parseListResult(bytes, 1e3));
      for (const object of listed.objects) {
        if (!object.key.startsWith(folder)) continue;
        await this.#deleteFull(object.key);
      }
      if (listed.nextToken === void 0 || listed.nextToken === token2) break;
      token2 = listed.nextToken;
    }
    await this.#deleteFull(`${fullKey}.bookclerk-meta.json`).catch(() => void 0);
  }
  /**
   * Deletes one full key; a missing object is not an error.
   *
   * @param fullKey - The key.
   * @returns Resolves once it is gone.
   */
  async #deleteFull(fullKey) {
    const reply = await this.#send({ method: "DELETE", key: fullKey, retry: true, what: "delete" });
    if (reply.ok || reply.status === 404) {
      await discard(reply.body);
      return;
    }
    throw await this.#failure(reply, "delete");
  }
  /**
   * The object a reply's headers describe.
   *
   * @param key - The host key.
   * @param fullKey - Its full key.
   * @param reply - A HEAD or GET reply.
   * @param size - The object's whole size.
   * @returns The object, the sidecar consulted when its digest is not in
   *   its metadata.
   */
  async #objectOf(key, fullKey, reply, size) {
    const out = { key, size };
    const etag = (reply.headers.get("etag") ?? "").trim();
    const type = reply.headers.get("content-type");
    if (type !== null && type !== "") out.contentType = type;
    const modified = httpDateMs(reply.headers.get("last-modified"));
    if (modified !== void 0) out.modifiedAtMs = modified;
    let sha = reply.headers.get("x-amz-meta-sha256");
    let token2 = reply.headers.get("x-amz-meta-commit-token");
    if (etag !== "") {
      out.etag = quoted(etag);
      out.signature = out.etag;
      if (sha === null && !isSidecar(fullKey)) {
        const record = await this.#readSidecar(fullKey, out.etag);
        sha = record?.sha256_hex ?? null;
        token2 ??= record?.commit_token ?? null;
      }
    }
    const digest = sha === null ? null : parseSha256Hex(sha);
    if (digest !== null) out.sha256 = digest;
    if (token2 !== null && token2 !== "") out.commitToken = token2;
    return out;
  }
  // -------------------------------------------------------------------------
  // Writes
  // -------------------------------------------------------------------------
  /**
   * Stores `body` at `key`, in one `PutObject` when it fits in a part and
   * as a multipart upload otherwise, with the condition (when there is
   * one) sent on the request that commits the object.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @param condition - The precondition, or `null`.
   * @returns What was stored.
   */
  async #write(key, body2, write, condition) {
    let reader = null;
    try {
      const full = this.#full(key);
      const expectedSha = write.sha256 === void 0 ? void 0 : hex(write.sha256);
      const declared = write.contentLength;
      if (declared !== void 0 && declared > MAX_OBJECT_BYTES) {
        throw fail(
          "payload_too_large",
          `object length ${declared} is too large for ${this.#label}`
        );
      }
      const headers = {};
      if (write.contentType !== void 0 && write.contentType !== "") {
        if (!headerSafe(write.contentType)) {
          throw fail("invalid_params", "the content type is not a valid header value");
        }
        headers["content-type"] = write.contentType;
      }
      if (write.commitToken !== void 0) {
        if (!headerSafe(write.commitToken)) {
          throw fail("invalid_params", "the commit token is not a valid header value");
        }
        headers["x-amz-meta-commit-token"] = write.commitToken;
      }
      const partSize = partSizeFor(this.#runtime.partFloor ?? MULTIPART_PART_SIZE, declared);
      const tally = new BodyTally(declared, MAX_OBJECT_BYTES);
      reader = body2.getReader();
      const source = { reader, carry: new Uint8Array(0) };
      const first = await readPart(source, partSize);
      await tally.take(first);
      const second = first.length === partSize ? await readPart(source, partSize) : new Uint8Array(0);
      if (second.length === 0) {
        const digest = await tally.finish(expectedSha);
        const reply = await this.#send({
          method: "PUT",
          key: full,
          headers: { ...headers, "x-amz-meta-sha256": digest, ...conditionHeaders(condition) },
          body: first,
          // A retried conditional write could refuse its own first try.
          retry: condition === null,
          what: "put"
        });
        if (!reply.ok) throw await this.#failure(reply, "put", key);
        const etag = this.#etagOf(reply, "put");
        await discard(reply.body);
        return this.#written(tally.total, digest, etag);
      }
      await tally.take(second);
      if (expectedSha !== void 0) headers["x-amz-meta-sha256"] = expectedSha;
      return await this.#multipart(
        key,
        full,
        headers,
        condition,
        source,
        partSize,
        tally,
        [first, second],
        expectedSha
      );
    } catch (err) {
      if (reader === null) await discard(body2);
      else await reader.cancel().catch(() => void 0);
      throw err;
    }
  }
  /**
   * The multipart half of {@link BucketStore.#write}.
   *
   * @param key - The host key.
   * @param full - Its full key.
   * @param headers - Type, digest and token headers for the upload.
   * @param condition - The precondition, or `null`.
   * @param source - The rest of the body.
   * @param partSize - The part size.
   * @param tally - The running length and digest (first parts taken).
   * @param firstParts - The parts already read.
   * @param expectedSha - The declared digest, as hex.
   * @returns What was stored.
   */
  async #multipart(key, full, headers, condition, source, partSize, tally, firstParts, expectedSha) {
    const created = await this.#send({
      method: "POST",
      key: full,
      query: [["uploads", ""]],
      headers,
      retry: true,
      what: "start upload"
    });
    if (!created.ok) throw await this.#failure(created, "start upload", key);
    const uploadId = await this.#parse(created, "start upload", parseUploadId);
    try {
      const etags = [];
      const upload = async (part) => {
        const number = etags.length + 1;
        if (number > MAX_PARTS || number > PART_REQUEST_BUDGET) {
          throw fail(
            "payload_too_large",
            `${this.#label} upload exceeded ${PART_REQUEST_BUDGET} parts`
          );
        }
        const reply2 = await this.#send({
          method: "PUT",
          key: full,
          query: [
            ["partNumber", String(number)],
            ["uploadId", uploadId]
          ],
          body: part,
          retry: true,
          what: `upload part ${number}`
        });
        if (!reply2.ok) throw await this.#failure(reply2, `upload part ${number}`, key);
        etags.push(this.#etagOf(reply2, `upload part ${number}`));
        await discard(reply2.body);
      };
      for (const part of firstParts) await upload(part);
      for (; ; ) {
        const part = await readPart(source, partSize);
        if (part.length === 0) break;
        await tally.take(part);
        await upload(part);
      }
      const digest = await tally.finish(expectedSha);
      const reply = await this.#send({
        method: "POST",
        key: full,
        query: [["uploadId", uploadId]],
        headers: { "content-type": "application/xml", ...conditionHeaders(condition) },
        body: new TextEncoder().encode(completeBody(etags)),
        retry: condition === null,
        what: "finish upload"
      });
      if (!reply.ok) throw await this.#failure(reply, "finish upload", key);
      const etag = await this.#parse(
        reply,
        "finish upload",
        (bytes) => parseResultEtag(bytes, "CompleteMultipartUploadResult")
      );
      if (expectedSha === void 0) {
        const record = { etag, sha256_hex: digest };
        const token2 = headers["x-amz-meta-commit-token"];
        if (token2 !== void 0) record.commit_token = token2;
        await this.#writeSidecar(full, record);
      }
      return this.#written(tally.total, digest, etag);
    } catch (err) {
      await this.#abort(full, uploadId);
      throw err;
    }
  }
  /**
   * Aborts an unfinished upload, best effort (the bucket's lifecycle rule
   * removes one that stays).
   *
   * @param full - The full key.
   * @param uploadId - The upload.
   * @returns Resolves once tried.
   */
  async #abort(full, uploadId) {
    try {
      const reply = await this.#send({
        method: "DELETE",
        key: full,
        query: [["uploadId", uploadId]],
        retry: true,
        what: "abort upload"
      });
      await discard(reply.body);
    } catch {
    }
  }
  /**
   * What a write reports.
   *
   * @param total - Bytes stored.
   * @param digest - The body's SHA-256, as hex.
   * @param etag - The stored object's ETag.
   * @returns The report.
   */
  #written(total, digest, etag) {
    const out = { bytesWritten: total, etag };
    const sha = parseSha256Hex(digest);
    if (sha !== null) out.sha256 = sha;
    return out;
  }
  // -------------------------------------------------------------------------
  // ObjectStore
  // -------------------------------------------------------------------------
  /**
   * Rebuild the ETag-bound sidecar if a copy published the object before
   * its sidecar write failed. Only hash the matching published version.
   *
   * @param current - The published object's identity and expected size.
   * @param expected - The digest of the retained stage.
   */
  async repairPublishedDigest(current, expected) {
    const { key, etag, commitToken } = current;
    const { object, body: body2 } = await this.get(key, void 0);
    if (!etag || !commitToken || object.etag !== etag || object.commitToken !== commitToken || object.size !== current.size) {
      await discard(body2);
      throw fail("conflict", `${key} changed before its integrity metadata could be repaired`);
    }
    const hasher = new Sha256Stream();
    await body2.pipeTo(new WritableStream({ write: (chunk) => hasher.update(chunk) }));
    const digest = await hasher.finish();
    if (digest !== hex(expected)) {
      throw fail("conflict", `published bytes of ${key} differ from the staged commit`);
    }
    await this.#writeSidecar(this.#full(key), {
      etag,
      sha256_hex: digest,
      commit_token: commitToken
    });
    const repaired = await this.head(key);
    if (repaired?.etag !== etag || repaired.commitToken !== commitToken || !repaired.sha256 || hex(repaired.sha256) !== digest) {
      throw fail("conflict", `${key} changed while its integrity metadata was repaired`);
    }
  }
  /**
   * The object at `key` and the headers it was read from.
   *
   * @param key - The host key.
   * @returns Both, or `null` when there is no object.
   */
  async #stat(key) {
    const full = this.#full(key);
    const reply = await this.#send({ method: "HEAD", key: full, retry: true, what: "head" });
    if (reply.status === 404) {
      await discard(reply.body);
      return null;
    }
    if (!reply.ok) throw await this.#failure(reply, "head", key);
    await discard(reply.body);
    let size;
    try {
      size = count(reply.headers.get("content-length"), "Content-Length");
    } catch (err) {
      throw remote("head", err);
    }
    return { object: await this.#objectOf(key, full, reply, size), headers: reply.headers };
  }
  /**
   * The object at `key`, or `null` when there is none.
   *
   * @param key - The host key.
   * @returns The object.
   */
  async head(key) {
    return (await this.#stat(key))?.object ?? null;
  }
  /**
   * One page of objects under `prefix`, sidecars left out. A page whose
   * objects were all sidecars is skipped, up to {@link MAX_EMPTY_HOPS}.
   *
   * @param prefix - Key prefix.
   * @param cursor - The previous page's cursor.
   * @param limit - Most objects.
   * @returns The page.
   */
  async list(prefix, cursor, limit) {
    const full = `${this.prefix}${prefix}`;
    let token2 = cursor;
    for (let hops = 0; ; hops++) {
      const query = [
        ["list-type", "2"],
        ["prefix", full],
        ["max-keys", String(limit)]
      ];
      if (token2 !== void 0) query.push(["continuation-token", token2]);
      const reply = await this.#send({ method: "GET", key: "", query, retry: true, what: "list" });
      if (!reply.ok) {
        const err = await this.#failure(reply, "list");
        if (reply.status === 400 && token2 !== void 0) {
          throw fail("invalid_cursor", err.message);
        }
        throw err;
      }
      const listed = await this.#parse(reply, "list", (bytes) => parseListResult(bytes, limit));
      if (listed.nextToken !== void 0 && listed.nextToken === token2) {
        throw fail("invalid_cursor", `the ${this.#label} continuation token did not advance`);
      }
      const objects = [];
      for (const object of listed.objects) {
        if (!object.key.startsWith(full)) {
          throw remote("list", "the page lists a key outside the prefix");
        }
        if (isSidecar(object.key)) continue;
        const info = { key: object.key.slice(this.prefix.length), size: object.size };
        if (object.etag !== void 0) {
          info.etag = object.etag;
          info.signature = object.etag;
        }
        if (object.modifiedAtMs !== void 0) info.modifiedAtMs = object.modifiedAtMs;
        objects.push(info);
      }
      if (objects.length === 0 && listed.nextToken !== void 0 && hops < MAX_EMPTY_HOPS) {
        token2 = listed.nextToken;
        continue;
      }
      const page = { objects };
      if (listed.nextToken !== void 0) page.nextCursor = listed.nextToken;
      return page;
    }
  }
  /**
   * Streams the object at `key`, pinned to the ETag its reply reports.
   *
   * @param key - The host key.
   * @param range - The checked range, or `undefined` for all of it.
   * @returns The object and its body.
   */
  async get(key, range) {
    const full = this.#full(key);
    const call2 = { method: "GET", key: full, retry: true, what: "download" };
    if (range !== void 0) {
      call2.headers = {
        range: range.length === void 0 ? `bytes=${range.offset}-` : `bytes=${range.offset}-${range.offset + range.length - 1}`
      };
    }
    const reply = await this.#send(call2);
    if (reply.status === 404) {
      await discard(reply.body);
      throw fail("not_found", key);
    }
    if (reply.status === 416 && range !== void 0) {
      await discard(reply.body);
      const found = await this.head(key);
      if (found === null) throw fail("not_found", key);
      if (range.length === void 0 && range.offset === found.size) {
        return { object: found, body: new Blob([]).stream() };
      }
      throw fail(
        "invalid_params",
        `byte range offset ${range.offset} is past object size ${found.size}`
      );
    }
    if (!reply.ok) throw await this.#failure(reply, "download", key);
    let size;
    let offset = 0;
    let expected;
    try {
      expected = count(reply.headers.get("content-length"), "Content-Length");
      if (reply.status === 206) {
        const match = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(
          (reply.headers.get("content-range") ?? "").trim()
        );
        if (match === null) throw new S3ReplyError("a partial reply has no Content-Range");
        offset = count(match[1], "the range start");
        const end = count(match[2], "the range end");
        size = count(match[3], "the object size");
        if (end < offset || end - offset + 1 !== expected) {
          throw new S3ReplyError("Content-Range and Content-Length disagree");
        }
      } else {
        size = expected;
      }
    } catch (err) {
      await discard(reply.body);
      throw remote("download", err);
    }
    if (range !== void 0) {
      const wanted = range.length ?? size - range.offset;
      if (range.offset + wanted > size) {
        await discard(reply.body);
        throw fail("invalid_params", `byte range extends past object size ${size}`);
      }
      if (offset !== range.offset || expected !== wanted) {
        await discard(reply.body);
        throw remote("download", "the reply is not the range asked for");
      }
    } else if (reply.status !== 200) {
      await discard(reply.body);
      throw remote("download", "a whole read got a partial reply");
    }
    let object;
    try {
      object = await this.#objectOf(key, full, reply, size);
    } catch (err) {
      await discard(reply.body);
      throw err;
    }
    return { object, body: sizedBody(reply.body, expected) };
  }
  /**
   * Stores `body` at `key`, replacing what is there.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @returns What was stored.
   */
  put(key, body2, write) {
    return this.#write(key, body2, write, null);
  }
  /**
   * Stores `body` at `key` only while `condition` holds. Where the service
   * enforces conditions it decides as part of the write; otherwise the
   * object is checked first and the write is not atomic.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @param condition - The precondition.
   * @returns What was stored; `conflict` when the condition failed.
   */
  async putConditional(key, body2, write, condition) {
    let enforced;
    try {
      enforced = await this.#conditionsEnforced();
    } catch (err) {
      await discard(body2);
      throw err;
    }
    if (enforced) return this.#write(key, body2, write, condition);
    let current;
    try {
      current = await this.head(key);
    } catch (err) {
      await discard(body2);
      throw err;
    }
    if (condition.kind === "ifNoneMatch" && current !== null) {
      await discard(body2);
      throw fail("conflict", `${key} already exists`);
    }
    if (condition.kind === "ifMatch" && current?.etag !== condition.etag) {
      await discard(body2);
      throw fail("conflict", `${key} changed since it was read`);
    }
    return { ...await this.#write(key, body2, write, null), conditionCheckedFirst: true };
  }
  /**
   * Whether the service refuses failed write conditions: always for a
   * store built with `conditions: "enforced"`, otherwise as the probe
   * found, asked once per store.
   *
   * @returns `true` when conditional writes may go to the service.
   */
  #conditionsEnforced() {
    if (!this.#probeConditions) return Promise.resolve(true);
    this.#conditionsHold ??= this.#probe().catch((err) => {
      this.#conditionsHold = null;
      throw err;
    });
    return this.#conditionsHold;
  }
  /**
   * Checks on a scratch object that `PutObject` and
   * `CompleteMultipartUpload` refuse `If-None-Match: *` on an existing key
   * and a mismatched `If-Match`, then removes the scratch object.
   *
   * @returns `true` when all four were refused.
   * @throws {PluginError} When the scratch object cannot be written.
   */
  async #probe() {
    const full = this.#full(`.bookclerk-probe/conditional-${crypto.randomUUID()}`);
    const body2 = new TextEncoder().encode("probe");
    const put = (headers) => this.#send({ method: "PUT", key: full, headers, body: body2, retry: false, what: "probe" });
    const refused = async (reply) => {
      await discard(reply.body);
      return refusedPrecondition(reply);
    };
    try {
      const created = await put({});
      if (!created.ok) throw await this.#failure(created, "probe");
      await discard(created.body);
      if (!await refused(await put({ "if-none-match": "*" }))) return false;
      if (!await refused(await put({ "if-match": PROBE_MISMATCH }))) return false;
      if (!await this.#probeComplete(full, body2, { "if-none-match": "*" }, refused)) {
        return false;
      }
      return await this.#probeComplete(full, body2, { "if-match": PROBE_MISMATCH }, refused);
    } finally {
      await this.#deleteFull(full).catch(() => void 0);
    }
  }
  /**
   * The multipart half of {@link BucketStore.#probe}: one upload of one
   * part completed under `condition`, aborted whatever happened (a store
   * may drop an upload whose completion it refused, so each condition gets
   * its own).
   *
   * @param full - The scratch object's full key (it exists).
   * @param body - The one part's bytes.
   * @param condition - The precondition header.
   * @param refused - Reads a reply and says whether it refused its
   *   precondition.
   * @returns `true` when the completion was refused.
   */
  async #probeComplete(full, body2, condition, refused) {
    const created = await this.#send({
      method: "POST",
      key: full,
      query: [["uploads", ""]],
      retry: false,
      what: "probe"
    });
    if (!created.ok) {
      await discard(created.body);
      return false;
    }
    const uploadId = await this.#parse(created, "probe", parseUploadId);
    try {
      const part = await this.#send({
        method: "PUT",
        key: full,
        query: [
          ["partNumber", "1"],
          ["uploadId", uploadId]
        ],
        body: body2,
        retry: false,
        what: "probe"
      });
      if (!part.ok) {
        await discard(part.body);
        return false;
      }
      const etag = this.#etagOf(part, "probe");
      await discard(part.body);
      return await refused(
        await this.#send({
          method: "POST",
          key: full,
          query: [["uploadId", uploadId]],
          headers: { "content-type": "application/xml", ...condition },
          body: new TextEncoder().encode(completeBody([etag])),
          retry: false,
          what: "probe"
        })
      );
    } finally {
      await this.#abort(full, uploadId);
    }
  }
  /**
   * Server-side copy of `from` to `to`, pinned to the source's ETag so a
   * rewrite during the copy fails it rather than mixing bodies. Metadata
   * is copied; a digest the source kept in a sidecar gets one for the
   * target's ETag.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @returns Bytes copied.
   */
  async copy(from, to) {
    const found = await this.#stat(from);
    if (found === null) throw fail("not_found", from);
    const { object: source, headers: sourceHeaders } = found;
    const sourceFull = this.#full(from);
    const targetFull = this.#full(to);
    const etag = source.etag;
    if (etag === void 0) throw remote("copy", "the source has no ETag");
    const copySource = objectPath(this.bucket, sourceFull);
    const maxSingle = this.#runtime.copyObjectMaxBytes ?? COPY_OBJECT_MAX_BYTES;
    const digestOnObject = sourceHeaders.get("x-amz-meta-sha256") !== null;
    let targetEtag;
    if (source.size <= maxSingle) {
      const reply = await this.#send({
        method: "PUT",
        key: targetFull,
        headers: {
          "x-amz-copy-source": copySource,
          "x-amz-copy-source-if-match": etag,
          "x-amz-metadata-directive": "COPY"
        },
        retry: true,
        what: "copy"
      });
      if (reply.status === 412) {
        await discard(reply.body);
        throw fail("conflict", `${from} changed while it was copied to ${to}`);
      }
      if (reply.status === 404) {
        await discard(reply.body);
        throw fail("not_found", from);
      }
      if (!reply.ok) throw await this.#failure(reply, "copy", from);
      targetEtag = await this.#parse(
        reply,
        "copy",
        (bytes) => parseResultEtag(bytes, "CopyObjectResult")
      );
    } else {
      targetEtag = await this.#copyInParts(from, to, source, sourceHeaders, sourceFull, targetFull);
    }
    if (!digestOnObject && (source.sha256 !== void 0 || source.commitToken !== void 0)) {
      const record = { etag: targetEtag };
      if (source.sha256 !== void 0) record.sha256_hex = hex(source.sha256);
      if (source.commitToken !== void 0) record.commit_token = source.commitToken;
      await this.#writeSidecar(targetFull, record);
    }
    return source.size;
  }
  /**
   * Copies a source too large for one `CopyObject` with `UploadPartCopy`,
   * each part pinned to the source's ETag.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @param source - The source.
   * @param sourceHeaders - The source's HEAD headers (its metadata is
   *   restated on the target).
   * @param sourceFull - Its full key.
   * @param targetFull - The target's full key.
   * @returns The target's ETag.
   */
  async #copyInParts(from, to, source, sourceHeaders, sourceFull, targetFull) {
    const etag = source.etag ?? "";
    const headers = {};
    for (const [name, value] of sourceHeaders) {
      if (name.startsWith("x-amz-meta-") && headerSafe(value)) headers[name] = value;
    }
    if (source.contentType !== void 0 && headerSafe(source.contentType)) {
      headers["content-type"] = source.contentType;
    }
    const created = await this.#send({
      method: "POST",
      key: targetFull,
      query: [["uploads", ""]],
      headers,
      retry: true,
      what: "start copy"
    });
    if (!created.ok) throw await this.#failure(created, "start copy", to);
    const uploadId = await this.#parse(created, "start copy", parseUploadId);
    try {
      const partBytes = this.#runtime.copyPartBytes ?? COPY_PART_BYTES;
      const etags = [];
      for (let start = 0; start < source.size; start += partBytes) {
        const end = Math.min(start + partBytes, source.size) - 1;
        const number = etags.length + 1;
        const reply2 = await this.#send({
          method: "PUT",
          key: targetFull,
          query: [
            ["partNumber", String(number)],
            ["uploadId", uploadId]
          ],
          headers: {
            "x-amz-copy-source": objectPath(this.bucket, sourceFull),
            "x-amz-copy-source-if-match": etag,
            "x-amz-copy-source-range": `bytes=${start}-${end}`
          },
          retry: true,
          what: `copy part ${number}`
        });
        if (reply2.status === 412) {
          await discard(reply2.body);
          throw fail("conflict", `${from} changed while it was copied to ${to}`);
        }
        if (!reply2.ok) throw await this.#failure(reply2, `copy part ${number}`, from);
        etags.push(
          await this.#parse(
            reply2,
            `copy part ${number}`,
            (bytes) => parseResultEtag(bytes, "CopyPartResult")
          )
        );
      }
      const reply = await this.#send({
        method: "POST",
        key: targetFull,
        query: [["uploadId", uploadId]],
        headers: { "content-type": "application/xml" },
        body: new TextEncoder().encode(completeBody(etags)),
        retry: true,
        what: "finish copy"
      });
      if (!reply.ok) throw await this.#failure(reply, "finish copy", to);
      return await this.#parse(
        reply,
        "finish copy",
        (bytes) => parseResultEtag(bytes, "CompleteMultipartUploadResult")
      );
    } catch (err) {
      await this.#abort(targetFull, uploadId);
      throw err;
    }
  }
  /**
   * Removes the object at `key` and its sidecars; a missing object is not
   * an error.
   *
   * @param key - The host key.
   * @returns Resolves once it is gone.
   */
  async delete(key) {
    const full = this.#full(key);
    await this.#deleteFull(full);
    await this.#dropSidecars(full);
  }
  /**
   * Removes the object at `key` only while it still has `etag`, with the
   * condition sent on the `DeleteObject` itself, so an object written at any
   * moment before the removal is kept.
   *
   * An object that is already gone counts as removed: a retried request may
   * find that its first try succeeded. In a versioned bucket the condition
   * applies to the current version and the delete adds a delete marker, so
   * no older version comes back into view.
   *
   * @param key - The host key.
   * @param etag - The ETag a listing or probe reported.
   * @returns Resolves once that version is gone.
   * @throws {PluginError} `conflict` when the object changed (it is kept),
   *   `unsupported` when the service does not enforce the condition (nothing
   *   is sent to the object), `invalid_params` for a value that is not one
   *   ETag.
   */
  async deleteIfMatch(key, etag) {
    const full = this.#full(key);
    const wanted = deleteCondition(etag);
    if (wanted === null) throw fail("invalid_params", `${key}: not an ETag`);
    if (!await this.#deletesEnforced()) {
      throw fail(
        "unsupported",
        `this ${this.#label} service does not enforce If-Match on DeleteObject, so ${key} was kept`
      );
    }
    const reply = await this.#send({
      method: "DELETE",
      key: full,
      headers: { "if-match": wanted },
      retry: true,
      what: "delete"
    });
    if (reply.ok) {
      await discard(reply.body);
    } else {
      const refusal = await this.#failure(reply, "delete", key);
      const settled = reply.status === 412 || reply.status === 409 || refusal.code === "not_found";
      if (!settled) throw refusal;
      if (await this.head(key) !== null) {
        throw fail("conflict", `${key} changed since it was read; it was kept`);
      }
    }
    if (!isSidecar(full)) {
      await this.#deleteFull(sidecarKey(full, wanted)).catch(() => void 0);
    }
  }
  /**
   * Whether the service refuses a delete whose `If-Match` fails: always for
   * a store built with `deleteConditions: "enforced"`, otherwise as the
   * probe found, asked once per store.
   *
   * @returns `true` when a version-checked delete may go to the service.
   */
  #deletesEnforced() {
    if (!this.#probeDeletes) return Promise.resolve(true);
    this.#deletesHold ??= this.#probeDelete().catch((err) => {
      this.#deletesHold = null;
      throw err;
    });
    return this.#deletesHold;
  }
  /**
   * Checks on a scratch object that `DeleteObject` keeps an object whose
   * ETag differs from `If-Match` and removes one whose ETag matches.
   *
   * @returns `true` when it did both.
   * @throws {PluginError} When the scratch object cannot be written or read,
   *   or a delete failed for a reason unrelated to its condition.
   */
  async #probeDelete() {
    const full = this.#full(`.bookclerk-probe/delete-${crypto.randomUUID()}`);
    const send = (method, more = {}) => this.#send({ method, key: full, retry: false, what: "probe", ...more });
    const exists = async () => {
      const reply = await send("HEAD", { retry: true });
      if (reply.status !== 404 && !reply.ok) throw await this.#failure(reply, "probe");
      await discard(reply.body);
      return reply.ok;
    };
    const created = await send("PUT", { body: new TextEncoder().encode("probe") });
    if (!created.ok) throw await this.#failure(created, "probe");
    try {
      const etag = this.#etagOf(created, "probe");
      await discard(created.body);
      const mismatched = await send("DELETE", { headers: { "if-match": PROBE_MISMATCH } });
      if (inconclusive(mismatched)) throw await this.#failure(mismatched, "probe");
      await discard(mismatched.body);
      if (!refusedPrecondition(mismatched) || !await exists()) return false;
      const matched = await send("DELETE", { headers: { "if-match": etag } });
      if (inconclusive(matched)) throw await this.#failure(matched, "probe");
      await discard(matched.body);
      return matched.ok && !await exists();
    } finally {
      await this.#deleteFull(full).catch(() => void 0);
    }
  }
};

// src/destination.ts
var RPC_FEATURES = [
  FEATURE_SCALAR_LIMITS,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STREAMS,
  ...ObjectStoreDestination.features({ conditionalWrites: "atomic" }, { changes: true })
];
function text2(value) {
  if (typeof value !== "string") return void 0;
  const trimmed = value.trim();
  return trimmed === "" ? void 0 : trimmed;
}
function flag(value) {
  if (typeof value === "boolean") return value;
  return typeof value === "string" && value.trim().toLowerCase() === "true";
}
var isolateFetch = (url, init) => fetch(url, init);
function endpointFor(endpoint, region) {
  if (endpoint === void 0) {
    if (!/^[a-z0-9-]{1,32}$/.test(region)) {
      throw PluginError5.fromWire("invalid_params", "s3 destination: region is not an AWS region");
    }
    const domain = region.startsWith("cn-") ? "amazonaws.com.cn" : "amazonaws.com";
    return { origin: `https://s3.${region}.${domain}`, custom: false };
  }
  const raw = /^[a-z][a-z0-9+.-]*:\/\//i.test(endpoint) ? endpoint : `https://${endpoint}`;
  let url;
  try {
    url = new URL(raw);
  } catch {
    throw PluginError5.fromWire("invalid_params", "s3 destination: endpoint is not a URL");
  }
  if (url.protocol !== "https:" && url.protocol !== "http:" || url.username !== "" || url.password !== "" || url.search !== "" || url.hash !== "" || url.pathname !== "/" && url.pathname !== "") {
    throw PluginError5.fromWire(
      "invalid_params",
      "s3 destination: endpoint must be an http(s) origin with no path"
    );
  }
  return { origin: url.origin, custom: true };
}
function destinationFrom(env, fetcher = isolateFetch) {
  const invalid2 = (what) => PluginError5.fromWire("invalid_params", `s3 destination: ${what}`);
  const config = env.CONFIG ?? {};
  const bucket = text2(config["bucket"]);
  if (bucket === void 0) throw invalid2("the bucket is not set");
  const region = text2(config["region"]) ?? "us-east-1";
  const prefix = typeof config["prefix"] === "string" ? config["prefix"] : "";
  const queueUrl = text2(config["notification_queue_url"]);
  const queue = queueUrl === void 0 ? void 0 : parseQueueUrl(queueUrl);
  const endpoint = endpointFor(text2(config["endpoint"]), region);
  const credentials = credentialChain({
    secrets: env.SECRETS ?? {},
    hostEnv: env.HOST_ENV ?? {},
    hostFiles: env.HOST_FILES ?? {},
    fetch: fetcher,
    label: "s3 destination"
  });
  const addressing = endpoint.custom || flag(config["force_path_style"]) ? "path" : "virtual";
  let store;
  try {
    store = new BucketStore(
      {
        endpoint: endpoint.origin,
        bucket,
        prefix,
        credentials,
        region,
        addressing,
        // Amazon S3 enforces write conditions; a compatible store is
        // checked first, since some accept the headers and ignore them.
        conditions: endpoint.custom ? "probe" : "enforced",
        deleteConditions: endpoint.custom ? "probe" : "enforced",
        label: "S3",
        allowHttp: endpoint.custom
      },
      { fetch: fetcher }
    );
  } catch (err) {
    if (err instanceof PluginError5) throw invalid2(err.message);
    throw err;
  }
  if (queue === void 0 || env.KV === void 0) {
    return new ObjectStoreDestination(store, null);
  }
  const scope = { bucket: store.bucket, prefix: normalizePrefix(prefix) };
  const feed = new QueueFeed({
    queue: new SqsQueue(queue, credentials, fetcher),
    parse: (body2) => parseS3Event(body2, scope),
    kv: env.KV,
    // The queue URL and prefix may be long and KV keys stop at 512 bytes,
    // so they go in as a fixed-length hash.
    stateKey: `s3-feed:${fnv1a64Hex(`${queue.url}\0${store.bucket}\0${scope.prefix}`)}`
  });
  return new ObjectStoreDestination(store, feed);
}

// src/index.ts
var Storage = class extends StorageEntrypoint {
  /** The destination, built on first use. */
  #built = null;
  /**
   * The destination for this instance.
   *
   * @returns The destination.
   */
  get #dest() {
    this.#built ??= destinationFrom(this.env);
    return this.#built;
  }
  /** @inheritDoc */
  head(key) {
    return this.#dest.head(key);
  }
  /** @inheritDoc */
  list(options) {
    return this.#dest.list(options);
  }
  /** @inheritDoc */
  get(key, options) {
    return this.#dest.get(key, options);
  }
  /** @inheritDoc */
  put(key, body2, options) {
    return this.#dest.put(key, body2, options);
  }
  /** @inheritDoc */
  copy(from, to) {
    return this.#dest.copy(from, to);
  }
  /** @inheritDoc */
  delete(key) {
    return this.#dest.delete(key);
  }
  /** @inheritDoc */
  deleteIfMatch(key, etag) {
    return this.#dest.deleteIfMatch(key, etag);
  }
  /** @inheritDoc */
  commit(key, commitToken) {
    return this.#dest.commit(key, commitToken);
  }
  /** @inheritDoc */
  abortStage(key, commitToken) {
    return this.#dest.abortStage(key, commitToken);
  }
  /** @inheritDoc */
  changes(request) {
    return this.#dest.changes(request);
  }
  /** @inheritDoc */
  translateKeys(keys) {
    return this.#dest.translateKeys(keys);
  }
};
var S3Plugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin: what the store does natively, so the host runs
   * its own fallback for the rest.
   *
   * @returns Display name and features.
   */
  describe() {
    return Promise.resolve({ displayName: "S3 / MinIO", rpcFeatures: RPC_FEATURES });
  }
  /**
   * Runs the `stream_copy` job: copies an object from the job's input into
   * this destination.
   *
   * @param controller - The job.
   * @returns The completion.
   */
  job(controller) {
    return streamCopy(controller);
  }
};
export {
  Storage,
  S3Plugin as default
};
