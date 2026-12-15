// src/index.ts
import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  PluginError as PluginError3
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
function keyFrom(source, id, secret, token) {
  try {
    return checkedKey(id, secret, token);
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
    const token = text(hostEnv["AWS_CONTAINER_AUTHORIZATION_TOKEN"]);
    if (token !== void 0 && !/^[\x20-\x7e]{1,4096}$/.test(token)) {
      throw invalid("AWS_CONTAINER_AUTHORIZATION_TOKEN is not a header value");
    }
    return async () => {
      const headers = {};
      if (token !== void 0) headers["authorization"] = token;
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
  const token = new TextDecoder().decode(await body(tokenReply, what)).trim();
  if (!/^[\x21-\x7e]{1,4096}$/.test(token)) {
    throw PluginError2.fromWire("unavailable", `${what}: unusable session token`);
  }
  const headers = { "x-aws-ec2-metadata-token": token };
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

// node_modules/@bookclerk/bucket-store/src/sigv4.ts
var ENCODER2 = new TextEncoder();
function percent(byte) {
  return `%${byte.toString(16).toUpperCase().padStart(2, "0")}`;
}
function uriEncode(text3, keepSlash) {
  let out = "";
  for (const byte of ENCODER2.encode(text3)) {
    const unreserved = byte >= 65 && byte <= 90 || byte >= 97 && byte <= 122 || byte >= 48 && byte <= 57 || byte === 45 || byte === 46 || byte === 95 || byte === 126;
    if (unreserved || keepSlash && byte === 47) out += String.fromCharCode(byte);
    else out += percent(byte);
  }
  return out;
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
  let key = await hmacSha256(ENCODER2.encode(`AWS4${credentials.secretAccessKey}`), day);
  key = await hmacSha256(key, input.region);
  key = await hmacSha256(key, service);
  key = await hmacSha256(key, "aws4_request");
  const signature = hex(await hmacSha256(key, toSign));
  headers["authorization"] = `AWS4-HMAC-SHA256 Credential=${credentials.accessKeyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`;
  delete headers["host"];
  return headers;
}

// node_modules/@bookclerk/cloud-telemetry/src/oauth.ts
var REFRESH_BEFORE_MS2 = 5 * 60 * 1e3;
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
  const body2 = new Uint8Array(await gzip(post.body));
  if (post.sign !== void 0) {
    const agent = headers.get("user-agent");
    headers.delete("user-agent");
    headers = new Headers([...await post.sign(headers, body2)]);
    if (agent !== null) headers.set("user-agent", agent);
  }
  let response;
  try {
    response = await fetcher(post.url, {
      method: "POST",
      headers,
      body: body2,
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

// src/cloudwatch.ts
var SettingsError = class extends Error {
  name = "SettingsError";
};
var MissingLogGroupError = class extends SettingsError {
};
var SERVICES = {
  logs: { host: "logs", service: "logs", path: "/v1/logs" },
  traces: { host: "xray", service: "xray", path: "/v1/traces" },
  metrics: { host: "monitoring", service: "monitoring", path: "/v1/metrics" }
};
var REGION = /^[a-z]{2,4}(-[a-z]+)+-[0-9]{1,2}$/;
var LOG_GROUP = /^[A-Za-z0-9._\-/#]{1,512}$/;
var LOG_STREAM = /^[\x20-\x29\x2b-\x39\x3b-\x7e]{1,512}$/;
var API_KEY = /^[\x21-\x7e]{1,4096}$/;
function text2(value, key) {
  if (value === void 0 || value === null) return void 0;
  if (typeof value !== "string") throw new SettingsError(`${key} must be text`);
  const trimmed = value.trim();
  return trimmed === "" ? void 0 : trimmed;
}
function regionOf(settings) {
  const region = text2(settings.region, "region");
  if (region === void 0) throw new SettingsError("set the region, such as us-east-1");
  if (!REGION.test(region)) throw new SettingsError("region is not an AWS region name");
  return region;
}
function logHeaders(group, stream, prefix) {
  if (group === void 0) return [];
  if (!LOG_GROUP.test(group)) {
    throw new SettingsError(`${prefix}log_group may hold only letters, digits and ._-/#`);
  }
  if (group === "aws/spans") {
    throw new SettingsError(`${prefix}log_group must not be aws/spans; leave it empty for that`);
  }
  const name = stream ?? "bookclerk";
  if (!LOG_STREAM.test(name)) {
    throw new SettingsError(`${prefix}log_stream must be visible characters without : or *`);
  }
  return [
    ["x-aws-log-group", group],
    ["x-aws-log-stream", name]
  ];
}
function resolveTarget(settings, signal, userAgent) {
  const region = regionOf(settings);
  const { host, service, path } = SERVICES[signal];
  const domain = region.startsWith("cn-") ? "amazonaws.com.cn" : "amazonaws.com";
  const headers = [["user-agent", userAgent]];
  if (signal === "logs") {
    const group = text2(settings.logGroup, "log_group");
    if (group === void 0) {
      throw new MissingLogGroupError("set log_group, a log group that exists, to send logs");
    }
    headers.push(...logHeaders(group, text2(settings.logStream, "log_stream"), ""));
  } else if (signal === "traces") {
    headers.push(
      ...logHeaders(
        text2(settings.tracesLogGroup, "traces_log_group"),
        text2(settings.tracesLogStream, "traces_log_stream"),
        "traces_"
      )
    );
  }
  const target = {
    url: `https://${host}.${region}.${domain}${path}`,
    region,
    service,
    headers
  };
  const apiKey = text2(settings.apiKeys?.[signal], `${signal}_api_key`);
  if (apiKey !== void 0) {
    if (!API_KEY.test(apiKey)) throw new SettingsError(`${signal}_api_key is not an API key`);
    target.apiKey = apiKey;
  }
  return target;
}

// src/version.ts
var VERSION = "0.1.0";

// src/index.ts
var LABEL = "cloudwatch destination";
var isolateFetch = (input, init) => fetch(input, init);
var chains = /* @__PURE__ */ new Map();
function credentialsFor(env) {
  const inputs = {
    secrets: env.SECRETS,
    hostEnv: env.HOST_ENV ?? {},
    hostFiles: env.HOST_FILES ?? {},
    fetch: isolateFetch,
    label: LABEL
  };
  const key = JSON.stringify([inputs.secrets, inputs.hostEnv, inputs.hostFiles]);
  return cachedSource(chains, key, () => credentialChain(inputs));
}
function credentialOutcome(err) {
  if (!(err instanceof PluginError3)) throw err;
  return err.code === "unavailable" ? { kind: "retry", value: { message: err.message } } : { kind: "failed", value: err.message };
}
var ObservabilityDestination = class extends ObservabilityDestinationEntrypoint {
  /**
   * The instance's settings, from its configuration and secrets.
   *
   * @returns The settings `cloudwatch.ts` reads.
   */
  settings() {
    const config = this.env.CONFIG;
    const secrets = this.env.SECRETS;
    return {
      region: config.region,
      logGroup: config.log_group,
      logStream: config.log_stream,
      tracesLogGroup: config.traces_log_group,
      tracesLogStream: config.traces_log_stream,
      apiKeys: {
        logs: secrets["logs_api_key"],
        traces: secrets["traces_api_key"],
        metrics: secrets["metrics_api_key"]
      }
    };
  }
  /**
   * Checks the settings and picks the credential source, without a
   * request, so a probe never sends.
   *
   * @returns Ready, or the first setting to fix.
   */
  health() {
    const settings = this.settings();
    try {
      regionOf(settings);
      const ready = [];
      let signing = false;
      for (const signal of ["logs", "traces", "metrics"]) {
        try {
          const target = resolveTarget(settings, signal, "");
          if (target.apiKey === void 0) signing = true;
          ready.push(signal);
        } catch (err) {
          if (!(err instanceof MissingLogGroupError)) throw err;
        }
      }
      if (signing) credentialsFor(this.env);
      return Promise.resolve({ ok: true, detail: `takes ${ready.join(", ")}` });
    } catch (err) {
      if (err instanceof SettingsError || err instanceof PluginError3) {
        return Promise.resolve({ ok: false, detail: err.message });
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
   * @returns `failed` for settings or credentials that cannot work,
   *   `retry` for a network failure or an unreachable metadata service,
   *   else what CloudWatch's answer means.
   */
  async send(signal, batch) {
    let target;
    try {
      target = resolveTarget(this.settings(), signal, `bookclerk-cloudwatch/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return { kind: "failed", value: err.message };
      throw err;
    }
    const unsupported = unsupportedEncoding(batch);
    if (unsupported !== void 0) return unsupported;
    if (target.apiKey !== void 0) {
      return postOtlp({
        url: target.url,
        headers: [...target.headers, ["authorization", `Bearer ${target.apiKey}`]],
        body: batch.body
      });
    }
    let credentials;
    try {
      credentials = await credentialsFor(this.env)();
    } catch (err) {
      return credentialOutcome(err);
    }
    const { url, region, service } = target;
    return postOtlp({
      url,
      headers: target.headers,
      body: batch.body,
      sign: async (headers, body2) => Object.entries(
        await signRequest(
          {
            method: "POST",
            url: new URL(url),
            headers: Object.fromEntries(headers),
            payloadSha256: await sha256Hex(body2),
            region,
            service,
            now: /* @__PURE__ */ new Date()
          },
          credentials
        )
      )
    });
  }
};
var CloudWatchPlugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "Amazon CloudWatch" };
  }
};
export {
  ObservabilityDestination,
  CloudWatchPlugin as default
};
