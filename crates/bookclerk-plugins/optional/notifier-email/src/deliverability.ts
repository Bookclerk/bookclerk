/**
 * The operator's deliverability check, with no I/O of its own.
 *
 * Three checkers look at the mail from different sides, and this module
 * reads their answers and merges what they found into advice:
 *
 * - **Postmark's spam check** scores the message the plugin composes with
 *   SpamAssassin ({@link parseSpamcheck}). It sees the content only: the
 *   mail provider adds DKIM signatures and `Received` lines later, so rules
 *   about those are left to the other two.
 * - **DNS records** of the From domain, read over DNS-over-HTTPS
 *   ({@link parseDohTxt}): an SPF record ({@link checkSpf}) and a DMARC
 *   policy ({@link checkDmarc}).
 * - **mail-tester.com**, when the operator names their account: the plugin
 *   sends a real message through the server to a mail-tester address and
 *   reads the result ({@link parseMailTester}), which covers what only a
 *   delivered message shows (DKIM, the server's reverse DNS, blocklists).
 *
 * Everything a checker returns is untrusted: bodies are capped before they
 * reach these parsers, and every text that reaches the operator is cut by
 * the host again.
 *
 * @module
 */

import type {
  NotifyCheckOutcome,
  NotifyDeliverabilityAdvice,
  NotifyDeliverabilityCheck,
} from "@bookclerk/plugin-sdk/workerd";
import { asciiLower } from "./smtp.ts";

/** Name of the Postmark check, as checks and advice cite it. */
export const POSTMARK = "Postmark spam check";

/** Name of the DNS check. */
export const DNS = "DNS records";

/** Name of the mail-tester check. */
export const MAIL_TESTER = "mail-tester.com";

/** Postmark's spam check endpoint (free, no account). */
export const POSTMARK_URL = "https://spamcheck.postmarkapp.com/filter";

/** The DNS-over-HTTPS resolver the DNS check asks (JSON API). */
export const DOH_URL = "https://cloudflare-dns.com/dns-query";

/** mail-tester.com's site; results are at `/<address local part>`. */
export const MAIL_TESTER_URL = "https://www.mail-tester.com";

/** The domain mail-tester addresses are at. */
export const MAIL_TESTER_DOMAIN = "srv1.mail-tester.com";

/** Largest checker answer read, in bytes. */
export const MAX_ANSWER_BYTES = 256 * 1024;

/** Most advice entries a report lists (the ABI's `maxDeliverabilityAdvice`). */
export const MAX_DELIVERABILITY_ADVICE = 32;

/** SpamAssassin's usual spam threshold: at or over it, mail goes to spam. */
const SPAM_THRESHOLD = 5.0;

/** Score under which the content is good, not just passing. */
const GOOD_SCORE = 2.0;

/** Rules worth advice: those adding at least this many points. */
const RULE_ADVICE_POINTS = 0.5;

/** One SpamAssassin rule that fired. */
export interface SpamRule {
  /** Points it added (negative for points taken off). */
  readonly points: number;
  /** Rule name (`HTML_IMAGE_ONLY_16`); empty when the answer gave none. */
  readonly name: string;
  /** What it means. */
  readonly description: string;
}

/** Postmark's answer: the score and the rules that fired. */
export interface SpamCheck {
  /** Total SpamAssassin score. */
  readonly score: number;
  /** Rules that fired, in the answer's order. */
  readonly rules: readonly SpamRule[];
}

/** A checker's answer, or why it could not be read. */
export type Answer<T> =
  { readonly ok: true; readonly value: T } | { readonly ok: false; readonly why: string };

/**
 * A successful answer.
 *
 * @param value - The value.
 * @returns The answer.
 */
export function ok<T>(value: T): Answer<T> {
  return { ok: true, value };
}

/**
 * A failed answer.
 *
 * @param why - A short reason.
 * @returns The answer.
 */
export function fail<T>(why: string): Answer<T> {
  return { ok: false, why };
}

/**
 * Reads JSON, or nothing.
 *
 * @param body - The text.
 * @returns The value, or `undefined` when it is not JSON.
 */
