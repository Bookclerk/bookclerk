/**
 * SMTP submission, with no I/O of its own.
 *
 * Everything the notifier reads from outside is parsed here: the server's
 * replies (RFC 5321 section 4.2), its EHLO capabilities, a patron's address
 * document and the operator's addresses. {@link Session} is the client's
 * state machine: it is fed one reply at a time and answers with the next
 * thing to write, a TLS upgrade, or the end. `client.ts` only moves bytes,
 * so the unit tests and the fuzzer drive the same code the guest runs.
 *
 * No error text carries an address, a credential, the message or the
 * server's own reply text: those may be personal or secret. Errors name the
 * step and the reply code only.
 *
 * @module
 */

import { base64Text, charCount, trimWhiteSpace } from "@bookclerk/email/mime";

/** Longest reply line accepted, in bytes (RFC 5321 allows 512; servers run longer). */
export const MAX_REPLY_LINE_BYTES = 2048;

/** Most lines one reply may have. */
export const MAX_REPLY_LINES = 128;

/** Longest address accepted, in characters (RFC 5321's path limit less the brackets). */
export const MAX_EMAIL_CHARS = 254;

/** Longest local part accepted, in characters (RFC 5321 section 4.5.3.1.1). */
export const MAX_LOCAL_PART_CHARS = 64;

/** Longest address document accepted, in bytes (the ABI's `maxNotifierAddressBytes`). */
export const MAX_ADDRESS_BYTES = 4096;

/** Most recipients the `to` setting may list. */
export const MAX_CHANNEL_RECIPIENTS = 10;

/** The wire codes a failure here carries; the host maps them to retry or give up. */
export type FailureCode =
  "invalid_params" | "unavailable" | "forbidden" | "not_found" | "network_not_granted";

/**
 * A failure with the plugin error code the host acts on: `unavailable` is
 * retried, the rest are not. The message never carries an address, a
 * credential, the message or reply text.
 */
export class SmtpFailure extends Error {
  /** Wire code. */
  readonly code: FailureCode;

  /**
   * Creates a failure.
   *
   * @param code - Wire code.
   * @param message - What went wrong, without personal or secret values.
   */
  constructor(code: FailureCode, message: string) {
    super(message);
    this.name = "SmtpFailure";
    this.code = code;
  }
}

/**
 * An `invalid_params` failure.
 *
 * @param message - What is wrong, without the value.
 * @returns The failure.
 */
export function invalid(message: string): SmtpFailure {
  return new SmtpFailure("invalid_params", message);
}

/**
 * An `unavailable` failure: retried by the host.
 *
 * @param message - What went wrong, without reply text.
 * @returns The failure.
 */
export function unavailable(message: string): SmtpFailure {
  return new SmtpFailure("unavailable", message);
}

/**
 * How the connection is protected:
 *
 * - `starttls`: plain at first, upgraded by `STARTTLS` before anything else
 *   is sent (usually port 587). TLS is required: a server that does not
 *   offer it gets nothing.
 * - `tls`: TLS from the first byte (usually port 465).
 * - `none`: no TLS, for a relay on a network the operator trusts; never with
 *   credentials.
 */
export type Security = "starttls" | "tls" | "none";

/**
 * Parses the `security` setting.
 *
 * @param value - The setting.
 * @returns The mode.
 * @throws {SmtpFailure} `invalid_params` for anything but `starttls`, `tls` or `none`.
 */
export function parseSecurity(value: string): Security {
  if (value === "starttls" || value === "tls" || value === "none") return value;
  throw invalid("the security setting is not starttls, tls or none");
}

// ---------------------------------------------------------------------------
// Replies
// ---------------------------------------------------------------------------

/** One complete server reply. */
export interface Reply {
  /** Three-digit reply code, 200 to 599. */
  readonly code: number;
  /** Each line's text after the code and separator, in order (invalid UTF-8 replaced); at least one. */
  readonly lines: readonly string[];
}

/** Lossy UTF-8 decoder for reply text. */
const LOSSY = new TextDecoder("utf-8", { fatal: false });

