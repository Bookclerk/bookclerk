/**
 * Readers for the AWS credential sources the guest is handed, without I/O.
 *
 * - {@link parseIni} reads the shared `~/.aws/credentials` and
 *   `~/.aws/config` files (the host reads them, read-only, once the
 *   operator approves them), and {@link resolveProfile} picks one profile's
 *   static keys out of the two, the way the AWS SDKs do.
 * - {@link parseInstanceCredentials} reads the JSON the EC2 instance
 *   metadata service and the ECS container endpoint answer with.
 *
 * Everything here reads text from outside Bookclerk, so each reader is
 * bounded, never throws anything but {@link AwsConfigError}, and checks
 * what it returns: key ids, secrets and tokens are header-safe and
 * bounded. The `aws_config` fuzz target drives these readers.
 *
 * Profiles that need another service to turn into keys (assume-role,
 * SSO, `credential_process`, web identity) are recognized and refused by
 * name rather than skipped, so an operator learns why the profile did not
 * work.
 */

/** Largest shared file read, in bytes (the host hands over at most 16 KiB). */
export const MAX_INI_BYTES = 64 * 1024;
/** Most sections read from one file. */
export const MAX_INI_SECTIONS = 256;
/** Most keys read from one section. */
export const MAX_INI_KEYS = 256;
/** Largest instance-credentials reply read, in bytes. */
export const MAX_INSTANCE_REPLY_BYTES = 16 * 1024;
/** Longest access key id accepted. */
export const MAX_ACCESS_KEY_ID_CHARS = 128;
/** Longest secret access key accepted. */
export const MAX_SECRET_KEY_CHARS = 256;
/** Longest session token accepted. */
export const MAX_SESSION_TOKEN_CHARS = 8192;
/** Longest profile name accepted. */
export const MAX_PROFILE_CHARS = 128;

/** Why a credential source could not be read. */
export type AwsConfigErrorKind = "too_large" | "malformed" | "unsupported" | "bad_key";

/** A credential source that could not be read; see {@link AwsConfigErrorKind}. */
export class AwsConfigError extends Error {
  /** What went wrong. */
  readonly kind: AwsConfigErrorKind;

  /**
   * An error.
   *
   * @param kind - What went wrong.
   * @param message - Detail for the operator (never a secret).
   */
  constructor(kind: AwsConfigErrorKind, message: string) {
    super(message);
    this.kind = kind;
    this.name = "AwsConfigError";
  }
}

/** A long-term or temporary AWS access key. */
export interface AwsKey {
  /** The access key id. */
  accessKeyId: string;
  /** The secret access key. */
  secretAccessKey: string;
  /** The session token of temporary credentials. */
  sessionToken?: string;
  /** When temporary credentials expire, as Unix milliseconds. */
  expiresAtMs?: number;
}

/** One INI file: section name to its keys (names lower case). */
export type IniFile = Map<string, Map<string, string>>;

/** What a profile resolves to. */
export type ProfileAnswer =
  | {
      /** The profile holds static keys. */
      kind: "key";
      /** The keys. */
      key: AwsKey;
    }
  | {
      /** The profile exists but needs a source this guest does not run. */
      kind: "unsupported";
      /** What it needs, for the operator. */
      what: string;
    }
  | {
      /**
       * The profile exists but names no credentials at all (only a region,
       * say), so the chain goes on as if it were missing.
       */
      kind: "noKey";
    }
  | {
      /** Neither file names the profile. */
      kind: "missing";
    };

/**
 * Whether `value` may be sent in a header: printable ASCII, no spaces.
 *
 * @param value - The text.
 * @param max - Longest accepted.
 * @returns `true` when it may.
 */
function headerToken(value: string, max: number): boolean {
  return value.length > 0 && value.length <= max && /^[\x21-\x7e]+$/.test(value);
}

/**
 * Checks and builds a key.
 *
 * @param accessKeyId - The id.
 * @param secretAccessKey - The secret.
 * @param sessionToken - The token, or `undefined`.
 * @returns The key.
 * @throws {AwsConfigError} `bad_key` when a part is empty, too long or not
 *   header-safe.
 */
export function checkedKey(
  accessKeyId: string,
  secretAccessKey: string,
  sessionToken: string | undefined,
): AwsKey {
  if (!headerToken(accessKeyId, MAX_ACCESS_KEY_ID_CHARS)) {
    throw new AwsConfigError("bad_key", "the access key id is empty or not a valid header value");
  }
  if (!headerToken(secretAccessKey, MAX_SECRET_KEY_CHARS)) {
    throw new AwsConfigError("bad_key", "the secret access key is empty or too long");
  }
  const key: AwsKey = { accessKeyId, secretAccessKey };
  if (sessionToken !== undefined && sessionToken !== "") {
    if (!headerToken(sessionToken, MAX_SESSION_TOKEN_CHARS)) {
      throw new AwsConfigError("bad_key", "the session token is too long or not a header value");
    }
    key.sessionToken = sessionToken;
  }
  return key;
}

