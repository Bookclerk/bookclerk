/**
 * The notifier's settings, sends, health, validation and deliverability
 * check, with sockets from the SDK test kit and canned checkers.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import type {
  NetworkGrant,
  NotificationMessage,
  NotifySendParams,
} from "@bookclerk/plugin-sdk/workerd";
import { createTestConnect, type TestConnect } from "@bookclerk/plugin-sdk/testkit";
import { CheckerFailure, type Checkers } from "../src/checkers.ts";
import {
  EmailNotifier,
  SERVER_SETTING,
  randomBoundary,
  randomToken,
  recipientKey,
  readSettings,
  type Outside,
  type Settings,
} from "../src/notifier.ts";
import { SmtpFailure } from "../src/smtp.ts";
import { type ServerScript, accepting, decodeQp, seen, type Seen } from "./server.ts";
import { NO_THEME, READING_ROOM } from "./themes.ts";

/**
 * A grant whose `server` setting is in `state` at `destination`.
 *
 * @param state - The setting's grant state.
 * @param destination - Its destination.
 * @returns The grant.
 */
function grant(
  state: "approved" | "pending" | "unset" | "invalid",
  destination: string,
): NetworkGrant {
  return {
    outbound: true,
    domains: [],
    tcp: [],
    settings: [{ key: SERVER_SETTING, network: "tcp", destination, state }],
  } as NetworkGrant;
}

/** An approved grant for `smtp.example.com:587`. */
const APPROVED = grant("approved", "smtp.example.com:587");

/**
 * Complete settings for a STARTTLS server with a sign-in.
 *
 * @param over - Settings to replace.
 * @returns The `CONFIG` document.
 */
function config(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    server: "smtp.example.com",
    security: "starttls",
    username: " clerk ",
    from_address: "Clerk@Example.com",
    from_name: "Bookclerk",
    to: "ops@example.com, oncall@example.com",
    ...over,
  };
}

/**
 * The code `readSettings` throws, or `ok`.
 *
 * @param cfg - `CONFIG`.
 * @param network - The grant.
 * @returns The wire code.
 */
function code(cfg: Record<string, unknown>, network: NetworkGrant | undefined): string {
  try {
    readSettings(cfg, {}, network);
    return "ok";
  } catch (err) {
    assert.ok(err instanceof SmtpFailure);
    return err.code;
  }
}

test("settings are read from config, secrets and the grant", () => {
  const s = readSettings(config(), { password: "pw" }, APPROVED);
  assert.deepEqual(s.server, { hostname: "smtp.example.com", port: 587 });
  assert.equal(s.security, "starttls");
  assert.deepEqual(s.credentials, { username: "clerk", password: "pw" });
  assert.equal(s.from, "Clerk@example.com");
  assert.equal(s.fromName, "Bookclerk");
  const bare = readSettings(config({ security: "", username: "" }), {}, APPROVED);
  assert.equal(bare.security, "starttls");
  assert.equal(bare.credentials, undefined);
  assert.deepEqual(
    readSettings(config({ mail_tester_account: " acct " }), {}, APPROVED).mailTesterAccount,
    { ok: true, value: "acct" },
  );
  assert.equal(
    readSettings(config({ mail_tester_account: "bad name!" }), {}, APPROVED).mailTesterAccount.ok,
    false,
  );
  assert.equal(
    readSettings(config({ mail_tester_account: "a".repeat(41) }), {}, APPROVED).mailTesterAccount
      .ok,
    false,
  );
  // Non-string values read as empty.
  assert.equal(readSettings(config({ from_name: 7 }), undefined, APPROVED).fromName, "");
});