/**
 * Splits one reply line into its code, separator and text.
 *
 * @param line - One line without its line ending.
 * @returns The code, the separator (`" "`, `"-"`, or `undefined` for a bare
 *   code) and the text, or `undefined` when the line is not a reply line.
 */
function splitReplyLine(
  line: Uint8Array,
): { code: number; separator: string | undefined; text: Uint8Array } | undefined {
  if (line.length < 3) return undefined;
  const a = line[0]!;
  const b = line[1]!;
  const c = line[2]!;
  const digit = (x: number): boolean => x >= 0x30 && x <= 0x39;
  if (a < 0x32 || a > 0x35 || !digit(b) || !digit(c)) return undefined;
  const code = (a - 0x30) * 100 + (b - 0x30) * 10 + (c - 0x30);
  if (line.length === 3) return { code, separator: undefined, text: line.subarray(3) };
  const sep = line[3]!;
  if (sep !== 0x20 && sep !== 0x2d) return undefined;
  return { code, separator: sep === 0x20 ? " " : "-", text: line.subarray(4) };
}

/**
 * Takes the first complete reply off the front of what the server has sent.
 *
 * Lines end in CRLF (a bare LF is accepted too). Every line of a reply has
 * the same code; all but the last put a hyphen after it. A line is a code
 * of `2`-`5` and two digits, then a space, a hyphen or nothing.
 *
 * @param buffer - Unread bytes from the server.
 * @returns The reply and how many bytes it took, or `undefined` while it is
 *   incomplete.
 * @throws {SmtpFailure} `unavailable` when the bytes are not a reply, a line
 *   is longer than {@link MAX_REPLY_LINE_BYTES}, a reply mixes codes or has
 *   more than {@link MAX_REPLY_LINES} lines.
 */
export function readReply(buffer: Uint8Array): { reply: Reply; used: number } | undefined {
  const lines: string[] = [];
  let code: number | undefined;
  let at = 0;
  for (;;) {
    const offset = buffer.indexOf(0x0a, at);
    if (offset < 0) {
      if (buffer.length - at > MAX_REPLY_LINE_BYTES) {
        throw unavailable("the server sent a reply line that is too long");
      }
      return undefined;
    }
    let line = buffer.subarray(at, offset);
    if (line.length > 0 && line[line.length - 1] === 0x0d) line = line.subarray(0, line.length - 1);
    if (line.length > MAX_REPLY_LINE_BYTES) {
      throw unavailable("the server sent a reply line that is too long");
    }
    const split = splitReplyLine(line);
    if (split === undefined)
      throw unavailable("the server sent something that is not an SMTP reply");
    if (code !== undefined && code !== split.code)
      throw unavailable("the server sent a reply with mixed codes");
    code = split.code;
    lines.push(LOSSY.decode(split.text));
    at = offset + 1;
    if (split.separator !== "-") return { reply: { code: split.code, lines }, used: at };
    if (lines.length >= MAX_REPLY_LINES)
      throw unavailable("the server sent a reply with too many lines");
  }
}

/** What an EHLO reply says the server supports. */
export interface Capabilities {
  /** `STARTTLS` is offered. */
  readonly starttls: boolean;
  /** SASL mechanisms from `AUTH`, upper-case. */
  readonly auth: ReadonlySet<string>;
  /** `SIZE` limit in bytes, when the server states one above zero. */
  readonly size: number | undefined;
  /** `DSN` is offered (RFC 3461): the server takes delivery-notice options. */
  readonly dsn: boolean;
}

/**
 * ASCII upper case, leaving other characters alone (as Rust's
 * `to_ascii_uppercase`).
 *
 * @param text - Any text.
 * @returns The text with `a`-`z` upper-cased.
 */
function asciiUpper(text: string): string {
  return text.replace(/[a-z]+/g, (s) => s.toUpperCase());
}

/**
 * ASCII lower case, leaving other characters alone.
 *
 * @param text - Any text.
 * @returns The text with `A`-`Z` lower-cased.
 */
