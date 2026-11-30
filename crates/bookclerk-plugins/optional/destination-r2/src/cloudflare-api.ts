/**
 * Readers for the Cloudflare API replies the guided setup gets, without
 * I/O, and the request bodies it sends.
 *
 * Every reply is the API's envelope (`success`, `errors`, `result`);
 * {@link parseEnvelope} reads it and the other readers check their
 * `result`. Ids are 32 hex digits, a minted token's value is printable
 * ASCII, and error messages are cut short and stripped of control
 * characters before they reach the setup screen. The `cloudflare_reply`
 * fuzz target drives these readers.
 */

/** Largest reply read, in bytes. */
export const MAX_API_REPLY_BYTES = 1024 * 1024;
/** Most entries a list result may hold. */
export const MAX_API_LIST_ENTRIES = 1000;
/** Most errors kept from a refusal. */
export const MAX_API_ERRORS = 4;
/** Longest error message kept, in characters. */
export const MAX_API_ERROR_MESSAGE_CHARS = 160;
/** Longest token value accepted, in bytes. */
export const MAX_TOKEN_VALUE_BYTES = 1024;
/** The error code of creating a bucket the account already owns. */
export const BUCKET_ALREADY_OWNED = 10004;
/** The permission group that reads and writes the objects of one bucket. */
export const BUCKET_ITEM_WRITE = "Workers R2 Storage Bucket Item Write";

/** Strict UTF-8, so a broken reply is refused rather than mangled. */
const STRICT_UTF8 = new TextDecoder("utf-8", { fatal: true });

/** One error of a refusal. */
export interface ApiFault {
  /** The numeric code, when given. */
  code: number | null;
  /** The message, cleaned. */
  message: string;
}

/** What went wrong reading a reply. */
export type ApiReplyErrorKind = "too_large" | "malformed" | "refused";

/** A reply the readers refused, or a refusal the API sent. */
export class ApiReplyError extends Error {
  /** Why. */
  readonly kind: ApiReplyErrorKind;
  /** The refusal's errors (empty unless `kind` is `refused`). */
  readonly faults: ApiFault[];

  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param detail - What was malformed (ignored for a refusal).
   * @param faults - A refusal's errors.
   */
  constructor(kind: ApiReplyErrorKind, detail: string, faults: ApiFault[] = []) {
    super(
      kind === "refused"
        ? `the Cloudflare API refused: ${faults.length === 0 ? "no reason given" : faults.map(faultText).join("; ")}`
        : kind === "too_large"
          ? `the Cloudflare API reply is over ${MAX_API_REPLY_BYTES} bytes`
          : `the Cloudflare API reply is malformed: ${detail}`,
    );
    this.name = "ApiReplyError";
    this.kind = kind;
    this.faults = faults;
  }

  /**
   * Whether the refusal carries `code`.
   *
   * @param code - The error code.
   * @returns `true` when one of its errors has it.
   */
  hasCode(code: number): boolean {
    return this.faults.some((fault) => fault.code === code);
  }
}

/**
 * One fault as text.
 *
 * @param fault - The fault.
 * @returns `code message`, or the message alone.
 */
function faultText(fault: ApiFault): string {
  return fault.code === null ? fault.message : `${fault.code} ${fault.message}`;
}

/**
 * A message fit for the setup screen: control characters as spaces, at
 * most {@link MAX_API_ERROR_MESSAGE_CHARS} characters, trimmed.
 *
 * @param text - The raw message.
 * @returns The cleaned message.
 */
export function cleanMessage(text: string): string {
  return [...text]
    .map((c) => {
      const code = c.codePointAt(0) ?? 0;
      return code < 0x20 || (code >= 0x7f && code <= 0x9f) ? " " : c;
    })
    .slice(0, MAX_API_ERROR_MESSAGE_CHARS)
    .join("")
    .trim();
}

/**
 * Whether `value` is a plain JSON object.
 *
 * @param value - Any value.
 * @returns `true` for an object that is not an array.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Whether `id` is 32 hex digits (either case).
 *
 * @param id - Any value.
 * @returns `true` when it is.
 */
export function isHexId(id: unknown): id is string {
  return typeof id === "string" && /^[0-9a-fA-F]{32}$/.test(id);
}

/**
 * Reads the API envelope.
 *
 * @param reply - The reply body.
 * @returns Its `result` (`null` when absent).
 * @throws {ApiReplyError} For an oversized or malformed reply, or a
 *   refusal (`success` false), with its first {@link MAX_API_ERRORS}
 *   errors.
 */
export function parseEnvelope(reply: Uint8Array): unknown {
  if (reply.length > MAX_API_REPLY_BYTES) throw new ApiReplyError("too_large", "");
  let value: unknown;
  try {
    value = JSON.parse(STRICT_UTF8.decode(reply)) as unknown;
  } catch (err) {
    throw new ApiReplyError("malformed", err instanceof Error ? err.message : "not JSON");
  }
  if (!isObject(value)) throw new ApiReplyError("malformed", "the reply is not an object");
  if (typeof value["success"] !== "boolean") {
    throw new ApiReplyError("malformed", "the reply does not say whether it succeeded");
  }
  const errors = value["errors"] ?? [];
  if (!Array.isArray(errors)) throw new ApiReplyError("malformed", "errors is not a list");
  if (!value["success"]) {
    throw new ApiReplyError(
      "refused",
      "",
      errors.slice(0, MAX_API_ERRORS).map((entry: unknown) => ({
        code:
          isObject(entry) && Number.isSafeInteger(entry["code"]) ? (entry["code"] as number) : null,
        message:
          isObject(entry) && typeof entry["message"] === "string"
            ? cleanMessage(entry["message"])
            : "",
      })),
    );
  }
  return value["result"] ?? null;
}

