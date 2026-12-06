/**
 * Internet message building with no I/O: RFC 5322 headers, RFC 2047 encoded
 * words, quoted-printable bodies (RFC 2045), `multipart/alternative` with a
 * `multipart/related` part for inline images, stable `Message-ID`s and HTML
 * escaping.
 *
 * Every function is pure, so a notifier plugin, the unit tests and the
 * fuzzers drive the same code. Nothing here sends mail: the transport (SMTP
 * in the `email` plugin) takes the finished message.
 *
 * @module
 */

/** Longest display name kept in `From`, in characters. */
export const MAX_FROM_NAME_CHARS = 128;

/**
 * Longest encoded line {@link encodeQuotedPrintable} writes before a soft
 * break's `=` (RFC 2045 section 6.7 allows 76 with it).
 */
const QP_LINE_CHARS = 75;

/** UTF-8 encoder shared by the helpers. */
const UTF8 = new TextEncoder();

/**
 * Whether a code point is a control character: Unicode category `Cc`
 * (U+0000 to U+001F and U+007F to U+009F).
 *
 * @param cp - The code point.
 * @returns True for a control character.
 */
function isControl(cp: number): boolean {
  return cp <= 0x1f || (cp >= 0x7f && cp <= 0x9f);
}

/**
 * Whether a code point is Unicode `White_Space`. JavaScript's `trim` also
 * drops U+FEFF, which is not white space; this set is the standard one.
 *
 * @param cp - The code point.
 * @returns True for white space.
 */
export function isWhiteSpace(cp: number): boolean {
  return (
    (cp >= 0x09 && cp <= 0x0d) ||
    cp === 0x20 ||
    cp === 0x85 ||
    cp === 0xa0 ||
    cp === 0x1680 ||
    (cp >= 0x2000 && cp <= 0x200a) ||
    cp === 0x2028 ||
    cp === 0x2029 ||
    cp === 0x202f ||
    cp === 0x205f ||
    cp === 0x3000
  );
}

/**
 * Trims Unicode white space from both ends (not U+FEFF).
 *
 * @param text - Any text.
 * @returns The text without leading or trailing white space.
 */
export function trimWhiteSpace(text: string): string {
  const chars = Array.from(text);
  let start = 0;
  let end = chars.length;
  while (start < end && isWhiteSpace(chars[start]!.codePointAt(0)!)) start += 1;
  while (end > start && isWhiteSpace(chars[end - 1]!.codePointAt(0)!)) end -= 1;
  return chars.slice(start, end).join("");
}

/**
 * Number of code points in `text`.
 *
 * @param text - Any text.
 * @returns How many characters it has.
 */
export function charCount(text: string): number {
  let n = 0;
  for (const _ of text) n += 1;
  return n;
}

/**
 * Drops control characters (line breaks included, and U+2028, U+2029) and
 * trims, so text from a message can never start a new header.
 *
 * @param text - Any text.
 * @returns The text on one line, each run of control characters as one
 *   space.
 */
export function oneLine(text: string): string {
  let out = "";
  let inRun = false;
  for (const c of text) {
    const cp = c.codePointAt(0)!;
    if (isControl(cp) || cp === 0x2028 || cp === 0x2029) {
      if (!inRun) {
        out += " ";
        inRun = true;
      }
    } else {
      out += c;
      inRun = false;
    }
  }
  return trimWhiteSpace(out);
}

/**
 * Whether `text` is printable ASCII only.
 *
 * @param text - Any text.
 * @returns True when every character is U+0020 to U+007E.
 */
function isPrintableAscii(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const c = text.charCodeAt(i);
    if (c < 0x20 || c > 0x7e) return false;
  }
  return true;
}

/**
 * Standard base64 of some bytes.
 *
 * @param bytes - Any bytes.
 * @returns The encoding, with padding.
 */
export function base64(bytes: Uint8Array): string {
  let binary = "";
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    binary += String.fromCharCode(...bytes.subarray(i, i + step));
  }
  return btoa(binary);
}

/**
 * Standard base64 of a string's UTF-8 bytes.
 *
 * @param text - Any text.
 * @returns The encoding, with padding.
 */
export function base64Text(text: string): string {
  return base64(UTF8.encode(text));
}

/**
 * Encodes header text: printable ASCII as is, other text as RFC 2047 `B`
 * encoded words of at most 72 characters, folded onto continuation lines.
 *
 * @param text - Text on one line.
 * @returns The header value.
 */