function json(body: string): unknown {
  try {
    return JSON.parse(body) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * Whether a value is a plain JSON object.
 *
 * @param value - Any value.
 * @returns True for an object that is not an array or null.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * A finite number from JSON that may be written as a string (`"1.5"`).
 *
 * @param value - The JSON value.
 * @returns The number, or `undefined`.
 */
function number(value: unknown): number | undefined {
  let n: number | undefined;
  if (typeof value === "number") n = value;
  else if (typeof value === "string") n = parseRustFloat(trim(value));
  return n !== undefined && Number.isFinite(n) ? n : undefined;
}

/**
 * Parses a float the way Rust's `str::parse::<f64>` does: an optional
 * sign, digits with an optional fraction and exponent, or `inf`/`nan`
 * spellings (which callers drop as not finite); nothing else.
 *
 * @param text - The text.
 * @returns The number, or `undefined` when it does not parse.
 */
export function parseRustFloat(text: string): number | undefined {
  if (/^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(text)) return Number(text);
  if (/^[+-]?(inf|infinity|nan)$/i.test(text)) return Number.POSITIVE_INFINITY;
  return undefined;
}

/**
 * Whether `c` is a Unicode white-space character (Rust's `char::is_whitespace`).
 *
 * @param c - One character.
 * @returns True for white space.
 */
function isSpace(c: string): boolean {
  return /^[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]$/u.test(c);
}

/**
 * Splits at the first white-space character.
 *
 * @param text - The text.
 * @returns The part before it and the part after it, or `undefined` when there is none.
 */
function splitOnceSpace(text: string): [string, string] | undefined {
  let i = 0;
  for (const c of text) {
    if (isSpace(c)) return [text.slice(0, i), text.slice(i + c.length)];
    i += c.length;
  }
  return undefined;
}

/** White space at the start (Rust's `trim_start`). */
const LEADING_SPACE = /^[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/u;

/** White space at either end (Rust's `trim`). */
const EDGE_SPACE =
  /^[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+|[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+$/gu;

/**
 * Trims white space as Rust's `str::trim` does.
 *
 * @param text - The text.
 * @returns The trimmed text.
 */
function trim(text: string): string {
  return text.replace(EDGE_SPACE, "");
}

/**
 * Splits text into lines as Rust's `str::lines` does: at `\n`, dropping a
 * `\r` before it, with no empty last line.
 *
 * @param text - The text.
 * @returns The lines.
 */
function lines(text: string): string[] {
  if (text === "") return [];
  const out = text.split("\n").map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
  if (text.endsWith("\n")) out.pop();
  return out;
}

/**
 * Reads Postmark's answer: `{"success": true, "score": "1.5", "rules":
 * [{"score": "0.1", "description": "..."}], "report": "..."}`. Rule names
 * come from the text report's table (`pts rule description`): the row with
 * the rule's points and description, whatever its position.
 *
 * @param body - The answer's body.
 * @returns The check, or a short reason when the answer is not a successful check.
 */
export function parseSpamcheck(body: string): Answer<SpamCheck> {
  const doc = json(body);
  if (doc === undefined) return fail("the answer is not JSON");
  if (!isObject(doc) || doc["success"] !== true) return fail("the service refused the message");
  const score = number(doc["score"]);
  if (score === undefined) return fail("the answer has no score");
  // The report table names each rule (`0.8 DKIM_ADSP_NXDOMAIN  No valid
  // author ...`); a JSON rule takes the name of the first unused row with
  // its points and description, so order and extra rows do not matter.
  const report = typeof doc["report"] === "string" ? doc["report"] : "";
  const rows: [number, string, string][] = [];
  for (const raw of lines(report).slice(0, 128)) {
    const line = raw.replace(LEADING_SPACE, "");
    const split = splitOnceSpace(line);
    if (split === undefined) continue;
    const points = parseRustFloat(split[0]);
    if (points === undefined || !Number.isFinite(points)) continue;
    const rest = split[1].replace(LEADING_SPACE, "");
    const nameSplit = splitOnceSpace(rest) ?? [rest, ""];
    if (!/^[A-Za-z0-9_]*$/.test(nameSplit[0])) continue;
    rows.push([points, nameSplit[0], trim(nameSplit[1])]);
  }
  const rules: SpamRule[] = [];
  const list = Array.isArray(doc["rules"]) ? (doc["rules"] as unknown[]) : [];
  for (const rule of list.slice(0, 64)) {
    if (!isObject(rule)) continue;
    const points = number(rule["score"]);
    if (points === undefined) continue;
    const description = typeof rule["description"] === "string" ? trim(rule["description"]) : "";
    // SpamAssassin wraps long descriptions onto further lines, so the row
    // holds a prefix of the rule's; with no description match, a row with
    // the only matching points will do.
    const samePoints = (p: number): boolean => Math.abs(p - points) < 0.05;
    let at = rows.findIndex(([p, , d]) => samePoints(p) && d !== "" && description.startsWith(d));
    if (at < 0) {
      const matches = rows.flatMap((row, i) => (samePoints(row[0]) ? [i] : []));
      at = matches.length === 1 ? matches[0]! : -1;
    }
    const name = at < 0 ? "" : rows.splice(at, 1)[0]![1];
    rules.push({ points, name, description });
  }
  return ok({ score, rules });
}

/**
 * Whether a rule is about how the mail travels or is signed, which only a
 * delivered message shows: the composed message has no DKIM signature or
 * `Received` lines yet, so Postmark's verdict on them says nothing.
 *
 * @param name - The rule name.
 * @returns True for a transport rule.
 */
function isTransportRule(name: string): boolean {
  return ["DKIM_", "SPF_", "DMARC_", "RDNS_", "NO_RELAYS", "NO_RECEIVED", "T_SPF", "T_DKIM"].some(
    (prefix) => name.startsWith(prefix),
  );
}

/**
 * A piece of advice.
 *
 * @param outcome - `failed`, `warning` or `passed`.
 * @param title - Heading.
 * @param detail - What to do.
 * @param source - The check that raised it.
 * @returns The advice.
 */
function advice(
  outcome: NotifyCheckOutcome,
  title: string,
  detail: string,
  source: string,
): NotifyDeliverabilityAdvice {
  return { outcome, title, detail, sources: [source] };
}

/** A check and the advice it raised. */
export type Findings = [NotifyDeliverabilityCheck, NotifyDeliverabilityAdvice[]];

/**
 * A check that did not run.
 *
 * @param service - The check's name.
 * @param summary - Why.
 * @returns The check, with no advice.
 */
function skipped(service: string, summary: string): Findings {
  return [{ service, outcome: "skipped", summary }, []];
}

/**
 * Formats a number with one decimal, as Rust's `{:.1}` does.
 *
 * @param n - The number.
 * @returns The text.
 */
function fixed1(n: number): string {
  // `toFixed` takes the larger neighbour on an exact tie (0.25 to 0.3);
  // Rust rounds an exact tie to even (0.2).
  // An exact tie is a multiple of 0.05 that a double holds exactly, which
  // makes it a multiple of 0.25 (multiplying by 4 is exact).
  const tenths = n * 10;
  if (Number.isInteger(n * 4) && !Number.isInteger(tenths) && Math.abs(tenths) < 2 ** 50) {
    const down = Math.floor(tenths);
    const even = down % 2 === 0 ? down : down + 1;
    const text = (even / 10).toFixed(1);
    return even === 0 && n < 0 ? "-0.0" : text;
  }
  return n.toFixed(1);
}

/**
 * Turns Postmark's answer into its check and advice.
 *
 * @param answer - What {@link parseSpamcheck} read, or why the check did not run.
 * @returns The check and its advice.
 */
export function postmarkFindings(answer: Answer<SpamCheck>): Findings {
  if (!answer.ok) return skipped(POSTMARK, `Not run: ${answer.why}.`);
  const content = answer.value.rules.filter((rule) => !isTransportRule(rule.name));
  const contentScore = content.reduce((sum, rule) => sum + rule.points, 0);
  const outcome: NotifyCheckOutcome =
    contentScore >= SPAM_THRESHOLD ? "failed" : contentScore >= GOOD_SCORE ? "warning" : "passed";
  const summary = `SpamAssassin scores the content ${fixed1(contentScore)} (under 5 passes, under 2 is good).`;
  const found = content
    .filter((rule) => rule.points >= RULE_ADVICE_POINTS)
    .map((rule) =>
      advice(
        rule.points >= GOOD_SCORE ? "failed" : "warning",
        rule.description === "" ? rule.name : rule.description,
        `SpamAssassin adds ${fixed1(rule.points)} points for this${rule.name === "" ? "" : ` (rule ${rule.name})`}. If the message's From name or wording triggers it, change them in the plugin's settings; otherwise report it as a Bookclerk bug.`,
        POSTMARK,
      ),
    );
  if (found.length === 0 && outcome === "passed") {
    found.push(
      advice(
        "passed",
        "The message content scores well",
        "SpamAssassin finds nothing in the wording or layout that looks like spam.",
        POSTMARK,
      ),
    );
  }
  return [{ service: POSTMARK, outcome, summary }, found];
}

/**
 * Reads a DNS-over-HTTPS JSON answer (`application/dns-json`) for TXT
 * records: each `Answer` of type 16, its quoted strings joined.
 *
 * @param body - The answer's body.
 * @returns The records (an empty list for a missing name, `NXDOMAIN`, or no
 *   records), or a short reason when the answer is unreadable or the lookup failed.
 */
export function parseDohTxt(body: string): Answer<string[]> {
  const doc = json(body);
  if (doc === undefined) return fail("the answer is not JSON");
  const status = isObject(doc) ? doc["Status"] : undefined;
  if (status !== 0 && status !== 3) return fail("the DNS lookup failed");
  const answers = isObject(doc) && Array.isArray(doc["Answer"]) ? (doc["Answer"] as unknown[]) : [];
  const records: string[] = [];
  for (const answer of answers.slice(0, 64)) {
    if (isObject(answer) && answer["type"] === 16 && typeof answer["data"] === "string")
      records.push(joinTxtStrings(answer["data"]));
  }
  return ok(records);
}

/**
 * Joins a TXT record's strings as presentation format writes them
 * (`"v=spf1 " "include:x -all"`), dropping the quotes and unescaping `\"`
 * and `\\`; unquoted text is kept as is.
 *
 * @param data - The record's data.
 * @returns The joined record.
 */
export function joinTxtStrings(data: string): string {
  const trimmed = trim(data);
  if (!trimmed.startsWith('"')) return trimmed;
  let out = "";
  let inside = false;
  const chars = Array.from(trimmed);
  for (let i = 0; i < chars.length; i += 1) {
    const c = chars[i]!;
    if (c === '"') inside = !inside;
    else if (inside && c === "\\") {
      i += 1;
      if (i < chars.length) out += chars[i]!;
    } else if (inside) out += c;
  }
  return out;
}

/**
 * Checks the From domain's SPF record (RFC 7208): exactly one TXT record
 * starting `v=spf1`, ending in `-all` or `~all`.
 *
 * @param domain - The From domain.
 * @param records - Its TXT records.
 * @returns The advice.
 */
export function checkSpf(domain: string, records: readonly string[]): NotifyDeliverabilityAdvice {
  const spf = records.filter((record) => {
    const lower = asciiLower(record);
    return lower === "v=spf1" || lower.startsWith("v=spf1 ");
  });
  if (spf.length === 0) {
    return advice(
      "failed",
      `Publish an SPF record for ${domain}`,
      `Receivers check SPF to see which servers may send for ${domain}. Add a TXT record at ${domain} from your mail provider's setup guide, such as v=spf1 include:<your provider> -all.`,
      DNS,
    );
  }
  if (spf.length > 1) {
    return advice(
      "failed",
      `Merge the SPF records for ${domain}`,
      "It has more than one record starting v=spf1, so receivers treat SPF as broken. Combine them into one.",
      DNS,
    );
  }
  const words = spf[0]!
    .split(/[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/u)
    .filter((w) => w !== "");
  const all = asciiLower(words[words.length - 1] ?? "");
  if (all === "-all" || all === "~all") {
    return advice(
      "passed",
      `${domain} has an SPF record`,
      `Its policy ends in ${all}, so other servers can't pass as ${domain}.`,
      DNS,
    );
  }
  if (all === "+all" || all === "all") {
    return advice(
      "failed",
      `Tighten the SPF record for ${domain}`,
      "It ends in +all, which lets any server send as this domain. End it in -all or ~all.",
      DNS,
    );
  }
  return advice(
    "warning",
    `Finish the SPF record for ${domain}`,
    "It doesn't end in -all or ~all, so receivers can't tell what to do with mail from other servers. End it in ~all (or -all once you're sure it lists every sender).",
    DNS,
  );
}

/**
 * Checks the From domain's DMARC policy (RFC 7489): a TXT record at
 * `_dmarc.<domain>` starting `v=DMARC1`.
 *
 * @param domain - The From domain.
 * @param records - The TXT records at `_dmarc.<domain>`.
 * @returns The advice.
 */
export function checkDmarc(domain: string, records: readonly string[]): NotifyDeliverabilityAdvice {
  // Rust's `get(..8)` is a byte slice, so a record whose eighth byte splits
  // a character never matches; comparing UTF-8 bytes keeps that.
  const dmarc = records.find((record) => {
    const head = new TextEncoder().encode(record).subarray(0, 8);
    return head.length === 8 && asciiLower(String.fromCharCode(...head)) === "v=dmarc1";
  });
  if (dmarc === undefined) {
    return advice(
      "warning",
      `Publish a DMARC policy for ${domain}`,
      `Gmail, Yahoo and Outlook trust mail more from domains with DMARC. Add a TXT record at _dmarc.${domain}, starting with v=DMARC1; p=none; and tighten p= once reports look clean.`,
      DNS,
    );
  }
  let policy = "";
  for (const tag of dmarc.split(";")) {
    const t = trim(tag);
    const eq = t.indexOf("=");
    if (eq < 0) continue;
    if (asciiLower(trim(t.slice(0, eq))) === "p") {
      policy = asciiLower(trim(t.slice(eq + 1)));
      break;
    }
  }
  return advice(
    "passed",
    `${domain} has a DMARC policy`,
    policy === "" ? "A DMARC record is published." : `Its policy is p=${policy}.`,
    DNS,
  );
}

/**
 * A word for an outcome in a summary.
 *
 * @param outcome - The outcome.
 * @returns The word.
 */
function label(outcome: NotifyCheckOutcome): string {
  switch (outcome) {
    case "passed":
      return "found";
    case "warning":
      return "missing or incomplete";
    case "failed":
      return "missing or broken";
    case "skipped":
      return "not checked";
  }
}

/**
 * Rank of an outcome, most urgent highest.
 *
 * @param outcome - The outcome.
 * @returns 0 to 3.
 */
function rank(outcome: NotifyCheckOutcome): number {
  switch (outcome) {
    case "failed":
      return 3;
    case "warning":
      return 2;
    case "skipped":
      return 1;
    case "passed":
      return 0;
  }
}

/**
 * Turns the DNS lookups into the DNS check and its advice.
 *
 * @param domain - The From domain.
 * @param spf - The domain's TXT records, or why the lookup failed.
 * @param dmarc - The TXT records at `_dmarc.<domain>`, or why it failed.
 * @returns The check and its advice.
 */
export function dnsFindings(
  domain: string,
  spf: Answer<string[]>,
  dmarc: Answer<string[]>,
): Findings {
  if (!spf.ok) return skipped(DNS, `Not run: ${spf.why}.`);
  if (!dmarc.ok) return skipped(DNS, `Not run: ${dmarc.why}.`);
  const found = [checkSpf(domain, spf.value), checkDmarc(domain, dmarc.value)];
  const outcome = found.reduce<NotifyCheckOutcome>(
    (worst, a) => (rank(a.outcome) > rank(worst) ? a.outcome : worst),
    "passed",
  );
  const summary = `SPF: ${label(found[0]!.outcome)}. DMARC: ${label(found[1]!.outcome)}. DKIM is checked on a delivered message (mail-tester).`;
  return [{ service: DNS, outcome, summary }, found];
}

/**
 * What one mail-tester poll found: `waiting` (the message has not arrived
 * yet; ask again) or `ready` with the mark out of 10 and, per test marked
 * `failure` (true) or `warning` (false), its title in the answer's order.
 */
export type MailTesterAnswer =
  | { readonly kind: "waiting" }
  | {
      readonly kind: "ready";
      readonly mark: number;
      readonly findings: readonly [boolean, string][];
    };

/**
 * Reads a mail-tester JSON answer (`?format=json`). `status: false` means
 * the message has not arrived (`"Mail not found"`), `access: false` that
 * the account may not run tests; otherwise the top-level `mark` (out of 10)
 * and every test object, up to three levels down, whose `statusClass` is
 * `failure` or `warning`, by its `title`.
 *
 * @param body - The answer's body.
 * @returns The answer, or a short reason when it is unreadable.
 */
export function parseMailTester(body: string): Answer<MailTesterAnswer> {
  const doc = json(body);
  if (doc === undefined) return fail("the answer is not JSON");
  const obj = isObject(doc) ? doc : {};
  if (obj["access"] === false)
    return fail("mail-tester.com refused the test; check the account name and its credits");
  if (obj["status"] === false) return ok({ kind: "waiting" });
  const raw = number(obj["mark"]);
  if (raw === undefined) return fail("the answer has no mark");
  // mail-tester writes marks as points off a 10 (`-1.5`) in some answers and
  // as the score in others. A mark of exactly 0 is the worst score, not a
  // perfect one.
  const mark = Math.min(10, Math.max(0, raw < 0 ? 10 + raw : raw));
  const findings: [boolean, string][] = [];
  collectFindings(doc, 0, findings);
  return ok({ kind: "ready", mark, findings });
}

/**
 * Collects failing and warning tests from a mail-tester answer.
 *
 * @param value - The object to look in.
 * @param depth - How far down it is; the walk stops below 3.
 * @param out - Where findings go; at most 24.
 */
function collectFindings(value: unknown, depth: number, out: [boolean, string][]): void {
  if (!isObject(value)) return;
  if (depth > 0) {
    const cls = value["statusClass"];
    const title = typeof value["title"] === "string" ? trim(value["title"]) : "";
    if (
      (cls === "failure" || cls === "warning") &&
      title !== "" &&
      out.length < 24 &&
      !out.some(([, t]) => t === title)
    ) {
      out.push([cls === "failure", title]);
    }
  }
  if (depth < 3) {
    // By key, in UTF-8 byte order, as the native guest walked them; the
    // first 24 findings and which of two equal titles wins depend on it.
    for (const key of Object.keys(value).sort(compareUtf8)) {
      const child = value[key];
      if (Array.isArray(child)) {
        for (const item of child.slice(0, 64)) collectFindings(item, depth + 1, out);
      } else if (isObject(child)) {
        collectFindings(child, depth + 1, out);
      }
    }
  }
}

/**
 * Compares strings by their UTF-8 bytes.
 *
 * @param a - One string.
 * @param b - The other.
 * @returns Negative, zero or positive.
 */
function compareUtf8(a: string, b: string): number {
  const x = new TextEncoder().encode(a);
  const y = new TextEncoder().encode(b);
  const n = Math.min(x.length, y.length);
  for (let i = 0; i < n; i += 1) if (x[i] !== y[i]) return x[i]! - y[i]!;
  return x.length - y.length;
}

/**
 * Turns the mail-tester result into its check and advice.
 *
 * @param answer - The final answer, `ok(undefined)` when no account is set,
 *   or why the check did not run.
 * @param reportUrl - The result page.
 * @returns The check and its advice.
 */
export function mailTesterFindings(
  answer: Answer<MailTesterAnswer | undefined>,
  reportUrl: string,
): Findings {
  if (!answer.ok) return skipped(MAIL_TESTER, `Not run: ${answer.why}.`);
  const value = answer.value;
  if (value === undefined) {
    return skipped(
      MAIL_TESTER,
      "Not run: set your mail-tester.com account name in the plugin's settings to also test a delivered message (DKIM, reverse DNS, blocklists).",
    );
  }
  if (value.kind === "waiting") {
    const [check, found] = skipped(
      MAIL_TESTER,
      "The test message had not reached mail-tester.com in time. Open the report later, or check that the server delivers to outside addresses.",
    );
    return [{ ...check, reportUrl }, found];
  }
  const outcome: NotifyCheckOutcome =
    value.mark >= 9 ? "passed" : value.mark >= 7 ? "warning" : "failed";
  const found = value.findings.map(([failed, title]) =>
    advice(
      failed ? "failed" : "warning",
      title,
      "mail-tester.com flagged this on the delivered message; its report explains the fix.",
      MAIL_TESTER,
    ),
  );
  return [
    {
      service: MAIL_TESTER,
      outcome,
      summary: `The delivered message scores ${fixed1(value.mark)} out of 10.`,
      reportUrl,
    },
    found,
  ];
}

/**
 * Merges every check's advice: advice with the same title (ASCII case
 * ignored) is one entry citing every source and keeping the most urgent
 * outcome; the list is ordered failed, warning, passed (each in the order
 * raised) and cut to the ABI's cap.
 *
 * @param found - Advice from every check, in check order.
 * @returns The merged advice.
 */
export function mergeAdvice(
  found: readonly NotifyDeliverabilityAdvice[],
): NotifyDeliverabilityAdvice[] {
  const merged: {
    outcome: NotifyCheckOutcome;
    title: string;
    detail: string;
    sources: string[];
  }[] = [];
  for (const item of found) {
    const existing = merged.find((m) => asciiLower(m.title) === asciiLower(item.title));
    if (existing === undefined) {
      merged.push({
        outcome: item.outcome,
        title: item.title,
        detail: item.detail,
        sources: [...item.sources],
      });
      continue;
    }
    if (rank(item.outcome) > rank(existing.outcome)) {
      existing.outcome = item.outcome;
      existing.detail = item.detail;
    }
    for (const source of item.sources)
      if (!existing.sources.includes(source)) existing.sources.push(source);
  }
  // Array.prototype.sort is stable, as Rust's sort_by_key.
  merged.sort((a, b) => rank(b.outcome) - rank(a.outcome));
  return merged.slice(0, MAX_DELIVERABILITY_ADVICE);
}
