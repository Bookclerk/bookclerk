/**
 * Fuzzing for what the email notifier reads from outside, as the fuzzing
 * ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6). These are the oracles
 * the native guest's `smtp_session` and `checker_answers` cargo-fuzz targets
 * ran, restated here over the same seeds.
 *
 * - `fuzz/smtp_session/`: byte 0 picks the case.
 *   - Even: a mail server's byte stream. It is read reply by reply with
 *     `readReply` and fed to a `Session` (byte 1 picks the security mode and
 *     whether credentials are set; an upgrade the session asks for succeeds
 *     at once). The oracle restates the reply grammar with its own line
 *     splitter and checks `readReply` agrees on every reply: incomplete,
 *     refused, or the same code, lines and length. For the session: every
 *     write is ASCII and ends in CRLF with no bare CR or LF inside a command
 *     line; nothing but EHLO and STARTTLS goes out before TLS when the mode
 *     needs it; AUTH and the password only over TLS; MAIL, RCPT and DATA in
 *     protocol order; DATA's payload is the dot-stuffed message; the session
 *     ends at most once.
 *   - Odd: a patron's address document or the `to` setting, as text
 *     (invalid UTF-8 replaced). `parseAddress` accepts exactly when the
 *     oracle's own address rules (string operations, not the guest's
 *     helpers) accept the object's one `email` field; the saved document
 *     parses back to the normalised address, stably. `parseRecipients` gives
 *     only addresses `parseEmail` accepts, at most 10, without repeats.
 * - `fuzz/checker_answers/`: byte 0 modulo 3 picks the service; the rest is
 *   its answer body.
 *   - 0, Postmark: `parseSpamcheck` succeeds exactly when the body is an
 *     object with `"success": true` and a finite `score`; at most 64 rules,
 *     each with finite points and a name that is empty or a word from the
 *     `report`. The findings never carry `skipped` advice.
 *   - 1, DNS over HTTPS: `parseDohTxt` succeeds exactly when the body is an
 *     object whose `Status` is 0 or 3, with one record per type-16 `Answer`
 *     with string `data` among the first 64, none longer than its data; the
 *     SPF and DMARC verdicts name only the DNS check.
 *   - 2, mail-tester: refused on `"access": false` or unreadable JSON,
 *     waiting on `"status": false`, otherwise a mark in 0 to 10 with at most
 *     24 findings; a readable result links the report.
 *   Every merged list of advice has at most `MAX_DELIVERABILITY_ADVICE`
 *   entries.
 *
 * Each seed is replayed, then seeded byte mutations are checked.
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input (hex) that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import {
  DNS,
  MAX_DELIVERABILITY_ADVICE,
  checkDmarc,
  checkSpf,
  dnsFindings,
  mailTesterFindings,
  mergeAdvice,
  parseDohTxt,
  parseMailTester,
  parseSpamcheck,
  postmarkFindings,
  type Answer,
  type MailTesterAnswer,
} from "../src/deliverability.ts";
import {
  MAX_ADDRESS_BYTES,
  MAX_CHANNEL_RECIPIENTS,
  MAX_REPLY_LINES,
  MAX_REPLY_LINE_BYTES,
  Session,
  SmtpFailure,
  dotStuff,
  parseAddress,
  parseEmail,
  parseRecipients,
  readReply,
  type Security,
  type Step,
} from "../src/smtp.ts";

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated inputs checked per corpus. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);

/** Largest input checked, as the cargo-fuzz target capped it. */
const MAX_INPUT_BYTES = 32 * 1024;

/** Decodes text as the native guest did (invalid UTF-8 replaced). */
const LOSSY = new TextDecoder("utf-8", { fatal: false, ignoreBOM: true });

/**
 * Every seed of one corpus, by file name.
 *
 * @param dir - Corpus directory under `fuzz/`.
 * @returns File name and bytes, sorted by name.
 */
function corpus(dir: string): [string, Uint8Array][] {
  const root = new URL(`../fuzz/${dir}/`, import.meta.url);
  return readdirSync(root)
    .sort()
    .map((name) => [name, new Uint8Array(readFileSync(new URL(name, root)))]);
}

/**
 * Seeds a small deterministic PRNG (mulberry32).
 *
 * @param seed - Any 32-bit integer.
 * @returns A generator of floats in [0, 1).
 */
function prng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Applies one random byte edit: a splice of a fragment, a deletion, a
 * duplication, a byte swap, or a new selector byte.
 *
 * @param input - The input.
 * @param fragments - Snippets worth splicing in.
 * @param rand - The PRNG.
 * @returns The edited input.
 */