export function encodeHeaderText(text: string): string {
  if (isPrintableAscii(text)) return text;
  // 45 UTF-8 bytes encode to 60 base64 characters, so each word stays at 72
  // with its `=?UTF-8?B?` and `?=`; characters are never split.
  const words: string[] = [];
  let chunk = "";
  let chunkBytes = 0;
  for (const c of text) {
    const size = UTF8.encode(c).length;
    if (chunkBytes + size > 45) {
      words.push(chunk);
      chunk = "";
      chunkBytes = 0;
    }
    chunk += c;
    chunkBytes += size;
  }
  if (chunk !== "") words.push(chunk);
  return words.map((word) => `=?UTF-8?B?${base64Text(word)}?=`).join("\r\n ");
}

/**
 * Formats a `From` mailbox: the address alone, or a display name (quoted,
 * or as encoded words when not ASCII) and the address in angle brackets.
 *
 * @param name - Display name; may be empty.
 * @param address - The checked address.
 * @returns The mailbox.
 */
export function mailbox(name: string, address: string): string {
  const clean = trimWhiteSpace(Array.from(oneLine(name)).slice(0, MAX_FROM_NAME_CHARS).join(""));
  if (clean === "") return address;
  let display: string;
  if (isPrintableAscii(clean)) {
    display = `"${clean.replace(/["\\]/g, (c) => `\\${c}`)}"`;
  } else {
    display = encodeHeaderText(clean);
  }
  return `${display} <${address}>`;
}

/** Weekday names, from Thursday (1970-01-01 was a Thursday). */
const DAYS = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"] as const;

/** Month names. */
const MONTHS = [
  "Jan",
  "Feb",
  "Mar",
  "Apr",
  "May",
  "Jun",
  "Jul",
  "Aug",
  "Sep",
  "Oct",
  "Nov",
  "Dec",
] as const;

/**
 * Floor division and its non-negative remainder.
 *
 * @param a - Dividend.
 * @param b - Divisor, positive.
 * @returns Quotient rounded down, and `a - q * b`.
 */
function divEuclid(a: number, b: number): [number, number] {
  const q = Math.floor(a / b);
  return [q, a - q * b];
}

/**
 * Two digits.
 *
 * @param n - 0 to 99.
 * @returns The number padded to two digits.
 */
function pad2(n: number): string {
  return n.toString().padStart(2, "0");
}

/**
 * Formats a Unix time as an RFC 5322 date, in UTC.
 *
 * @param unixSeconds - Whole seconds since 1970-01-01T00:00:00Z.
 * @returns For example `Mon, 23 Nov 2026 05:00:00 +0000`.
 */
export function rfc5322Date(unixSeconds: number): string {
  const [days, secs] = divEuclid(Math.trunc(unixSeconds), 86_400);
  // Howard Hinnant's civil-from-days.
  const z = days + 719_468;
  const [era, doe] = divEuclid(z, 146_097);
  const yoe = Math.trunc(
    (doe - Math.trunc(doe / 1460) + Math.trunc(doe / 36_524) - Math.trunc(doe / 146_096)) / 365,
  );
  const doy = doe - (365 * yoe + Math.trunc(yoe / 4) - Math.trunc(yoe / 100));
  const mp = Math.trunc((5 * doy + 2) / 153);
  const day = doy - Math.trunc((153 * mp + 2) / 5) + 1;
  const month = mp < 10 ? mp + 3 : mp - 9;
  const year = yoe + era * 400 + (month <= 2 ? 1 : 0);
  const weekday = DAYS[divEuclid(days, 7)[1]]!;
  const monthName = MONTHS[month - 1]!;
  const h = Math.trunc(secs / 3600);
  const m = Math.trunc((secs % 3600) / 60);
  const s = secs % 60;
  return `${weekday}, ${pad2(day)} ${monthName} ${year} ${pad2(h)}:${pad2(m)}:${pad2(s)} +0000`;
}

/**
 * Upper-case hex of one byte.
 *
 * @param byte - 0 to 255.
 * @returns Two hex digits.
 */
function hex2(byte: number): string {
  return byte.toString(16).toUpperCase().padStart(2, "0");
}

/**
 * Encodes text as quoted-printable (RFC 2045 section 6.7): printable ASCII
 * stays readable, so filters that dock base64-encoded text don't, and every
 * other byte becomes `=XX`. Lines end in CRLF and run at most 76
 * characters, breaking with a soft `=` where they would run longer; a space
 * or tab at a line's end is encoded, and so is the `F` of a line that
 * starts `From `, so no relay rewrites it.
 *
 * @param body - The text; any line ending becomes CRLF.
 * @returns The encoded body, ASCII only.
 */