export function asciiLower(text: string): string {
  return text.replace(/[A-Z]+/g, (s) => s.toLowerCase());
}

/**
 * Reads the extensions an EHLO reply lists (RFC 5321 section 4.1.1.1). The
 * first line is the server's greeting; each later line is a keyword and its
 * parameters. Unknown keywords are ignored.
 *
 * @param reply - A 250 reply to EHLO.
 * @returns What the server offers.
 */
export function parseEhlo(reply: Reply): Capabilities {
  let starttls = false;
  const auth = new Set<string>();
  let size: number | undefined;
  let dsn = false;
  for (const line of reply.lines.slice(1)) {
    // `AUTH=LOGIN PLAIN` is an old spelling some servers still send.
    const words = line.split(/[ =]/).filter((w) => w !== "");
    const keyword = asciiUpper(words[0] ?? "");
    if (keyword === "STARTTLS") {
      starttls = true;
    } else if (keyword === "DSN") {
      dsn = true;
    } else if (keyword === "AUTH") {
      for (const mech of words.slice(1)) {
        if (mech.length >= 1 && mech.length <= 20 && /^[A-Za-z0-9_-]+$/.test(mech))
          auth.add(asciiUpper(mech));
      }
    } else if (keyword === "SIZE") {
      const limit = words[1];
      if (limit !== undefined && /^[0-9]{1,15}$/.test(limit)) {
        const n = Number(limit);
        size = n > 0 ? n : undefined;
      }
    }
  }
  return { starttls, auth, size, dsn };
}

/** An enhanced status code (RFC 3463) at the start of a reply's text. */
const ENHANCED_STATUS = /^([245])\.([0-9]{1,3})\.([0-9]{1,3})(?= |$)/;

/**
 * A reply's machine code, for the delivery log: the reply code, and the
 * enhanced status code when the text starts with one of the same class
 * (`550 5.1.1`). Never any other part of the server's text.
 *
 * @param reply - The reply.
 * @returns The code.
 */
export function statusCode(reply: Reply): string {
  const enhanced = ENHANCED_STATUS.exec(reply.lines[0] ?? "");
  return enhanced !== null && Number(enhanced[1]) === Math.floor(reply.code / 100)
    ? `${reply.code} ${enhanced[0]}`
    : String(reply.code);
}

/** Longest `ENVID` a server must take, in characters (RFC 3461 section 4.4). */
const MAX_ENVID_CHARS = 100;

/**
 * Writes text as `xtext` (RFC 3461 section 4), the form ESMTP parameters
 * carry it in: printable ASCII as is, but `+` and `=` as `+` and two hex
 * digits.
 *
 * @param text - Printable ASCII text without spaces.
 * @returns The encoded text, or `undefined` when it has another character
 *   or comes out longer than an `ENVID` may be.
 */
export function envelopeId(text: string): string | undefined {
  if (text === "" || !/^[!-~]+$/.test(text)) return undefined;
  const encoded = text.replace(/[+=]/g, (c) => (c === "+" ? "+2B" : "+3D"));
  return encoded.length <= MAX_ENVID_CHARS ? encoded : undefined;
}

// ---------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------

