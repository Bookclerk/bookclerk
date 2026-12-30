/**
 * Parity with the native guest this one replaces: every answer in
 * `fixtures/rust-vectors.json` was written by the Rust `email` guest
 * (replies, sessions over the old `smtp_session` corpus, addresses, MIME
 * building, the text parts of a composed message, and the deliverability
 * readers over the old `checker_answers` corpus), and the TypeScript guest
 * must give the same answer to each.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { NotificationMessage } from "@bookclerk/plugin-sdk/workerd";
import {
  buildMessage,
  encodeHeaderText,
  encodeQuotedPrintable,
  mailbox,
  messageId,
  oneLine,
  rfc5322Date,
  type InlineImage,
} from "@bookclerk/email/mime";
import {
  linkHost,
  linkLabel,
  plainBody,
  plainFooter,
  simpleHtml,
  wordedFor,
} from "../src/compose.ts";
import {
  dnsFindings,
  mailTesterFindings,
  mergeAdvice,
  ok,
  parseDohTxt,
  parseMailTester,
  parseSpamcheck,
  postmarkFindings,
  type Findings,
} from "../src/deliverability.ts";
import {
  Session,
  SmtpFailure,
  dotStuff,
  parseAddress,
  parseEmail,
  parseRecipients,
  readReply,
  splitHostPort,
  type Security,
} from "../src/smtp.ts";

/** The vectors file, loosely typed. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Json = any;

/** The Rust guest's answers. */
const V: Json = JSON.parse(
  readFileSync(new URL("./fixtures/rust-vectors.json", import.meta.url), "utf8"),
);

/**
 * Bytes from hex.
 *
 * @param hex - Lowercase hex.
 * @returns The bytes.
 */
function bytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i += 1) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

/**
 * The Rust error code's `Debug` name for a wire code.
 *
 * @param code - Wire code.
 * @returns `InvalidParams` and so on.
 */
function rustCode(code: string): string {
  return code
    .split("_")
    .map((w) => w[0]!.toUpperCase() + w.slice(1))
    .join("");
}

/**
 * Runs `f` and shapes its answer as the vectors do.
 *
 * @param f - The call.
 * @returns `{ok}` or `{error: {code, message}}`.
 */
function result(f: () => unknown): Json {
  try {
    return { ok: f() };
  } catch (err) {
    if (err instanceof SmtpFailure)
      return { error: { code: rustCode(err.code), message: err.message } };
    throw err;
  }
}

/**
 * A check and its advice as the vectors write them.
 *
 * @param f - The findings.
 * @returns The JSON shape.
 */
function findings(f: Findings): Json {
  return { check: { reportUrl: null, ...f[0] }, advice: f[1] };
}

test("replies read as the native guest read them", () => {
  for (const v of V.replies) {
    let got: Json;
    try {
      const r = readReply(bytes(v.input));
      got =
        r === undefined
          ? { incomplete: true }
          : { code: r.reply.code, lines: r.reply.lines, used: r.used };
    } catch (err) {
      assert.ok(err instanceof SmtpFailure);
      got = { error: { code: rustCode(err.code), message: err.message } };
    }
    assert.deepEqual(got, v.result, v.input);
  }
});

test("sessions write what the native guest wrote", () => {
  for (const v of V.sessions) {
    const mode: number = v.mode;
    const security: Security = (["starttls", "tls", "none"] as const)[mode % 3]!;
    const credentials =
      (mode & 0x80) !== 0 && security !== "none"
        ? { username: "user", password: "s3cret-pass" }
        : undefined;
    const session = new Session({
      security,
      heloName: "example.com",
      credentials,
      from: "from@example.com",
      recipients: ["a@example.com", "b@example.com"],
      message: "Subject: x\r\n\r\n.first\r\nbody\r\n",
    });
    const steps: Json[] = [];
    let buf = bytes(v.stream);
    let end: Json;
    for (;;) {
      let r;
      try {
        r = readReply(buf);
      } catch (err) {
        assert.ok(err instanceof SmtpFailure);
        end = { steps, end: "error", error: { code: rustCode(err.code), message: err.message } };
        break;
      }
      if (r === undefined) {
        end = { steps, end: "incomplete" };
        break;
      }
      buf = buf.subarray(r.used);
      try {
        const step = session.onReply(r.reply);
        if (step.kind === "write") steps.push({ write: step.data });
        else if (step.kind === "starttls") {
          steps.push("starttls");
          const next = session.tlsStarted();
          assert.equal(next.kind, "write");
          if (next.kind === "write") steps.push({ write: next.data });
        } else {
          steps.push({ done: step.data });
          end = { steps, end: "done" };
          break;
        }
      } catch (err) {
        assert.ok(err instanceof SmtpFailure);
        end = { steps, end: "error", error: { code: rustCode(err.code), message: err.message } };
        break;
      }
    }
    // The native guest gave the whole message up at the first refused
    // recipient; this one goes on to the next, so only the steps up to there
    // are the same.
    const refused =
      v.result.end === "error" &&
      /refused the recipient|deferred the recipient/.test(v.result.error.message);
    if (refused) end = { ...v.result, steps: steps.slice(0, v.result.steps.length) };
    assert.deepEqual(end, v.result, `${v.name} mode ${mode}`);
  }
});