test("unusable settings say why", () => {
  assert.equal(code(config(), undefined), "invalid_params");
  assert.equal(
    code(config(), { outbound: true, domains: [], tcp: [], settings: [] } as NetworkGrant),
    "invalid_params",
  );
  assert.equal(code(config(), grant("unset", "")), "invalid_params");
  assert.equal(code(config(), grant("invalid", "")), "invalid_params");
  assert.equal(code(config(), grant("pending", "smtp.example.com:587")), "network_not_granted");
  assert.equal(code(config(), grant("approved", "smtp.example.com")), "invalid_params");
  assert.equal(code(config({ security: "none" }), APPROVED), "invalid_params");
  assert.equal(code(config({ security: "ssl" }), APPROVED), "invalid_params");
  assert.equal(code(config({ from_address: "clerk" }), APPROVED), "invalid_params");
  assert.equal(code(config({ security: "none", username: "" }), APPROVED), "ok");
});

/** A rendered message. */
const MESSAGE: NotificationMessage = {
  notificationId: "n-7",
  notificationType: "invite",
  severity: "info",
  title: "You're invited",
  text: "Pat invited you.\n\nUse the link below.",
  link: "https://library.example.com/claim?t=a&b",
  fields: [{ name: "Library", value: "Home <books>" }],
  alertAction: "none",
  sensitive: true,
  libraryOrigin: "https://library.example.com/",
};

/** Checkers that must not be called. */
const NO_CHECKERS: Checkers = {
  spamcheck: () => assert.fail("spamcheck"),
  txt: () => assert.fail("txt"),
  mailTester: () => assert.fail("mailTester"),
  pause: async () => undefined,
};

/**
 * What the notifier reaches out through, fixed.
 *
 * @param connect - Sockets.
 * @param over - Fields to replace.
 * @returns The outside.
 */
function outside(connect: TestConnect, over: Partial<Outside> = {}): Outside {
  return {
    connect,
    checkers: NO_CHECKERS,
    render: async (props) => `<!doctype html><html><body>${props.title}</body></html>`,
    token: () => "tok",
    boundary: () => "=_b",
    now: () => 1_795_410_000,
    clock: () => 0,
    sessionTimeoutMs: 1000,
    ...over,
  };
}

/**
 * Open-relay settings (no TLS, no sign-in).
 *
 * @param over - Settings to replace.
 * @returns The settings.
 */
function openRelay(over: Record<string, unknown> = {}): Settings {
  return readSettings(config({ security: "none", username: "", ...over }), {}, APPROVED);
}

/**
 * An accepting server and what it saw.
 *
 * @param script - How it behaves.
 * @returns The `connect()` and the record.
 */
function server(script: ServerScript = {}): [TestConnect, Seen] {
  const s = seen();
  return [createTestConnect({ serve: (conn) => accepting(conn, script, s) }), s];
}

/**
 * Params for a send.
 *
 * @param kind - The destination kind.
 * @param addressJson - The patron's address document.
 * @returns The params.
 */
function sendParams(kind: "channel" | "personal", addressJson = ""): NotifySendParams {
  return {
    message: MESSAGE,
    destination: { kind, destinationId: kind === "personal" ? "p1" : "c1", addressJson },
    theme: NO_THEME,
    recipients: [],
  };
}

test("a send is laid out in the look the host sent with it", async () => {
  const [connect, s] = server();
  const looks: unknown[] = [];
  const notifier = new EmailNotifier(
    openRelay(),
    outside(connect, {
      render: (props) => {
        looks.push(props.theme);
        return Promise.resolve("<!doctype html><p>x</p>");
      },
    }),
  );
  await notifier.send({ ...sendParams("channel"), theme: READING_ROOM });
  await notifier.send(sendParams("channel"));
  const [themed, plain] = looks as [{ page: string; logo: unknown }, unknown];
  assert.equal(themed.page, "#eef3ee");
  assert.deepEqual(themed.logo, { width: 120, height: 30, alt: "Elm Street" });
  assert.equal(plain, undefined);
  assert.ok(s.data.join("").includes('filename="logo.png"'));
});