/** RFC 5322 `atext`, the characters of a dot-atom. */
const ATEXT = /^[A-Za-z0-9!#$%&'*+/=?^_`{|}~-]+$/;

/** One DNS label: letters, digits and inner hyphens, 1 to 63 characters. */
const LABEL = /^(?!-)[A-Za-z0-9-]{1,63}(?<!-)$/;

/**
 * Parses one email address: an ASCII dot-atom local part, `@`, and a host
 * name of two or more labels whose last is not all digits. Quoted local
 * parts, address literals and non-ASCII addresses are refused, so the
 * address is safe inside `<...>` on a command line and in a header.
 *
 * @param raw - The address as written; surrounding white space is dropped.
 * @param what - What the value is, for the error ("the from_address setting").
 * @returns The address with its domain in lower case.
 * @throws {SmtpFailure} `invalid_params` when it is not such an address.
 */
export function parseEmail(raw: string, what: string): string {
  const text = trimWhiteSpace(raw);
  if (text === "") throw invalid(`${what} is empty`);
  if (charCount(text) > MAX_EMAIL_CHARS)
    throw invalid(`${what} is longer than ${MAX_EMAIL_CHARS} characters`);
  const at = text.lastIndexOf("@");
  if (at < 0) throw invalid(`${what} is not an email address`);
  const local = text.slice(0, at);
  const domain = text.slice(at + 1);
  const localOk =
    new TextEncoder().encode(local).length >= 1 &&
    new TextEncoder().encode(local).length <= MAX_LOCAL_PART_CHARS &&
    local.split(".").every((atom) => ATEXT.test(atom));
  if (!localOk) throw invalid(`${what} is not an email address this notifier can send to`);
  const labels = domain.split(".");
  const hostOk =
    labels.length >= 2 &&
    labels.every((label) => LABEL.test(label)) &&
    !/^[0-9]+$/.test(labels[labels.length - 1]!);
  if (!hostOk) throw invalid(`${what} does not end in a host name`);
  return `${local}@${asciiLower(domain)}`;
}

/** A patron's address, checked. */
export interface Address {
  /** The document the host saves: `{"email": ...}` with the address normalised. */
  readonly addressJson: string;
  /** The address. */
  readonly email: string;
}

/**
 * Parses a patron's address document: a JSON object whose only field is
 * `email`, a string.
 *
 * @param addressJson - The document as entered.
 * @returns The checked address.
 * @throws {SmtpFailure} `invalid_params` when the document or the address is unusable.
 */
export function parseAddress(addressJson: string): Address {
  if (new TextEncoder().encode(addressJson).length > MAX_ADDRESS_BYTES) {
    throw invalid(`the address is longer than ${MAX_ADDRESS_BYTES} bytes`);
  }
  let doc: unknown;
  try {
    doc = JSON.parse(addressJson);
  } catch {
    throw invalid("the address is not JSON");
  }
  if (typeof doc !== "object" || doc === null || Array.isArray(doc))
    throw invalid("the address is not a JSON object");
  const fields = doc as Record<string, unknown>;
  if (Object.keys(fields).some((key) => key !== "email"))
    throw invalid("the address has a field other than email");
  const email = fields["email"];
  if (typeof email !== "string") throw invalid("the address needs an email");
  const parsed = parseEmail(email, "the email address");
  return { addressJson: JSON.stringify({ email: parsed }), email: parsed };
}

/**
 * Parses the `to` setting: addresses separated by commas, semicolons or
 * white space.
 *
 * @param raw - The setting.
 * @returns The addresses, in order, without repeats.
 * @throws {SmtpFailure} `invalid_params` when it names none, more than
 *   {@link MAX_CHANNEL_RECIPIENTS}, or a bad address.
 */
export function parseRecipients(raw: string): string[] {
  const parts = raw
    .split(/[,;\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/u)
    .filter((part) => part !== "");
  if (parts.length === 0) throw invalid("the to setting names no address");
  if (parts.length > MAX_CHANNEL_RECIPIENTS) {
    throw invalid(`the to setting names more than ${MAX_CHANNEL_RECIPIENTS} addresses`);
  }
  const out: string[] = [];
  parts.forEach((part, i) => {
    const email = parseEmail(part, `address ${i + 1} of the to setting`);
    if (!out.includes(email)) out.push(email);
  });
  return out;
}

/** A TCP destination. */
export interface HostPort {
  /** Host name or address, without brackets. */
  readonly hostname: string;
  /** Port, 1 to 65535. */
  readonly port: number;
}

/**
 * Splits a granted destination, `host:port` or `[v6]:port`, as the host
 * states it in the network grant.
 *
 * @param destination - The destination.
 * @returns Host and port.
 * @throws {SmtpFailure} `invalid_params` when it has no usable host or port.
 */
export function splitHostPort(destination: string): HostPort {
  const bad = (): SmtpFailure => invalid("the server destination has no usable host and port");
  const colon = destination.lastIndexOf(":");
  if (colon < 0) throw bad();
  const host = destination.slice(0, colon);
  const port = destination.slice(colon + 1);
  let hostname: string;
  if (host.startsWith("[")) {
    const inner = host.slice(1);
    if (!inner.endsWith("]")) throw bad();
    const v6 = inner.slice(0, -1);
    if (!/^[0-9A-Fa-f:.]+$/.test(v6)) throw bad();
    hostname = v6;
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

/**
 * Applies SMTP's transparency rule (RFC 5321 section 4.5.2) and the end of
 * data: a line starting with `.` gets another, and the data ends in
 * `CRLF.CRLF`.
 *
 * @param message - The message, every line ending in CRLF.
 * @returns What to write after the 354 reply to DATA.
 */
export function dotStuff(message: string): string {
  const out: string[] = [];
  let start = 0;
  while (start < message.length) {
    const nl = message.indexOf("\r\n", start);
    const end = nl < 0 ? message.length : nl + 2;
    if (message.charCodeAt(start) === 0x2e) out.push(".");
    out.push(message.slice(start, end));
    start = end;
  }
  let joined = out.join("");
  if (!joined.endsWith("\r\n")) joined += "\r\n";
  return `${joined}.\r\n`;
}

// ---------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------

/**
 * What the session asks the caller to do next:
 *
 * - `write`: write these ASCII bytes and wait for the next reply.
 * - `starttls`: upgrade the connection to TLS, then call
 *   {@link Session.tlsStarted}.
 * - `done`: write these bytes (`QUIT`) and close: every recipient has its
 *   {@link RecipientResult}.
 */
export type Step =
  | { readonly kind: "write"; readonly data: string }
  | { readonly kind: "starttls" }
  | { readonly kind: "done"; readonly data: string };

/** Credentials for `AUTH`; never printed or logged. */
export interface Credentials {
  /** User name. */
  readonly username: string;
  /** Password. */
  readonly password: string;
}

/** What one session sends. */
export interface SessionOptions {
  /** How the connection is protected. */
  readonly security: Security;
  /** Name the client gives in EHLO. */
  readonly heloName: string;
  /** Credentials, when the server needs them. */
  readonly credentials: Credentials | undefined;
  /** Envelope sender, checked. */
  readonly from: string;
  /** Envelope recipients, checked; at least one. */
  readonly recipients: readonly string[];
  /** The message, built by `buildMessage`. */
  readonly message: string;
  /**
   * Asks the server to send delivery notices (RFC 3461) for a recipient it
   * can't reach or is late to; the value identifies the message in them.
   * Left out, or when the server has no `DSN`, nothing is asked. A notice is
   * mail of its own to the envelope sender, with the headers only.
   */
  readonly noticesFor?: string;
  /**
   * Answer a refusal in {@link Session.results} even for the only recipient;
   * with several recipients it always is.
   */
  readonly perRecipient?: boolean;
}

/**
 * How far one recipient's copy got:
 *
 * - `accepted`: the server took responsibility for it. It may still bounce.
 * - `deferred`: refused for now (a 4xx reply).
 * - `rejected`: refused for good (a 5xx reply).
 * - `ambiguous`: the whole message was written and the answer never came,
 *   so the server may or may not have it.
 */
export type RecipientState = "accepted" | "deferred" | "rejected" | "ambiguous";

/** What the session came to for one recipient. */
export interface RecipientResult {
  /** The address. */
  readonly email: string;
  /** How far its copy got. */
  readonly state: RecipientState;
  /** The refusing reply's {@link statusCode}. */
  readonly code: string | undefined;
}

/** Which reply the session waits for. */
type State =
  | "greeting"
  | "ehlo"
  | "starttls"
  | "tls"
  | "auth"
  | "authLogin"
  | "authUser"
  | "mail"
  | "rcpt"
  | "data"
  | "sent"
  | "refused"
  | "finished";

/**
 * Maps a reply that is not the one expected to a failure.
 *
 * @param code - The reply code.
 * @param step - The step, for the error ("the recipient").
 * @returns The failure.
 */
function refusal(code: number, step: string): SmtpFailure {
  if (code === 421) return unavailable(`the server closed the session at ${step} (421)`);
  if (code >= 400 && code <= 499) return unavailable(`the server deferred ${step} (${code})`);
  if (code >= 500 && code <= 599) return invalid(`the server refused ${step} (${code})`);
  return unavailable(`the server answered ${step} unexpectedly (${code})`);
}

/**
 * Maps a refused AUTH to a failure.
 *
 * @param code - The reply code.
 * @returns The failure.
 */
function authRefusal(code: number): SmtpFailure {
  if (code === 530 || code === 534 || code === 535 || code === 538) {
    return new SmtpFailure("forbidden", `the server refused the user name or password (${code})`);
  }
  return refusal(code, "AUTH");
}

/** UTF-8 encoder for sizes. */
const UTF8 = new TextEncoder();

/**
 * The client side of one SMTP submission: greeting, EHLO, STARTTLS and EHLO
 * again, AUTH, MAIL, one RCPT per recipient, DATA, the message, QUIT.
 *
 * Credentials are sent only once the connection is TLS, so a server that
 * does not offer STARTTLS (or a meddler that strips it) gets none; `none`
 * security with credentials is refused up front.
 */
export class Session {
  /** The options. */
  readonly #opts: SessionOptions;
  /** Which reply comes next. */
  #state: State = "greeting";
  /** The connection is TLS (implicit, or upgraded by STARTTLS). */
  #tls: boolean;
  /** What the server said about each recipient asked so far, in order. */
  readonly #results: RecipientResult[] = [];
  /** `SIZE` from the latest EHLO. */
  #size: number | undefined;
  /** `DSN` from the latest EHLO. */
  #dsn = false;
  /** Whether the whole message was written ({@link written}). */
  #handedOver = false;

  /**
   * Starts a session; the first reply fed in is the server's greeting.
   *
   * @param opts - What to send and how.
   * @throws {SmtpFailure} `invalid_params` for credentials without TLS, or no recipient.
   */
  constructor(opts: SessionOptions) {
    if (opts.security === "none" && opts.credentials !== undefined) {
      throw invalid("a user name and password need security starttls or tls");
    }
    if (opts.recipients.length === 0) throw invalid("there is no recipient");
    this.#opts = opts;
    this.#tls = opts.security === "tls";
  }

  /**
   * Whether the session came to an end with a result for each recipient.
   *
   * @returns True once it has.
   */
  finished(): boolean {
    return this.#state === "finished";
  }

  /**
   * What each recipient's copy came to, once {@link finished}.
   *
   * @returns One result per recipient, in the order given.
   */
  results(): readonly RecipientResult[] {
    return this.#results;
  }

  /**
   * Says that the last step's bytes were all written. Until the message's
   * were, the server cannot have its end, so a lost connection means it was
   * not sent.
   */
  written(): void {
    if (this.#state === "sent") this.#handedOver = true;
  }

  /**
   * Whether the message was written and its answer is still out. A
   * connection lost now leaves it unknown whether the server has it.
   *
   * @returns True between the end of data ({@link written}) and its reply.
   */
  unanswered(): boolean {
    return this.#state === "sent" && this.#handedOver;
  }

  /**
   * Ends a session whose answer to the message will not come: the copies
   * the server was given are `ambiguous`.
   */
  lost(): void {
    if (!this.unanswered()) return;
    this.#state = "finished";
    this.#results.forEach((result, i) => {
      if (result.state === "accepted") this.#results[i] = { ...result, state: "ambiguous" };
    });
  }

  /**
   * Whether the connection is TLS now. Credentials are written only when it is.
   *
   * @returns True over TLS.
   */
  isTls(): boolean {
    return this.#tls;
  }

  /**
   * Takes the next reply.
   *
   * A refused recipient does not stop the others: the message goes to the
   * ones the server took, and {@link results} says what happened to each.
   * With one recipient a refusal is the whole send's, and is thrown, unless
   * {@link SessionOptions.perRecipient} asks otherwise.
   *
   * @param reply - A complete reply.
   * @returns What to do next.
   * @throws {SmtpFailure} When the server refuses a step, offers no way to
   *   proceed, or answers out of turn.
   */
  onReply(reply: Reply): Step {
    const code = reply.code;
    switch (this.#state) {
      case "greeting":
        if (code !== 220) throw refusal(code, "the greeting");
        return this.#ehlo();
      case "ehlo": {
        if (code !== 250) throw refusal(code, "EHLO");
        const caps = parseEhlo(reply);
        this.#size = caps.size;
        this.#dsn = caps.dsn;
        return this.#afterEhlo(caps);
      }
      case "starttls":
        if (code !== 220) throw refusal(code, "STARTTLS");
        this.#state = "tls";
        return { kind: "starttls" };
      case "auth":
        if (code === 235) return this.#mail();
        throw authRefusal(code);
      case "authLogin":
        if (code !== 334) throw authRefusal(code);
        this.#state = "authUser";
        return { kind: "write", data: `${base64Text(this.#creds().username)}\r\n` };
      case "authUser":
        if (code !== 334) throw authRefusal(code);
        this.#state = "auth";
        return { kind: "write", data: `${base64Text(this.#creds().password)}\r\n` };
      case "mail":
        if (code !== 250) throw refusal(code, "the sender");
        return this.#rcpt();
      case "rcpt":
        return this.#onRecipient(reply);
      case "data":
        if (code !== 354) throw refusal(code, "DATA");
        this.#state = "sent";
        return { kind: "write", data: dotStuff(this.#opts.message) };
      case "sent":
        // A 4xx or 5xx says the server does not have it. Any other answer
        // says nothing, so the message stays unanswered.
        if (code !== 250) {
          if (code >= 400) this.#state = "refused";
          throw refusal(code, "the message");
        }
        this.#state = "finished";
        return { kind: "done", data: "QUIT\r\n" };
      case "tls":
      case "refused":
      case "finished":
        throw unavailable("the server sent a reply out of turn");
    }
  }

  /**
   * Records what the server said about the recipient just asked, then asks
   * the next one, or starts the message when any was taken.
   *
   * @param reply - The reply to `RCPT TO`.
   * @returns What to do next.
   * @throws {SmtpFailure} When the server ends the session, answers with
   *   something that is neither yes nor no, or refuses the only recipient.
   */
  #onRecipient(reply: Reply): Step {
    const { code } = reply;
    const taken = code === 250 || code === 251;
    // 421 closes the connection, so nobody gets this message now.
    if (!taken && (code < 400 || code === 421)) throw refusal(code, "the recipient");
    if (!taken && this.#opts.recipients.length === 1 && this.#opts.perRecipient !== true) {
      if (code === 550 || code === 551 || code === 553) {
        throw new SmtpFailure(
          "not_found",
          `the server refused the recipient (${statusCode(reply)})`,
        );
      }
      throw refusal(code, "the recipient");
    }
    this.#results.push({
      email: this.#opts.recipients[this.#results.length] ?? "",
      state: taken ? "accepted" : code < 500 ? "deferred" : "rejected",
      code: taken ? undefined : statusCode(reply),
    });
    if (this.#results.length < this.#opts.recipients.length) return this.#rcpt();
    if (this.#results.some((result) => result.state === "accepted")) {
      this.#state = "data";
      return { kind: "write", data: "DATA\r\n" };
    }
    this.#state = "finished";
    return { kind: "done", data: "QUIT\r\n" };
  }

  /**
   * Continues once the connection is TLS: EHLO again, as RFC 3207 requires,
   * since what the server said before the upgrade can't be trusted.
   *
   * @returns The EHLO to write.
   * @throws {SmtpFailure} `unavailable` when no upgrade was asked for.
   */
  tlsStarted(): Step {
    if (this.#state !== "tls") throw unavailable("TLS started out of turn");
    this.#tls = true;
    return this.#ehlo();
  }

  /**
   * Writes EHLO.
   *
   * @returns The step.
   */
  #ehlo(): Step {
    this.#state = "ehlo";
    return { kind: "write", data: `EHLO ${this.#opts.heloName}\r\n` };
  }

  /**
   * The credentials, which only exist in the AUTH states.
   *
   * @returns The credentials.
   * @throws {SmtpFailure} `unavailable` when there are none, which only a
   *   server answering out of turn could cause.
   */
  #creds(): Credentials {
    const creds = this.#opts.credentials;
    if (creds === undefined) throw unavailable("the server sent a reply out of turn");
    return creds;
  }

  /**
   * Chooses what follows EHLO: STARTTLS, AUTH or MAIL.
   *
   * @param caps - What the server offers.
   * @returns The step.
   * @throws {SmtpFailure} `invalid_params` when TLS is required but not
   *   offered, or no AUTH mechanism fits.
   */
  #afterEhlo(caps: Capabilities): Step {
    if (this.#opts.security === "starttls" && !this.#tls) {
      if (!caps.starttls)
        throw invalid("the server does not offer STARTTLS; set security to tls or none");
      this.#state = "starttls";
      return { kind: "write", data: "STARTTLS\r\n" };
    }
    const creds = this.#opts.credentials;
    if (creds === undefined) return this.#mail();
    // Never reached without TLS: the constructor refuses credentials with
    // `none`, and STARTTLS upgrades before it gets here.
    if (!this.#tls) throw new SmtpFailure("forbidden", "credentials are only sent over TLS");
    if (caps.auth.has("PLAIN")) {
      const token = base64Text(`\0${creds.username}\0${creds.password}`);
      this.#state = "auth";
      return { kind: "write", data: `AUTH PLAIN ${token}\r\n` };
    }
    if (caps.auth.has("LOGIN")) {
      // No initial response: LOGIN has no standard for one, so the user name
      // answers the server's first prompt.
      this.#state = "authLogin";
      return { kind: "write", data: "AUTH LOGIN\r\n" };
    }
    throw invalid("the server offers neither AUTH PLAIN nor AUTH LOGIN");
  }

  /**
   * Writes MAIL FROM, with the message size when the server takes `SIZE`.
   *
   * @returns The step.
   * @throws {SmtpFailure} `invalid_params` when the message is larger than the server allows.
   */
  #mail(): Step {
    const size = UTF8.encode(this.#opts.message).length;
    let param = "";
    if (this.#size !== undefined) {
      if (size > this.#size)
        throw invalid(`the message is larger than the server's ${this.#size}-byte limit`);
      param = ` SIZE=${size}`;
    }
    if (this.#notices()) {
      // Headers only: account mail holds one-time links, and a notice comes
      // back through mail servers and into a mailbox of its own.
      param += " RET=HDRS";
      const id = envelopeId(this.#opts.noticesFor ?? "");
      if (id !== undefined) param += ` ENVID=${id}`;
    }
    this.#state = "mail";
    return { kind: "write", data: `MAIL FROM:<${this.#opts.from}>${param}\r\n` };
  }

  /**
   * Whether delivery notices are asked for: the operator wants them and the
   * server offers them.
   *
   * @returns True when the DSN parameters are sent.
   */
  #notices(): boolean {
    return this.#dsn && this.#opts.noticesFor !== undefined;
  }

  /**
   * Writes RCPT TO for the next recipient.
   *
   * @returns The step.
   */
  #rcpt(): Step {
    this.#state = "rcpt";
    const to = this.#opts.recipients[this.#results.length] ?? "";
    const param = this.#notices() ? " NOTIFY=FAILURE,DELAY" : "";
    return { kind: "write", data: `RCPT TO:<${to}>${param}\r\n` };
  }
}