function mutate(
  input: Uint8Array,
  fragments: readonly Uint8Array[],
  rand: () => number,
): Uint8Array {
  const at = Math.floor(rand() * (input.length + 1));
  const span = Math.floor(rand() * 8);
  const cat = (...parts: Uint8Array[]): Uint8Array => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let o = 0;
    for (const p of parts) {
      out.set(p, o);
      o += p.length;
    }
    return out;
  };
  switch (Math.floor(rand() * 5)) {
    case 0:
      return cat(
        input.subarray(0, at),
        fragments[Math.floor(rand() * fragments.length)]!,
        input.subarray(at),
      );
    case 1:
      return cat(input.subarray(0, at), input.subarray(at + span));
    case 2:
      return cat(
        input.subarray(0, at),
        input.subarray(at, at + span),
        input.subarray(at, at + span),
        input.subarray(at + span),
      );
    case 3: {
      const out = input.slice();
      if (at < out.length) out[at] = Math.floor(rand() * 256);
      return out;
    }
    default: {
      const out = input.slice();
      if (out.length > 0) out[0] = Math.floor(rand() * 256);
      return out;
    }
  }
}

/**
 * Bytes as hex, for a failure report.
 *
 * @param data - The bytes.
 * @returns Lowercase hex.
 */
function hex(data: Uint8Array): string {
  return Buffer.from(data).toString("hex");
}

/**
 * Replays a corpus, then checks seeded mutations of it.
 *
 * @param name - Corpus directory.
 * @param fragments - Snippets the mutator splices in.
 * @param check - The oracle check.
 */
function fuzz(
  name: string,
  fragments: readonly string[],
  check: (input: Uint8Array) => void,
): void {
  const seeds = corpus(name);
  assert.ok(seeds.length > 0, `fuzz/${name}/ is empty`);
  for (const [file, data] of seeds) {
    try {
      check(data);
    } catch (err) {
      throw new Error(`fuzz/${name}/${file}: ${String(err)}`, { cause: err });
    }
  }
  const bytes = fragments.map((f) => new TextEncoder().encode(f));
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    let input = seeds[Math.floor(rand() * seeds.length)]![1];
    const edits = 1 + Math.floor(rand() * 3);
    for (let e = 0; e < edits; e++) input = mutate(input, bytes, rand);
    if (input.length > MAX_INPUT_BYTES) continue;
    try {
      check(input);
    } catch (err) {
      throw new Error(
        `${name}: FUZZ_SEED=${SEED} iteration ${i} input ${hex(input)}: ${String(err)}`,
        { cause: err },
      );
    }
  }
}

/** A reply as the oracle reads it: code, each line's text, bytes taken. */
type OracleReply = { code: number; lines: string[]; used: number };

/**
 * The oracle's reading of the first reply in `buf`.
 *
 * @param buf - Unread bytes.
 * @returns `undefined` while incomplete, `null` when refused, else the reply.
 */
function oracleReply(buf: Uint8Array): OracleReply | undefined | null {
  const lines: string[] = [];
  let code: number | undefined;
  let start = 0;
  for (;;) {
    const rest = buf.subarray(start);
    const nl = rest.indexOf(10);
    if (nl < 0) return rest.length > MAX_REPLY_LINE_BYTES ? null : undefined;
    let line = rest.subarray(0, nl);
    if (line.at(-1) === 13) line = line.subarray(0, line.length - 1);
    if (line.length > MAX_REPLY_LINE_BYTES || line.length < 3) return null;
    const digits = String.fromCharCode(...line.subarray(0, 3));
    if (!/^[0-9]{3}$/.test(digits)) return null;
    const n = Number(digits);
    if (n < 200 || n >= 600) return null;
    if (code !== undefined && code !== n) return null;
    code = n;
    let more: boolean;
    if (line.length === 3 || line[3] === 0x20) more = false;
    else if (line[3] === 0x2d) more = true;
    else return null;
    lines.push(LOSSY.decode(line.subarray(4)));
    start += nl + 1;
    if (!more) return { code: n, lines, used: start };
    if (lines.length >= MAX_REPLY_LINES) return null;
  }
}

/** The message every fuzzed session sends. */
const MESSAGE = "Subject: x\r\n\r\n.first\r\nbody\r\n";

/** The fuzzed password as AUTH LOGIN writes it. */
const PASSWORD_B64 = Buffer.from("s3cret-pass").toString("base64");

/**
 * `readReply`'s answer in the oracle's shape.
 *
 * @param buf - Unread bytes.
 * @returns As {@link oracleReply}.
 */