test("addresses, recipients and destinations parse as the native guest parsed them", () => {
  for (const v of V.emails)
    assert.deepEqual(
      result(() => parseEmail(v.raw, "the address")),
      v.result,
      v.raw,
    );
  for (const v of V.addresses) {
    assert.deepEqual(
      result(() => parseAddress(v.input)),
      v.address,
      v.input,
    );
    assert.deepEqual(
      result(() => parseRecipients(v.input)),
      v.recipients,
      v.input,
    );
  }
  for (const v of V.recipients)
    assert.deepEqual(
      result(() => parseRecipients(v.raw)),
      v.result,
      v.raw,
    );
  for (const v of V.hostports)
    assert.deepEqual(
      result(() => splitHostPort(v.raw)),
      v.result,
      v.raw,
    );
});

test("MIME helpers write what the native guest wrote", () => {
  for (const v of V.qp) assert.equal(encodeQuotedPrintable(v.in), v.out, v.in);
  for (const v of V.headers) assert.equal(encodeHeaderText(v.in), v.out, v.in);
  for (const v of V.mailboxes) assert.equal(mailbox(v.name, v.address), v.out, v.name);
  for (const v of V.dates) assert.equal(rfc5322Date(v.secs), v.out, String(v.secs));
  for (const v of V.messageIds) assert.equal(messageId(v.n, v.d, v.from), v.out);
  for (const v of V.dotStuff) assert.equal(dotStuff(v.in), v.out, v.in);
  for (const v of V.oneLine) assert.equal(oneLine(v.in), v.out, v.in);
  const images: InlineImage[] = [
    {
      contentId: "mark@bookclerk",
      contentType: "image/png",
      filename: "book clerk.png\r\n",
      bytes: new Uint8Array([137, 80, 78, 71, 1, 2, 3, 250, 251, 252]),
    },
  ];
  for (const v of V.messages) {
    const built = buildMessage({
      from: "a@x.com",
      fromName: "Café Lib",
      to: ["a@x.com", "b@x.com"],
      subject: "Subject\r\nInjected: yes ✓",
      text: "Body\n.line",
      html: v.html ?? undefined,
      images: v.images ? images : [],
      messageId: "n.d@x.com",
      date: "Mon, 23 Nov 2026 05:00:00 +0000",
      boundary: "=_b",
    });
    assert.equal(built, v.out);
  }
});

/**
 * A vector's message as the SDK type.
 *
 * @param m - The JSON.
 * @returns The message.
 */
function message(m: Json): NotificationMessage {
  const out: NotificationMessage = {
    notificationId: m.notificationId,
    notificationType: m.notificationType,
    severity: "info",
    title: m.title,
    text: m.text,
    fields: m.fields,
    alertAction: "none",
    sensitive: m.sensitive,
  };
  if (m.html !== null) out.html = m.html;
  if (m.link !== null) out.link = m.link;
  if (m.libraryOrigin !== null) out.libraryOrigin = m.libraryOrigin;
  return out;
}

test("the text parts and the plain HTML match the native guest's", () => {
  for (const v of V.compose) {
    const worded = wordedFor(message(v.message), v.sender);
    assert.deepEqual(worded, message(v.worded), v.sender);
    assert.equal(plainBody(worded, v.sender), v.plain);
    assert.equal(plainFooter(worded), v.footer);
    assert.equal(simpleHtml(worded, v.sender), v.simple);
    assert.equal(linkLabel(v.sender), v.label);
  }
  for (const v of V.linkHosts) assert.equal(linkHost(v.in) ?? null, v.out, v.in);
});

test("checker answers read as the native guest read them", () => {
  for (const v of V.answers) {
    let got: Json;
    if (v.kind === 0) got = findings(postmarkFindings(parseSpamcheck(v.body)));
    else if (v.kind === 1) {
      const r = parseDohTxt(v.body);
      got = {
        records: r.ok ? { ok: r.value } : { error: r.why },
        dns: findings(dnsFindings("example.com", r, r)),
      };
    } else {
      const r = parseMailTester(v.body);
      got = findings(mailTesterFindings(r, "https://www.mail-tester.com/acct-tok"));
    }
    // The native guest summed no rules to -0 and printed "-0.0"; this one
    // prints "0.0".
    const expected = JSON.parse(JSON.stringify(v.out).replace("content -0.0 (", "content 0.0 ("));
    assert.deepEqual(got, expected, `${v.name}: ${v.body}`);
  }
  assert.deepEqual(
    mergeAdvice([
      { outcome: "warning", title: "Same", detail: "w", sources: ["A"] },
      { outcome: "passed", title: "Pass", detail: "p", sources: ["A"] },
      { outcome: "failed", title: "same", detail: "f", sources: ["B", "A"] },
      { outcome: "warning", title: "Other", detail: "o", sources: ["C"] },
    ]),
    V.merged,
  );
  assert.deepEqual(findings(mailTesterFindings(ok(undefined), "")), V.noAccount);
  assert.deepEqual(findings(mailTesterFindings(ok({ kind: "waiting" }), "https://r")), V.waiting);
  assert.deepEqual(findings(mailTesterFindings({ ok: false, why: "why" }, "")), V.notRun);
});