test("a personal send goes to the patron", async () => {
  const [connect, s] = server();
  const notifier = new EmailNotifier(openRelay(), outside(connect));
  assert.deepEqual(await notifier.send(sendParams("personal", '{"email":"Pat@Example.org"}')), {
    messageId: "n-7.p1@example.com",
    state: "accepted",
  });
  assert.equal(s.commands[0], "EHLO example.com");
  assert.match(s.commands[1]!, /^MAIL FROM:<Clerk@example\.com> SIZE=\d+$/);
  assert.equal(s.commands[2], "RCPT TO:<Pat@example.org>");
  assert.equal(s.commands[3], "DATA");
  assert.equal(s.commands.at(-1), "QUIT");
  const mail = s.data.join("");
  assert.ok(
    mail.startsWith('From: "Bookclerk" <Clerk@example.com>\r\nTo: Pat@example.org\r\n'),
    mail,
  );
  assert.ok(mail.includes("\r\nSubject: You're invited\r\n"));
  assert.ok(mail.includes("\r\nDate: Mon, 23 Nov 2026 05:00:00 +0000\r\n"));
  assert.ok(mail.includes("\r\nMessage-ID: <n-7.p1@example.com>\r\n"));
  assert.ok(mail.includes('boundary="=_b'));
  const text = mail
    .split("Content-Transfer-Encoding: quoted-printable\r\n\r\n")[1]!
    .split("\r\n--=_b")[0]!;
  assert.ok(decodeQp(text).includes("https://library.example.com/claim?t=a&b"));
  // The branded HTML carries the logo as an inline part.
  assert.ok(mail.includes("Content-ID: <mark@bookclerk>"), mail);
});

test("a channel send goes to the to setting", async () => {
  const [connect, s] = server();
  await new EmailNotifier(openRelay(), outside(connect)).send(sendParams("channel"));
  assert.equal(s.commands[2], "RCPT TO:<ops@example.com>");
  assert.equal(s.commands[3], "RCPT TO:<oncall@example.com>");
});

test("a channel is answered address by address, and tried again only where asked", async () => {
  const [connect, s] = server({
    rcpt: { "gone@example.com": "550 5.1.1 no such user", "busy@example.com": "450 4.2.1 later" },
  });
  const to = "ops@example.com, gone@example.com, busy@example.com";
  const notifier = new EmailNotifier(openRelay({ to }), outside(connect));
  const first = await notifier.send(sendParams("channel"));
  assert.equal(first.messageId, "n-7.c1@example.com");
  assert.deepEqual(
    first.recipients?.map(({ label, state, code }) => [label, state, code]),
    [
      ["o***@example.com", "accepted", undefined],
      ["g***@example.com", "rejected", "550 5.1.1"],
      ["b***@example.com", "deferred", "450 4.2.1"],
    ],
  );
  // One message, for the address the server took.
  assert.equal(s.commands.filter((c) => c === "DATA").length, 1);
  assert.ok(!JSON.stringify(first).includes("ops@"), "no address reaches the log");

  const busy = first.recipients![2]!.recipient;
  assert.equal(busy, await recipientKey("c1", "busy@example.com"));
  s.commands.length = 0;
  const again = await notifier.send({ ...sendParams("channel"), recipients: [busy, "0ld"] });
  assert.deepEqual(
    s.commands.filter((c) => c.startsWith("RCPT")),
    ["RCPT TO:<busy@example.com>"],
  );
  assert.ok(!s.commands.includes("DATA"), "nobody took it, so nothing is sent");
  assert.deepEqual(
    again.recipients?.map(({ recipient, state, code }) => [recipient, state, code]),
    [
      ["0ld", "rejected", "removed"],
      [busy, "deferred", "450 4.2.1"],
    ],
  );
});

test("a refused only recipient fails the send", async () => {
  const [connect] = server({ rcpt: { "pat@example.org": "550 5.1.1 Pat left" } });
  await assert.rejects(
    new EmailNotifier(openRelay(), outside(connect)).send(
      sendParams("personal", '{"email":"pat@example.org"}'),
    ),
    (err: unknown) =>
      err instanceof SmtpFailure && err.code === "not_found" && err.message.endsWith("(550 5.1.1)"),
  );
});