function ourReply(buf: Uint8Array): OracleReply | undefined | null {
  try {
    const r = readReply(buf);
    return r === undefined
      ? undefined
      : { code: r.reply.code, lines: [...r.reply.lines], used: r.used };
  } catch (err) {
    assert.ok(err instanceof SmtpFailure, String(err));
    return null;
  }
}

/**
 * Checks the server-stream case.
 *
 * @param data - Mode byte, then the stream.
 */
function checkSession(data: Uint8Array): void {
  if (data.length === 0) return;
  const mode = data[0]!;
  const security: Security = (["starttls", "tls", "none"] as const)[mode % 3]!;
  const hasCreds = (mode & 0x80) !== 0 && security !== "none";
  const session = new Session({
    security,
    heloName: "example.com",
    credentials: hasCreds ? { username: "user", password: "s3cret-pass" } : undefined,
    from: "from@example.com",
    recipients: ["a@example.com", "b@example.com"],
    message: MESSAGE,
    ...((mode & 0x40) === 0 ? {} : { noticesFor: "n+1.d=2@example.com" }),
  });
  let buf = data.subarray(1);
  let startedTls = 0;
  const sent: string[] = [];
  /** What the oracle says each recipient came to, from the reply codes alone. */
  const expected: string[] = [];
  for (;;) {
    const ours = ourReply(buf);
    const theirs = oracleReply(buf);
    assert.deepEqual(ours, theirs, "readReply and the oracle disagree");
    if (ours === undefined || ours === null) return;
    buf = buf.subarray(ours.used);
    let step: Step;
    try {
      step = session.onReply({ code: ours.code, lines: ours.lines });
    } catch (err) {
      assert.ok(err instanceof SmtpFailure, String(err));
      // Only an answer that is neither yes nor no leaves the message unknown.
      const unknown = sent.at(-1) === "payload" && ours.code < 400;
      assert.equal(session.unanswered(), unknown, `unanswered after ${ours.code}`);
      return;
    }
    if (sent.at(-1)?.startsWith("RCPT"))
      expected.push(ours.code < 300 ? "accepted" : ours.code < 500 ? "deferred" : "rejected");
    if (step.kind === "starttls") {
      startedTls += 1;
      assert.equal(startedTls, 1, "TLS started twice");
      assert.equal(security, "starttls", "STARTTLS outside starttls mode");
      assert.ok(!session.isTls());
      step = session.tlsStarted();
    }
    assert.notEqual(step.kind, "starttls", "two upgrades in a row");
    if (step.kind === "starttls") return;
    const { data: out } = step;
    assert.ok(/^[\x00-\x7f]*\r\n$/.test(out), `write ${JSON.stringify(out)}`);
    const isPayload = sent.at(-1) === "DATA";
    if (isPayload) {
      assert.equal(out, dotStuff(MESSAGE), "DATA payload");
      sent.push("payload");
      assert.ok(!session.unanswered(), "nothing is owed before the message is written");
      session.written();
    } else {
      const line = out.slice(0, -2);
      assert.ok(!/[\r\n]/.test(line), `command line ${JSON.stringify(out)}`);
      const verb = line.split(" ")[0]!;
      if (security !== "none" && !session.isTls())
        assert.ok(verb === "EHLO" || verb === "STARTTLS", `${verb} before TLS`);
      if (verb === "AUTH" || line === PASSWORD_B64)
        assert.ok(hasCreds && session.isTls(), "credentials without TLS");
      const before: Record<string, string[]> = {
        MAIL: ["EHLO", "AUTH"],
        RCPT: ["MAIL", "RCPT"],
        DATA: ["RCPT"],
      };
      const expected = before[verb];
      if (expected !== undefined) {
        const prev = sent.at(-1) ?? "";
        assert.ok(
          expected.some((p) => prev.startsWith(p)) || prev === PASSWORD_B64,
          `${verb} after ${prev}`,
        );
      }
      if (verb === "RCPT" && sent.at(-1)?.startsWith("RCPT"))
        assert.equal(line.split(" NOTIFY=")[0], "RCPT TO:<b@example.com>");
      sent.push(line.startsWith("AUTH") || line.startsWith("EHLO") ? verb : line);
    }
    if (step.kind === "done") {
      assert.equal(out, "QUIT\r\n");
      assert.ok(session.finished());
      assert.deepEqual(
        session.results().map((r) => r.state),
        expected,
        "recipient states",
      );
      for (const { state, code } of session.results()) {
        assert.equal(code === undefined, state === "accepted");
        assert.ok(code === undefined || /^[45]\d\d( [45]\.\d{1,3}\.\d{1,3})?$/.test(code), code);
      }
      assert.equal(sent.includes("payload"), expected.includes("accepted"), "who got the message");
      assert.throws(() => session.onReply({ code: 250, lines: [""] }), SmtpFailure);
      return;
    }
  }
}