/**
 * Reads an AWS shared credentials or config file.
 *
 * Lines are `[section]`, `key = value`, comments starting with `#` or `;`,
 * or blank. A line indented deeper than the key line above it continues
 * that key (a nested block such as `s3 =` followed by an indented
 * `addressing_style = path`), as Python's `configparser` reads it; nested
 * values are not credentials and are dropped. Keys indented alike, or
 * indented under a section header, are ordinary keys. Key names are lower case; a repeated
 * key keeps its last value, and a repeated section adds to the first.
 * Lines before the first section are ignored, as the AWS SDKs do.
 *
 * @param text - The file's contents.
 * @returns The sections.
 * @throws {AwsConfigError} `too_large` past {@link MAX_INI_BYTES},
 *   {@link MAX_INI_SECTIONS} or {@link MAX_INI_KEYS}; `malformed` for a line
 *   that is none of the above.
 */
export function parseIni(text: string): IniFile {
  if (text.length > MAX_INI_BYTES) {
    throw new AwsConfigError("too_large", `the file is over ${MAX_INI_BYTES} bytes`);
  }
  const out: IniFile = new Map();
  let section: Map<string, string> | null = null;
  // The indent of the last key line in this section, which a deeper
  // indented line continues; `null` before the section's first key.
  let keyIndent: number | null = null;
  let lineNumber = 0;
  for (const raw of text.split(/\r?\n/)) {
    lineNumber++;
    const line = raw.replace(/^﻿/, "");
    const trimmed = line.trim();
    if (trimmed === "" || trimmed.startsWith("#") || trimmed.startsWith(";")) continue;
    const indent = /^[ \t]*/.exec(line)?.[0].length ?? 0;
    if (keyIndent !== null && indent > keyIndent) {
      // Indented deeper than the key above: its continuation (a nested
      // block), not a credential.
      continue;
    }
    if (trimmed.startsWith("[")) {
      const close = trimmed.indexOf("]");
      const rest = close < 0 ? "" : trimmed.slice(close + 1).trim();
      if (close < 0 || (rest !== "" && !rest.startsWith("#") && !rest.startsWith(";"))) {
        throw new AwsConfigError("malformed", `line ${lineNumber}: unclosed section header`);
      }
      const name = trimmed.slice(1, close).trim().replace(/\s+/g, " ");
      if (name === "") throw new AwsConfigError("malformed", `line ${lineNumber}: empty section`);
      let found = out.get(name);
      if (found === undefined) {
        if (out.size >= MAX_INI_SECTIONS) {
          throw new AwsConfigError("too_large", `more than ${MAX_INI_SECTIONS} sections`);
        }
        found = new Map();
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
    // An inline comment needs whitespace before it, so a secret holding
    // `#` or `;` is kept.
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

/**
 * Whether `name` may name a profile: printable, no brackets, bounded.
 *
 * @param name - The profile name.
 * @returns `true` when it may.
 */
export function isProfileName(name: string): boolean {
  return (
    name.length > 0 &&
    name.length <= MAX_PROFILE_CHARS &&
    name === name.trim() &&
    /^[\x20-\x7e]+$/.test(name) &&
    !/[[\]]/.test(name)
  );
}

/** Keys that make a profile assume a role. */
const ROLE_KEYS = ["role_arn", "source_profile", "credential_source"];
/** Keys of an IAM Identity Center (SSO) profile. */
const SSO_KEYS = ["sso_session", "sso_start_url", "sso_account_id", "sso_role_name"];

/**
 * One profile's static keys, read from the shared credentials and config
 * files as the AWS SDKs read them: the credentials file's
 * `[<profile>]` first, then the config file's `[profile <profile>]` (or
 * `[default]`). A profile that assumes a role, uses SSO or reads a web
 * identity token is `unsupported` even when it also holds static keys,
 * since the AWS SDKs would not use those keys; one without keys that runs
 * a `credential_process` is `unsupported` too, and one with no credential
 * settings at all (only a region) is `noKey`.
 *
 * @param credentials - The parsed credentials file, or `null`.
 * @param config - The parsed config file, or `null`.
 * @param profile - The profile name.
 * @returns What the profile resolves to.
 * @throws {AwsConfigError} `bad_key` for a profile whose keys are broken,
 *   and `malformed` for one that holds only half a key.
 */
export function resolveProfile(
  credentials: IniFile | null,
  config: IniFile | null,
  profile: string,
): ProfileAnswer {
  const fromCredentials = credentials?.get(profile);
  const fromConfig =
    config?.get(profile === "default" ? "default" : `profile ${profile}`) ??
    (profile === "default" ? config?.get("profile default") : undefined);
  if (fromCredentials === undefined && fromConfig === undefined) return { kind: "missing" };
  const sections = [fromCredentials, fromConfig].filter(
    (s): s is Map<string, string> => s !== undefined,
  );
  const read = (key: string): string | undefined => {
    for (const section of sections) {
      const value = section.get(key);
      if (value !== undefined && value !== "") return value;
    }
    return undefined;
  };
  // As in the AWS SDKs, a role, web identity or SSO setting wins over
  // static keys in the same profile, so such a profile is refused rather
  // than run under its base keys.
  if (ROLE_KEYS.some((key) => read(key) !== undefined)) {
    return { kind: "unsupported", what: "assuming a role (role_arn)" };
  }
  if (SSO_KEYS.some((key) => read(key) !== undefined)) {
    return { kind: "unsupported", what: "IAM Identity Center (SSO)" };
  }
  if (read("web_identity_token_file") !== undefined) {
    return { kind: "unsupported", what: "a web identity token" };
  }
  const id = read("aws_access_key_id");
  const secret = read("aws_secret_access_key");
  if (id !== undefined && secret !== undefined) {
    return { kind: "key", key: checkedKey(id, secret, read("aws_session_token")) };
  }
  if (id !== undefined || secret !== undefined) {
    throw new AwsConfigError(
      "malformed",
      `profile ${profile} has only one of aws_access_key_id and aws_secret_access_key`,
    );
  }
  if (read("credential_process") !== undefined) {
    return { kind: "unsupported", what: "credential_process" };
  }
  return { kind: "noKey" };
}

/**
 * Reads the credentials JSON the EC2 instance metadata service
 * (`iam/security-credentials/<role>`) or the ECS container credentials
 * endpoint answers with.
 *
 * @param bytes - The reply body.
 * @returns The temporary key, with its expiry.
 * @throws {AwsConfigError} `too_large`, `malformed` (not JSON, not an
 *   object, a `Code` other than `Success`, or a missing or unreadable
 *   `Expiration`), or `bad_key`.
 */
export function parseInstanceCredentials(bytes: Uint8Array): AwsKey {
  if (bytes.length > MAX_INSTANCE_REPLY_BYTES) {
    throw new AwsConfigError("too_large", `the reply is over ${MAX_INSTANCE_REPLY_BYTES} bytes`);
  }
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes)) as unknown;
  } catch {
    throw new AwsConfigError("malformed", "the credentials reply is not JSON");
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new AwsConfigError("malformed", "the credentials reply is not an object");
  }
  const record = value as Record<string, unknown>;
  const code = record["Code"];
  if (code !== undefined && code !== "Success") {
    throw new AwsConfigError(
      "malformed",
      `the credentials reply says ${typeof code === "string" ? code.slice(0, 64) : "not Success"}`,
    );
  }
  const text = (name: string): string => {
    const field = record[name];
    if (typeof field !== "string") {
      throw new AwsConfigError("malformed", `the credentials reply has no ${name}`);
    }
    return field;
  };
  const key = checkedKey(text("AccessKeyId"), text("SecretAccessKey"), text("Token"));
  const expires = Date.parse(text("Expiration"));
  if (!Number.isFinite(expires) || expires <= 0) {
    throw new AwsConfigError("malformed", "the credentials reply has an unreadable Expiration");
  }
  key.expiresAtMs = expires;
  return key;
}

/**
 * The role name the instance metadata service lists first.
 *
 * @param text - The `iam/security-credentials/` reply.
 * @returns The role name.
 * @throws {AwsConfigError} `malformed` when no line is a usable role name.
 */
export function parseRoleList(text: string): string {
  if (text.length > MAX_INSTANCE_REPLY_BYTES) {
    throw new AwsConfigError("too_large", `the reply is over ${MAX_INSTANCE_REPLY_BYTES} bytes`);
  }
  const role = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find((line) => line !== "");
  // IAM role names: letters, digits and +=,.@_- (1 to 64).
  if (role === undefined || !/^[A-Za-z0-9+=,.@_-]{1,64}$/.test(role)) {
    throw new AwsConfigError("malformed", "the instance has no usable IAM role");
  }
  return role;
}