test("a lost answer says the message may have gone out", async () => {
  const [connect] = server({ accept: null });
  const notifier = new EmailNotifier(openRelay(), outside(connect));
  const personal = await notifier.send(sendParams("personal", '{"email":"pat@example.org"}'));
  assert.deepEqual(personal, { messageId: "n-7.p1@example.com", state: "ambiguous" });
  const channel = await notifier.send(sendParams("channel"));
  assert.deepEqual(
    channel.recipients?.map((r) => r.state),
    ["ambiguous", "ambiguous"],
  );
});

test("delivery notices are asked for only when set and offered", async () => {
  const params = sendParams("personal", '{"email":"pat@example.org"}');
  params.message.sensitive = false;
  const envelope = async (dsn: boolean, over: Record<string, unknown>): Promise<string[]> => {
    const [connect, s] = server({ dsn });
    await new EmailNotifier(openRelay(over), outside(connect)).send(params);
    return s.commands.slice(1, 3).map((c) => c.replace(/ SIZE=\d+/, ""));
  };
  const plain = ["MAIL FROM:<Clerk@example.com>", "RCPT TO:<pat@example.org>"];
  assert.deepEqual(await envelope(true, {}), plain, "off by default");
  assert.deepEqual(await envelope(false, { delivery_notices: true }), plain, "not offered");
  assert.deepEqual(
    await envelope(true, { delivery_notices: true, bounce_address: "bounces@example.com" }),
    [
      "MAIL FROM:<bounces@example.com> RET=HDRS ENVID=n-7.p1@example.com",
      "RCPT TO:<pat@example.org> NOTIFY=FAILURE,DELAY",
    ],
  );
  params.message.sensitive = true;
  assert.deepEqual(
    await envelope(true, { delivery_notices: true }),
    plain,
    "never for a message with a sign-in link",
  );
  assert.equal(code(config({ bounce_address: "nope" }), APPROVED), "invalid_params");
});

test("a renderer that fails falls back to the plain HTML without the logo", async () => {
  const [connect, s] = server();
  const render = () => Promise.reject(new Error("no"));
  await new EmailNotifier(openRelay(), outside(connect, { render })).send(sendParams("channel"));
  const mail = s.data.join("");
  assert.ok(!mail.includes("Content-ID: <mark@bookclerk>"), mail);
  assert.ok(mail.includes("Content-Type: text/html"), mail);
});

test("health and validation never connect", async () => {
  const [connect] = server();
  const ok = new EmailNotifier(readSettings(config(), {}, APPROVED), outside(connect));
  assert.deepEqual(ok.health(), { ok: true, detail: "" });
  assert.equal(
    new EmailNotifier(readSettings(config({ to: "  " }), {}, APPROVED), outside(connect)).health()
      .ok,
    true,
  );
  const bad = new EmailNotifier(
    readSettings(config({ to: "nope" }), {}, APPROVED),
    outside(connect),
  ).health();
  assert.ok(!bad.ok && bad.detail.includes("to setting"), bad.detail);
  /**
   * What `readSettings` threw.
   *
   * @param network - The grant.
   * @returns The failure.
   */
  const thrown = (network: NetworkGrant | undefined): SmtpFailure => {
    try {
      readSettings(config(), {}, network);
    } catch (err) {
      assert.ok(err instanceof SmtpFailure);
      return err;
    }
    assert.fail("settings were usable");
  };
  assert.deepEqual(new EmailNotifier(thrown(undefined), outside(connect)).health(), {
    ok: true,
    detail: "no mail server set yet",
  });
  const pending = new EmailNotifier(thrown(grant("pending", "x:1")), outside(connect));
  const health = pending.health();
  assert.ok(!health.ok && health.detail.includes("approval"), health.detail);
  await assert.rejects(
    pending.send(sendParams("channel")),
    (err: unknown) => err instanceof SmtpFailure && err.code === "network_not_granted",
  );
  assert.deepEqual(ok.validateDestination({ addressJson: '{"email":" Pat@Example.org "}' }), {
    addressJson: '{"email":"Pat@example.org"}',
    label: "Pat@example.org",
  });
  assert.throws(
    () => ok.validateDestination({ addressJson: "{}" }),
    (err: unknown) => err instanceof SmtpFailure && err.code === "invalid_params",
  );
  assert.equal(connect.dials.length, 0);
});