/** Unicode White_Space without U+FEFF, as Rust's `trim` reads it. */
const WS =
  "[\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000]";

/** Leading and trailing white space. */
const TRIM = new RegExp(`^${WS}+|${WS}+$`, "gu");

/**
 * Whether `c` is RFC 5322 `atext`, by the oracle's own list.
 *
 * @param c - One character.
 * @returns Whether it is atext.
 */
function atext(c: string): boolean {
  return /^[A-Za-z0-9]$/.test(c) || "!#$%&'*+/=?^_`{|}~-".includes(c);
}

/**
 * The oracle's address rules.
 *
 * @param raw - The address as written.
 * @returns The normalised address, or `undefined`.
 */
function oracleEmail(raw: string): string | undefined {
  const text = raw.replace(TRIM, "");
  if (text === "" || [...text].length > 254) return undefined;
  const at = text.lastIndexOf("@");
  if (at < 0) return undefined;
  const local = text.slice(0, at);
  const domain = text.slice(at + 1);
  if (local === "" || Buffer.byteLength(local) > 64) return undefined;
  if (local.startsWith(".") || local.endsWith(".") || local.includes("..")) return undefined;
  if (![...local].every((c) => c === "." || atext(c))) return undefined;
  const labels = domain.split(".");
  if (labels.length < 2) return undefined;
  for (const label of labels) {
    if (label === "" || label.length > 63 || label.startsWith("-") || label.endsWith("-"))
      return undefined;
    if (!/^[A-Za-z0-9-]+$/.test(label)) return undefined;
  }
  if (/^[0-9]+$/.test(labels.at(-1)!)) return undefined;
  return `${local}@${domain.toLowerCase()}`;
}

/**
 * Parses JSON, or `undefined`.
 *
 * @param text - The text.
 * @returns The value.
 */