/**
 * A list result's entries.
 *
 * @param result - The result.
 * @returns The entries.
 * @throws {ApiReplyError} When it is not a list of objects within
 *   {@link MAX_API_LIST_ENTRIES}.
 */
function listOf(result: unknown): Record<string, unknown>[] {
  if (!Array.isArray(result)) throw new ApiReplyError("malformed", "the result is not a list");
  if (result.length > MAX_API_LIST_ENTRIES) {
    throw new ApiReplyError(
      "malformed",
      `the result lists more than ${MAX_API_LIST_ENTRIES} entries`,
    );
  }
  if (result.some((entry: unknown) => !isObject(entry))) {
    throw new ApiReplyError("malformed", "a list entry is not an object");
  }
  return result as Record<string, unknown>[];
}

/** One account the token reaches. */
export interface AccountSummary {
  /** The account id, lower case. */
  id: string;
  /** Its name, cleaned. */
  name: string;
}

/**
 * Reads an account list.
 *
 * @param reply - The reply body.
 * @returns The accounts, in order.
 * @throws {ApiReplyError} For a bad reply or an account without a valid id.
 */
export function parseAccounts(reply: Uint8Array): AccountSummary[] {
  return listOf(parseEnvelope(reply)).map((entry) => {
    const id = entry["id"];
    if (!isHexId(id)) throw new ApiReplyError("malformed", "an account id is not 32 hex digits");
    const name = entry["name"];
    return { id: id.toLowerCase(), name: typeof name === "string" ? cleanMessage(name) : "" };
  });
}

/** What creating the bucket came to. */
export type BucketCreated = "created" | "already_owned";

/**
 * Reads a bucket create reply; a bucket the account already owns is fine.
 *
 * @param reply - The reply body.
 * @returns Which.
 * @throws {ApiReplyError} For a bad reply or any other refusal.
 */
export function parseBucketCreated(reply: Uint8Array): BucketCreated {
  try {
    parseEnvelope(reply);
    return "created";
  } catch (err) {
    if (err instanceof ApiReplyError && err.hasCode(BUCKET_ALREADY_OWNED)) return "already_owned";
    throw err;
  }
}

/**
 * Finds a permission group by its exact name.
 *
 * @param reply - The reply body.
 * @param name - The group's name.
 * @returns The first such group's id, lower case, or `null` when none is
 *   listed.
 * @throws {ApiReplyError} For a bad reply, or a match without a valid id.
 */
export function findPermissionGroup(reply: Uint8Array, name: string): string | null {
  for (const entry of listOf(parseEnvelope(reply))) {
    if (entry["name"] !== name) continue;
    const id = entry["id"];
    if (!isHexId(id)) {
      throw new ApiReplyError("malformed", "a permission group id is not 32 hex digits");
    }
    return id.toLowerCase();
  }
  return null;
}

/** A token the setup minted. */
export interface MintedToken {
  /** Its id, lower case: the S3 access key id. */
  id: string;
  /** Its value (secret). */
  value: string;
}

/**
 * Reads a token create reply.
 *
 * @param reply - The reply body.
 * @returns The token.
 * @throws {ApiReplyError} For a bad reply or a missing or malformed id or
 *   value.
 */
export function parseMintedToken(reply: Uint8Array): MintedToken {
  const result = parseEnvelope(reply);
  if (!isObject(result) || !isHexId(result["id"])) {
    throw new ApiReplyError("malformed", "the token id is not 32 hex digits");
  }
  const value = result["value"];
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    value.length > MAX_TOKEN_VALUE_BYTES ||
    !/^[\x21-\x7e]+$/.test(value)
  ) {
    throw new ApiReplyError("malformed", "the token value is not usable");
  }
  return { id: result["id"].toLowerCase(), value };
}

/**
 * Reads a reply that only says whether the call succeeded.
 *
 * @param reply - The reply body.
 * @throws {ApiReplyError} For a bad reply or a refusal.
 */
export function parseDone(reply: Uint8Array): void {
  parseEnvelope(reply);
}

/**
 * Checks a bucket name R2 accepts.
 *
 * @param name - The name.
 * @returns The problem, or `null`.
 */
export function bucketNameProblem(name: string): string | null {
  if (name.length < 3 || name.length > 63) return "a bucket name is 3 to 63 characters";
  if (!/^[a-z0-9-]+$/.test(name)) {
    return "a bucket name holds only lowercase letters, digits and hyphens";
  }
  if (name.startsWith("-") || name.endsWith("-")) {
    return "a bucket name does not start or end with a hyphen";
  }
  return null;
}

/**
 * The resource key of one bucket in a token policy.
 *
 * @param account - The account id.
 * @param jurisdiction - `default`, `eu` or `fedramp`.
 * @param bucket - The bucket.
 * @returns The resource key.
 */
export function bucketResource(account: string, jurisdiction: string, bucket: string): string {
  return `com.cloudflare.edge.r2.bucket.${account}_${jurisdiction}_${bucket}`;
}

/**
 * The body of a token create call: one policy allowing one group on one
 * resource.
 *
 * @param name - The token's name in the dashboard.
 * @param group - The permission group id.
 * @param resource - The resource key.
 * @returns The JSON body.
 */
export function tokenRequest(name: string, group: string, resource: string): unknown {
  return {
    name,
    policies: [
      { effect: "allow", permission_groups: [{ id: group }], resources: { [resource]: "*" } },
    ],
  };
}