test("the live token and boundary are fresh", () => {
  assert.match(randomToken(), /^[0-9a-f]{12}$/);
  const [a, b] = [randomBoundary(), randomBoundary()];
  assert.ok(a.startsWith("=_bookclerk_") && a !== b);
});

/**
 * Canned checkers that record their calls.
 *
 * @param calls - Filled in with each call.
 * @param mailTester - mail-tester answers in order; the last repeats. A
 *   `CheckerFailure` is thrown.
 * @returns The checkers.
 */
function canned(calls: string[], mailTester: (string | CheckerFailure)[]): Checkers {
  return {
    spamcheck: async (raw) => {
      calls.push("spamcheck");
      assert.ok(raw.includes("\r\nTo: Clerk@example.com\r\n"), raw);
      return '{"success":true,"score":"0.1","rules":[],"report":""}';
    },
    txt: async (name) => {
      calls.push(`txt ${name}`);
      return name.startsWith("_dmarc.")
        ? '{"Status":3}'
        : '{"Status":0,"Answer":[{"type":16,"data":"\\"v=spf1 mx -all\\""}]}';
    },
    mailTester: async (id) => {
      calls.push(`mail-tester ${id}`);
      const next = mailTester.length > 1 ? mailTester.shift()! : mailTester[0]!;
      if (next instanceof CheckerFailure) throw next;
      return next;
    },
    pause: async () => undefined,
  };
}

test("a deliverability check runs every checker and merges advice", async () => {
  const [connect, s] = server();
  const calls: string[] = [];
  const checkers = canned(calls, [
    '{"status":false}',
    // One poll that fails to reach mail-tester does not end the run.
    new CheckerFailure("www.mail-tester.com could not be reached"),
    '{"mark":9.6,"signature":{"title":"Not signed with DKIM","statusClass":"warning"}}',
  ]);
  const report = await new EmailNotifier(
    openRelay({ mail_tester_account: "acct" }),
    outside(connect, { checkers }),
  ).checkDeliverability({ message: MESSAGE, theme: NO_THEME });
  assert.deepEqual(calls, [
    "spamcheck",
    "txt example.com",
    "txt _dmarc.example.com",
    "mail-tester acct-tok",
    "mail-tester acct-tok",
    "mail-tester acct-tok",
  ]);
  assert.ok(s.commands.includes("RCPT TO:<acct-tok@srv1.mail-tester.com>"));
  assert.deepEqual(
    report.checks.map((c) => c.outcome),
    ["passed", "warning", "passed"],
  );
  assert.equal(report.checks[2]!.reportUrl, "https://www.mail-tester.com/acct-tok");
  assert.deepEqual(
    report.advice.map((a) => a.title),
    [
      "Publish a DMARC policy for example.com",
      "Not signed with DKIM",
      "The message content scores well",
      "example.com has an SPF record",
    ],
  );
});