export function encodeQuotedPrintable(body: string): string {
  const normalized = body.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const out: string[] = [];
  normalized.split("\n").forEach((line, index) => {
    if (index > 0) out.push("\r\n");
    const bytes = UTF8.encode(line);
    const fromLine = line.startsWith("From ");
    let width = 0;
    for (let at = 0; at < bytes.length; at += 1) {
      const byte = bytes[at]!;
      const last = at + 1 === bytes.length;
      let literal: boolean;
      if (byte === 0x20 || byte === 0x09) literal = !last;
      else if (byte === 0x3d) literal = false;
      else if (byte === 0x46 && at === 0 && fromLine) literal = false;
      else literal = byte >= 33 && byte <= 126;
      const tokenWidth = literal ? 1 : 3;
      if (width + tokenWidth > QP_LINE_CHARS) {
        out.push("=\r\n");
        width = 0;
      }
      out.push(literal ? String.fromCharCode(byte) : `=${hex2(byte)}`);
      width += tokenWidth;
    }
  });
  return out.join("");
}

/**
 * Encodes bytes as base64 lines of 76 characters joined by CRLF.
 *
 * @param bytes - Any bytes.
 * @returns The lines.
 */
export function base64Lines(bytes: Uint8Array): string {
  const encoded = base64(bytes);
  const lines: string[] = [];
  for (let i = 0; i < encoded.length; i += 76) lines.push(encoded.slice(i, i + 76));
  return lines.join("\r\n");
}

/**
 * One text MIME part: its headers and its body in quoted-printable.
 *
 * @param contentType - `text/plain` or `text/html`.
 * @param body - The body; line endings become CRLF.
 * @returns The part.
 */
function textPart(contentType: string, body: string): string {
  return `Content-Type: ${contentType}; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n${encodeQuotedPrintable(body)}`;
}

/**
 * Keeps only the characters a `Content-ID` or file name may carry here
 * (ASCII letters, digits, `.`, `-`, `_` and `@`, at most 128), so neither
 * can break out of its header.
 *
 * @param value - The id or name.
 * @returns The kept characters.
 */
export function headerToken(value: string): string {
  return Array.from(value)
    .filter((c) => /^[A-Za-z0-9.\-_@]$/.test(c))
    .slice(0, 128)
    .join("");
}

/**
 * An image sent inside the message and shown by the HTML as
 * `cid:<contentId>`, so it appears even when the library is not reachable
 * from the recipient's network and no remote image is fetched.
 */
export interface InlineImage {
  /** The `Content-ID`, without angle brackets. */
  readonly contentId: string;
  /** Media type, such as `image/png`. */
  readonly contentType: string;
  /** File name offered when the recipient saves it; ASCII. */
  readonly filename: string;
  /** The image file's bytes. */
  readonly bytes: Uint8Array;
}

/**
 * One inline image part, in base64, named by its `Content-ID`.
 *
 * @param image - The image.
 * @returns The part.
 */
function imagePart(image: InlineImage): string {
  const contentType = Array.from(image.contentType)
    .filter((c) => /^[A-Za-z0-9/.\-+]$/.test(c))
    .slice(0, 64)
    .join("");
  return (
    `Content-Type: ${contentType}\r\nContent-Transfer-Encoding: base64\r\n` +
    `Content-ID: <${headerToken(image.contentId)}>\r\nContent-Disposition: inline; filename="${headerToken(image.filename)}"\r\n\r\n` +
    base64Lines(image.bytes)
  );
}

/** What goes into one email. */
export interface MailContent {
  /** Sender address, already checked. */
  readonly from: string;
  /** Sender display name; may be empty. */
  readonly fromName: string;
  /** Recipient addresses, already checked; shown in `To`. */
  readonly to: readonly string[];
  /** Subject line. */
  readonly subject: string;
  /** Plain-text body. */
  readonly text: string;
  /** HTML body, when there is one. */
  readonly html?: string | undefined;
  /** Images the HTML shows by `cid:` reference; ignored without HTML. */
  readonly images: readonly InlineImage[];
  /** Stable id across retries, without angle brackets. */
  readonly messageId: string;
  /** When it is sent, as an RFC 5322 date. */
  readonly date: string;
  /** MIME boundary; random in a plugin, fixed in tests. */
  readonly boundary: string;
  /**
   * One-click unsubscribe URL (RFC 8058), when the message has one: it goes
   * in `List-Unsubscribe` with `List-Unsubscribe-Post`. Left out unless it
   * is an `https` URL of printable ASCII with no `<`, `>` or space.
   */
  readonly listUnsubscribe?: string | undefined;
}