function json(text: string): unknown {
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * Whether `v` is a plain JSON object.
 *
 * @param v - The value.
 * @returns Whether it is an object (not an array or null).
 */
function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/**
 * Checks the address-document case.
 *
 * @param text - The document.
 */
function checkAddress(text: string): void {
  let expected: string | undefined;
  if (Buffer.byteLength(text) <= MAX_ADDRESS_BYTES) {
    const doc = json(text);
    if (isObject(doc) && Object.keys(doc).length === 1 && typeof doc["email"] === "string")
      expected = oracleEmail(doc["email"]);
  }
  let got;
  try {
    got = parseAddress(text);
  } catch (err) {
    assert.ok(err instanceof SmtpFailure, String(err));
    assert.ok(err.message !== "");
    assert.equal(
      expected,
      undefined,
      `parseAddress refused ${JSON.stringify(text)} but the oracle says ${expected}`,
    );
  }
  if (got !== undefined) {
    assert.equal(got.email, expected, "parseAddress accepted what the oracle refuses");
    assert.deepEqual(JSON.parse(got.addressJson), { email: expected });
    assert.equal(parseAddress(got.addressJson).addressJson, got.addressJson);
  }
  let list: string[] | undefined;
  try {
    list = parseRecipients(text);
  } catch (err) {
    assert.ok(err instanceof SmtpFailure, String(err));
  }
  if (list !== undefined) {
    assert.ok(list.length > 0 && list.length <= MAX_CHANNEL_RECIPIENTS);
    list.forEach((email, i) => {
      assert.equal(parseEmail(email, "x"), email);
      assert.equal(oracleEmail(email), email);
      assert.ok(!list.slice(0, i).includes(email), "repeat");
    });
  }
}

/**
 * Checks one SMTP input.
 *
 * @param data - Case byte, then the input.
 */
function checkSmtp(data: Uint8Array): void {
  if (data.length === 0) return;
  if (data[0]! % 2 === 0) checkSession(data.subarray(1));
  else checkAddress(LOSSY.decode(data.subarray(1)));
}

/**
 * A finite number, or a string holding one, as the services write them.
 *
 * @param v - The value.
 * @returns Whether it is finite.
 */
function finite(v: unknown): boolean {
  if (typeof v === "number") return Number.isFinite(v);
  if (typeof v !== "string") return false;
  const t = v.replace(TRIM, "");
  return (
    /^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?$/.test(t) && Number.isFinite(Number(t))
  );
}

/**
 * Checks that merged advice keeps to the cap.
 *
 * @param advice - The advice.
 */
function capped(advice: Parameters<typeof mergeAdvice>[0]): void {
  assert.ok(mergeAdvice(advice).length <= MAX_DELIVERABILITY_ADVICE, "advice cap");
}

/**
 * Checks one checker answer.
 *
 * @param data - Selector byte, then the body.
 */
function checkAnswer(data: Uint8Array): void {
  if (data.length === 0) return;
  const body = LOSSY.decode(data.subarray(1));
  const doc = json(body);
  switch (data[0]! % 3) {
    case 0: {
      const parsed = parseSpamcheck(body);
      const expected = isObject(doc) && doc["success"] === true && finite(doc["score"]);
      assert.equal(parsed.ok, expected, "spamcheck accepted wrongly");
      if (parsed.ok) {
        const report = isObject(doc) && typeof doc["report"] === "string" ? doc["report"] : "";
        assert.ok(parsed.value.rules.length <= 64, "too many rules");
        for (const rule of parsed.value.rules) {
          assert.ok(Number.isFinite(rule.points), "rule points");
          assert.ok(/^[A-Za-z0-9_]*$/.test(rule.name), `rule name ${rule.name}`);
          assert.ok(
            rule.name === "" || report.includes(rule.name),
            "rule name not from the report",
          );
        }
      }
      const [, advice] = postmarkFindings(parsed);
      assert.ok(
        advice.every((a) => a.outcome !== "skipped"),
        "skipped advice",
      );
      capped(advice);
      return;
    }
    case 1: {
      const parsed = parseDohTxt(body);
      const status = isObject(doc) ? doc["Status"] : undefined;
      assert.equal(parsed.ok, status === 0 || status === 3, "DoH answer accepted wrongly");
      if (parsed.ok) {
        const answers =
          isObject(doc) && Array.isArray(doc["Answer"]) ? (doc["Answer"] as unknown[]) : [];
        const datas = answers
          .slice(0, 64)
          .filter(
            (a): a is Record<string, unknown> =>
              isObject(a) && a["type"] === 16 && typeof a["data"] === "string",
          )
          .map((a) => a["data"] as string);
        assert.equal(parsed.value.length, datas.length, "one record per TXT answer");
        parsed.value.forEach((record, i) =>
          assert.ok(record.length <= datas[i]!.length, "a record grew"),
        );
        assert.deepEqual(checkSpf("example.com", parsed.value).sources, [DNS]);
        assert.deepEqual(checkDmarc("example.com", parsed.value).sources, [DNS]);
      }
      capped(dnsFindings("example.com", parsed, parsed)[1]);
      return;
    }
    default: {
      const parsed: Answer<MailTesterAnswer> = parseMailTester(body);
      const denied = isObject(doc) && doc["access"] === false;
      const waiting = isObject(doc) && doc["status"] === false;
      if (doc === undefined || denied)
        assert.ok(!parsed.ok, "unreadable or refused answer accepted");
      else if (waiting)
        assert.deepEqual(parsed, { ok: true, value: { kind: "waiting" } }, "should wait");
      if (parsed.ok && parsed.value.kind === "ready") {
        assert.ok(parsed.value.mark >= 0 && parsed.value.mark <= 10, `mark ${parsed.value.mark}`);
        assert.ok(parsed.value.findings.length <= 24, "too many findings");
      }
      const url = "https://www.mail-tester.com/acct-1";
      const [check, advice] = mailTesterFindings(parsed, url);
      if (parsed.ok) assert.equal(check.reportUrl, url, "report link");
      capped(advice);
    }
  }
}

test("SMTP streams and addresses match the oracle", () => {
  fuzz(
    "smtp_session",
    [
      "\r\n",
      "\n",
      "250 ",
      "250-",
      "220 ",
      "334 ",
      "354 ",
      "421 ",
      "535 ",
      "STARTTLS",
      "AUTH PLAIN LOGIN",
      "SIZE 10",
      "@",
      ".",
      '"',
      "{",
      "}",
      '"email":',
      "é",
      ",",
    ],
    checkSmtp,
  );
});

test("checker answers match the oracle", () => {
  fuzz(
    "checker_answers",
    [
      '"',
      "{",
      "}",
      "[",
      "]",
      ":",
      ",",
      "true",
      "false",
      "null",
      "1e999",
      "-0",
      "NaN",
      '"score":',
      '"Status":0',
      '"type":16',
      '"access":false',
      '"status":false',
      '"mark":',
    ],
    checkAnswer,
  );
});