test("a check without an account skips mail-tester, and a refused send is advice", async () => {
  const calls: string[] = [];
  const [unused] = server();
  let report = await new EmailNotifier(
    openRelay(),
    outside(unused, { checkers: canned(calls, [new CheckerFailure("unused")]) }),
  ).checkDeliverability({
    theme: NO_THEME,
    message: MESSAGE,
  });
  assert.equal(report.checks[2]!.outcome, "skipped");
  assert.match(report.checks[2]!.summary, /account name/);
  assert.equal(calls.length, 3);
  assert.equal(unused.dials.length, 0);

  // A server that hangs up refuses the test: mail-tester is not polled and
  // the advice says to fix the server settings first.
  const hangUp = createTestConnect({ serve: (conn) => conn.close() });
  report = await new EmailNotifier(
    openRelay({ mail_tester_account: "acct" }),
    outside(hangUp, { checkers: canned(calls, [new CheckerFailure("unused")]) }),
  ).checkDeliverability({
    theme: NO_THEME,
    message: MESSAGE,
  });
  assert.equal(report.checks[2]!.outcome, "skipped");
  assert.equal(report.advice[0]!.title, "Fix the mail server settings");
  assert.equal(report.advice[0]!.outcome, "failed");
  assert.ok(!calls.some((c) => c.startsWith("mail-tester")));

  // A bad account name never stops sending; only the check reports it.
  report = await new EmailNotifier(
    openRelay({ mail_tester_account: "bad name!" }),
    outside(unused, { checkers: canned(calls, ["{}"]) }),
  ).checkDeliverability({
    theme: NO_THEME,
    message: MESSAGE,
  });
  assert.equal(report.checks[2]!.outcome, "skipped");
  assert.match(report.checks[2]!.summary, /not an account name/);

  // Checker failures become findings, not errors.
  const down: Checkers = {
    spamcheck: () =>
      Promise.reject(new CheckerFailure("spamcheck.postmarkapp.com could not be reached")),
    txt: () => Promise.reject(new CheckerFailure("cloudflare-dns.com could not be reached")),
    mailTester: () => assert.fail("mailTester"),
    pause: async () => undefined,
  };
  report = await new EmailNotifier(
    openRelay(),
    outside(unused, { checkers: down }),
  ).checkDeliverability({ message: MESSAGE, theme: NO_THEME });
  assert.deepEqual(
    report.checks.map((c) => c.outcome),
    ["skipped", "skipped", "skipped"],
  );
  // Anything else is a bug and is not swallowed.
  const broken: Checkers = { ...down, spamcheck: () => Promise.reject(new TypeError("bug")) };
  await assert.rejects(
    new EmailNotifier(openRelay(), outside(unused, { checkers: broken })).checkDeliverability({
      theme: NO_THEME,
      message: MESSAGE,
    }),
    TypeError,
  );

  await assert.rejects(
    new EmailNotifier(new SmtpFailure("invalid_params", "x"), outside(unused)).checkDeliverability({
      theme: NO_THEME,
      message: MESSAGE,
    }),
    SmtpFailure,
  );
});

test("mail-tester out of reach on every poll is reported", async () => {
  const [connect] = server();
  const calls: string[] = [];
  const checkers = canned(calls, [new CheckerFailure("www.mail-tester.com could not be reached")]);
  const report = await new EmailNotifier(
    openRelay({ mail_tester_account: "acct" }),
    outside(connect, { checkers }),
  ).checkDeliverability({ message: MESSAGE, theme: NO_THEME });
  assert.equal(report.checks[2]!.outcome, "skipped");
  assert.match(report.checks[2]!.summary, /could not be reached/);
  assert.equal(calls.filter((c) => c.startsWith("mail-tester")).length, 12);
});

test("the check keeps to its time budget", async () => {
  const [connect, s] = server();
  const calls: string[] = [];
  let now = 0;
  const checkers = canned(calls, ['{"status":false}']);
  // Each DNS lookup costs thirty seconds of the budget.
  const slow: Checkers = {
    ...checkers,
    txt: async (name) => {
      now += 30_000;
      return checkers.txt(name);
    },
  };
  const report = await new EmailNotifier(
    openRelay({ mail_tester_account: "acct" }),
    outside(connect, { checkers: slow, clock: () => now }),
  ).checkDeliverability({
    theme: NO_THEME,
    message: MESSAGE,
  });
  assert.equal(report.checks[2]!.outcome, "skipped");
  assert.match(report.checks[2]!.summary, /took too long/);
  assert.equal(s.commands.length, 0);

  // Polls stop when the next would pass the deadline.
  now = 0;
  const polling: Checkers = {
    ...checkers,
    mailTester: async (id) => {
      now += 20_000;
      return checkers.mailTester(id);
    },
  };
  const waited = await new EmailNotifier(
    openRelay({ mail_tester_account: "acct" }),
    outside(connect, { checkers: polling, clock: () => now }),
  ).checkDeliverability({
    theme: NO_THEME,
    message: MESSAGE,
  });
  assert.ok(calls.filter((c) => c.startsWith("mail-tester")).length < 12);
  assert.match(waited.checks[2]!.summary, /had not reached mail-tester\.com in time/);
});