/**
 * Whether a URL may go between the angle brackets of a `List-Unsubscribe`
 * header: `https`, printable ASCII, no `<`, `>` or space, at most 900
 * characters so the header line stays under SMTP's 998.
 *
 * @param url - The URL.
 * @returns True when it is header-safe.
 */
export function isListUnsubscribeUrl(url: string): boolean {
  return url.length <= 900 && /^https:\/\/[!-;=?-~]+$/.test(url);
}

/**
 * Builds the message: RFC 5322 headers (with `List-Unsubscribe` when the
 * mail has a one-click URL), then the text alone or a
 * `multipart/alternative` of the text and the HTML; with inline images, the
 * HTML and the images form a `multipart/related` inside it. Every line is
 * ASCII, ends in CRLF and runs at most 76 characters in a body.
 *
 * @param mail - What goes in it.
 * @returns The message, without SMTP's dot-stuffing.
 */
export function buildMessage(mail: MailContent): string {
  const headers = [
    `From: ${mailbox(mail.fromName, mail.from)}`,
    `To: ${mail.to.join(", ")}`,
    `Subject: ${encodeHeaderText(oneLine(mail.subject))}`,
    `Date: ${mail.date}`,
    `Message-ID: <${mail.messageId}>`,
    "MIME-Version: 1.0",
    // RFC 3834: no vacation replies to a notification.
    "Auto-Submitted: auto-generated",
    // RFC 8058: the mail client's Unsubscribe button posts here.
    ...(mail.listUnsubscribe !== undefined && isListUnsubscribeUrl(mail.listUnsubscribe)
      ? [
          `List-Unsubscribe: <${mail.listUnsubscribe}>`,
          "List-Unsubscribe-Post: List-Unsubscribe=One-Click",
        ]
      : []),
  ].join("\r\n");
  if (mail.html === undefined) {
    return `${headers}\r\n${textPart("text/plain", mail.text)}\r\n`;
  }
  const b = mail.boundary;
  let htmlPart: string;
  if (mail.images.length === 0) {
    htmlPart = textPart("text/html", mail.html);
  } else {
    const r = `${b}_r`;
    htmlPart = `Content-Type: multipart/related; boundary="${r}"; type="text/html"\r\n\r\n--${r}\r\n${textPart("text/html", mail.html)}`;
    for (const image of mail.images) htmlPart += `\r\n--${r}\r\n${imagePart(image)}`;
    htmlPart += `\r\n--${r}--`;
  }
  return (
    `${headers}\r\nContent-Type: multipart/alternative; boundary="${b}"\r\n\r\n` +
    `--${b}\r\n${textPart("text/plain", mail.text)}\r\n--${b}\r\n${htmlPart}\r\n--${b}--\r\n`
  );
}

/**
 * Makes a stable `Message-ID`: the notification and destination ids (only
 * their safe characters, at most 64 each) at the sender's domain, so every
 * retry of one send carries the same id.
 *
 * @param notificationId - Host id of the notification.
 * @param destinationId - Host id of the destination.
 * @param from - The checked sender address.
 * @returns The id, without angle brackets.
 */
export function messageId(notificationId: string, destinationId: string, from: string): string {
  const safe = (id: string): string => {
    const kept = Array.from(id)
      .filter((c) => /^[A-Za-z0-9._-]$/.test(c))
      .slice(0, 64)
      .join("");
    return kept === "" ? "x" : kept;
  };
  const at = from.lastIndexOf("@");
  const domain = at < 0 ? from : from.slice(at + 1);
  return `${safe(notificationId)}.${safe(destinationId)}@${domain}`;
}

/**
 * Escapes text for HTML.
 *
 * @param text - Any text.
 * @returns The text with `& < > " '` as entities.
 */
export function escapeHtml(text: string): string {
  return text.replace(/[&<>"']/g, (c) => {
    switch (c) {
      case "&":
        return "&amp;";
      case "<":
        return "&lt;";
      case ">":
        return "&gt;";
      case '"':
        return "&quot;";
      default:
        return "&#39;";
    }
  });
}
