/**
 * The instance's settings and the notifier's behaviour: one SMTP
 * submission per message, the operator's deliverability check and address
 * validation. Everything outside (sockets, checkers, the renderer, clocks
 * and random values) is passed in, so the tests drive the same code the
 * guest runs; `index.ts` adapts it to the SDK's entrypoint.
 *
 * @module
 */

import type {
  HealthOk,
  MessageTheme,
  NetworkGrant,
  NotificationMessage,
  NotifyDeliverabilityAdvice,
  NotifyDeliverabilityCheck,
  NotifyDeliverabilityParams,
  NotifyDeliverabilityReport,
  NotifyRecipientResult,
  NotifySendParams,
  NotifySendResult,
  NotifyValidateParams,
  NotifyValidated,
  TcpConnect,
} from "@bookclerk/plugin-sdk/workerd";
import { messageId, rfc5322Date, trimWhiteSpace } from "@bookclerk/email/mime";
import { CheckerFailure, type Checkers } from "./checkers.ts";
import { SESSION_TIMEOUT_MS, converse } from "./client.ts";
import { type BrandedRenderer, compose } from "./compose.ts";
import {
  MAIL_TESTER,
  MAIL_TESTER_DOMAIN,
  MAIL_TESTER_URL,
  type Answer,
  type MailTesterAnswer,
  dnsFindings,
  fail,
  mailTesterFindings,
  mergeAdvice,
  ok,
  parseDohTxt,
  parseMailTester,
  parseSpamcheck,
  postmarkFindings,
} from "./deliverability.ts";
import {
  type Credentials,
  type HostPort,
  type RecipientResult,
  type Security,
  Session,
  SmtpFailure,
  asciiLower,
  invalid,
  parseAddress,
  parseEmail,
  parseRecipients,
  parseSecurity,
  splitHostPort,
} from "./smtp.ts";

/** The key of the setting that names the server. */
export const SERVER_SETTING = "server";

/** Why the settings are unusable when no mail server is set: a fresh install, which `health` reports as healthy but not configured yet. */
export const SERVER_NOT_SET = "the server setting is not set";

/** Longest mail-tester account name accepted. */
const MAX_MAIL_TESTER_ACCOUNT_CHARS = 40;

/** How a mail-tester run says the operator's own server refused the test send. */
const MAIL_SERVER_REFUSED = "the mail server did not accept the test message";

/** Most times mail-tester is asked for a result. */
const MAIL_TESTER_POLLS = 12;

/** Wait before each mail-tester poll, in milliseconds: 12 polls take a minute. */
const MAIL_TESTER_POLL_GAP_MS = 5_000;

/** How long the whole check may run: well inside the ABI's two-minute deadline. */
const CHECK_BUDGET_MS = 100_000;

/** Longest one checker request takes; a poll starts only when this much budget is left after its pause. */
const POLL_ROOM_MS = 20_000;

/** Budget mail-tester needs to be started: the test send's SMTP steps and one poll. */
const MAIL_TESTER_ROOM_MS = 45_000;

/** The instance's settings, checked. */
export interface Settings {
  /** Where the server is, as the host approved it. */
  readonly server: HostPort;
  /** How the connection is protected. */
  readonly security: Security;
  /** Sign-in, when a user name is set. */
  readonly credentials: Credentials | undefined;
  /** Sender address. */
  readonly from: string;
  /** Envelope sender, where bounces and delivery notices go; {@link from} unless set. */
  readonly bounceTo: string;
  /** Ask the server for delivery notices, when it offers them. */
  readonly deliveryNotices: boolean;
  /** Sender display name. */
  readonly fromName: string;
  /** The `to` setting, unparsed; empty when only patrons' addresses are used. */
  readonly to: string;
  /**
   * The operator's mail-tester.com account name, checked; `ok(undefined)`
   * skips that checker. A bad value is kept as its reason, which only the
   * deliverability check reports, so a typo never stops sending.
   */
  readonly mailTesterAccount: Answer<string | undefined>;
}

/**
 * Reads the `mail_tester_account` setting: empty is none; otherwise ASCII
 * letters, digits, `.`, `_` and `-`, at most 40.
 *
 * @param value - The setting.
 * @returns The account, none, or why the value is refused.
 */
function mailTesterAccount(value: string): Answer<string | undefined> {
  const v = trimWhiteSpace(value);
  if (v === "") return ok(undefined);
  if (v.length > MAX_MAIL_TESTER_ACCOUNT_CHARS || !/^[A-Za-z0-9._-]+$/.test(v)) {
    return fail(
      "the mail_tester_account setting is not an account name (letters, digits, '.', '_' and '-', at most 40)",
    );
  }
  return ok(v);
}

/**
 * A string setting, or empty.
 *
 * @param doc - The decoded `CONFIG` or `SECRETS` document.
 * @param key - The setting.
 * @returns The value when it is a string, else `""`.
 */
function stringSetting(doc: Readonly<Record<string, unknown>> | undefined, key: string): string {
  const value = doc?.[key];
  return typeof value === "string" ? value : "";
}

/**
 * Reads and checks the settings.
 *
 * @param config - The decoded `CONFIG` document.
 * @param secrets - The decoded `SECRETS` document.
 * @param network - The network grant in effect.
 * @returns The settings.
 * @throws {SmtpFailure} `invalid_params` when a setting is missing or
 *   malformed; `network_not_granted` while the server's destination awaits
 *   approval.
 */
export function readSettings(
  config: Readonly<Record<string, unknown>> | undefined,
  secrets: Readonly<Record<string, unknown>> | undefined,
  network: NetworkGrant | undefined,
): Settings {
  const grant = network?.settings.find((setting) => setting.key === SERVER_SETTING);
  if (grant === undefined || grant.state === "unset") throw invalid(SERVER_NOT_SET);
  if (grant.state === "invalid") throw invalid("the server setting names no usable host and port");
  if (grant.state === "pending") {
    throw new SmtpFailure(
      "network_not_granted",
      "the server's destination awaits approval in the plugin's network settings",
    );
  }
  const securityValue = stringSetting(config, "security");
  const security = securityValue === "" ? "starttls" : parseSecurity(securityValue);
  const username = trimWhiteSpace(stringSetting(config, "username"));
  const credentials =
    username === "" ? undefined : { username, password: stringSetting(secrets, "password") };
  if (credentials !== undefined && security === "none")
    throw invalid("a user name and password need security starttls or tls");
  const from = parseEmail(stringSetting(config, "from_address"), "the from_address setting");
  const bounceTo = trimWhiteSpace(stringSetting(config, "bounce_address"));
  return {
    server: splitHostPort(grant.destination ?? ""),
    security,
    credentials,
    from,
    bounceTo: bounceTo === "" ? from : parseEmail(bounceTo, "the bounce_address setting"),
    deliveryNotices: config?.["delivery_notices"] === true,
    fromName: stringSetting(config, "from_name"),
    to: stringSetting(config, "to"),
    mailTesterAccount: mailTesterAccount(stringSetting(config, "mail_tester_account")),
  };
}

/** What the notifier reaches the outside through; fixed in tests. */
export interface Outside {
  /** Opens sockets to the mail server. */
  readonly connect: TcpConnect;
  /** The deliverability checkers. */
  readonly checkers: Checkers;
  /** Renders the branded HTML. */
  readonly render: BrandedRenderer;
  /** A fresh mail-tester token per check. */
  readonly token: () => string;
  /** A fresh MIME boundary per message. */
  readonly boundary: () => string;
  /** The current time, Unix seconds. */
  readonly now: () => number;
  /** A monotonic clock, milliseconds, for the check's deadline. */
  readonly clock: () => number;
  /** How long one submission may take, in milliseconds. */
  readonly sessionTimeoutMs?: number;
}

/**
 * Twelve lowercase hex digits from the platform's random source.
 *
 * @returns The token.
 */
export function randomToken(): string {
  return crypto.randomUUID().replace(/-/g, "").slice(0, 12);
}

/**
 * A MIME boundary that cannot appear in quoted-printable or base64 text.
 *
 * @returns The boundary.
 */
export function randomBoundary(): string {
  return `=_bookclerk_${crypto.randomUUID().replace(/-/g, "")}`;
}

/**
 * A recipient's key in the delivery log: a digest of the address, scoped to
 * its destination, so the log can tell recipients apart without holding
 * their addresses.
 *
 * @param destinationId - Host id of the destination.
 * @param email - The checked address.
 * @returns 32 lowercase hex digits.
 */
export async function recipientKey(destinationId: string, email: string): Promise<string> {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(`${destinationId}\0${email}`),
  );
  return Array.from(new Uint8Array(digest).slice(0, 16), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

/**
 * An address an Administrator can recognise without the log holding it:
 * the first character of the local part and the domain.
 *
 * @param email - The checked address.
 * @returns The masked address (`a***@example.com`).
 */
export function maskEmail(email: string): string {
  return `${email.slice(0, 1)}***${email.slice(email.lastIndexOf("@"))}`;
}

/**
 * How far a message with one recipient got.
 *
 * @param result - The session's result for that recipient; a refusal was
 *   thrown instead.
 * @returns `ambiguous` when the server's answer never came, else `accepted`.
 */
function wholeState(result: RecipientResult | undefined): "accepted" | "ambiguous" {
  return result?.state === "ambiguous" ? "ambiguous" : "accepted";
}

/** The notifier: settings (or why they are unusable) plus what it reaches out with. */
export class EmailNotifier {
  /** The settings, or why they are unusable (reported by `health` and every send). */
  readonly #settings: Settings | SmtpFailure;
  /** What the notifier reaches the outside through. */
  readonly #outside: Outside;

  /**
   * Builds the notifier.
   *
   * @param settings - {@link readSettings}'s answer, or the failure it threw.
   * @param outside - Sockets, checkers, renderer, clocks and random values.
   */
  constructor(settings: Settings | SmtpFailure, outside: Outside) {
    this.#settings = settings;
    this.#outside = outside;
  }

  /**
   * The settings, or why they are unusable.
   *
   * @returns The settings.
   * @throws {SmtpFailure} The reason the settings were refused.
   */
  #checked(): Settings {
    if (this.#settings instanceof SmtpFailure) throw this.#settings;
    return this.#settings;
  }

  /**
   * The whole email for `recipients`.
   *
   * @param settings - The checked settings.
   * @param message - The rendered message.
   * @param recipients - Checked addresses.
   * @param destinationId - Host id of the destination.
   * @param theme - The library's look.
   * @returns The message.
   */
  #compose(
    settings: Settings,
    message: NotificationMessage,
    recipients: readonly string[],
    destinationId: string,
    theme: MessageTheme | undefined,
  ): Promise<string> {
    return compose(
      message,
      {
        from: settings.from,
        fromName: settings.fromName,
        to: recipients,
        destinationId,
        date: rfc5322Date(this.#outside.now()),
        boundary: this.#outside.boundary(),
        theme,
      },
      this.#outside.render,
    );
  }

  /**
   * Composes `message` for `recipients` and submits it to the server.
   *
   * @param settings - The checked settings.
   * @param message - The rendered message.
   * @param recipients - Checked addresses.
   * @param destinationId - Host id of the destination, for the `Message-ID`.
   * @param theme - The library's look.
   * @param perRecipient - Whether a refused recipient is a result even when
   *   it is the only one, rather than a failure.
   * @returns What each recipient's copy came to.
   * @throws {SmtpFailure} What the session or the connection reported.
   */
  async #submit(
    settings: Settings,
    message: NotificationMessage,
    recipients: string[],
    destinationId: string,
    theme: MessageTheme | undefined,
    perRecipient = false,
  ): Promise<readonly RecipientResult[]> {
    // Composing counts too: the host's own limit runs from the call.
    const started = performance.now();
    const composed = await this.#compose(settings, message, recipients, destinationId, theme);
    const at = settings.from.lastIndexOf("@");
    const session = new Session({
      security: settings.security,
      heloName: at < 0 ? "localhost" : settings.from.slice(at + 1),
      credentials: settings.credentials,
      from: settings.bounceTo,
      recipients,
      message: composed,
      perRecipient,
      // A server may return more than the headers it was asked for, so a
      // message that carries a sign-in link never asks for a notice.
      ...(settings.deliveryNotices && !message.sensitive
        ? { noticesFor: messageId(message.notificationId, destinationId, settings.from) }
        : {}),
    });
    await converse(
      this.#outside.connect,
      settings.server,
      settings.security,
      session,
      (this.#outside.sessionTimeoutMs ?? SESSION_TIMEOUT_MS) - (performance.now() - started),
    );
    return session.results();
  }

  /**
   * Checks the settings without connecting, so a probe never signs in.
   *
   * @returns Ready, not configured yet, or why not.
   */
  health(): HealthOk {
    try {
      const settings = this.#checked();
      if (trimWhiteSpace(settings.to) !== "") parseRecipients(settings.to);
      return { ok: true, detail: "" };
    } catch (err) {
      if (!(err instanceof SmtpFailure)) throw err;
      if (err.message === SERVER_NOT_SET) return { ok: true, detail: "no mail server set yet" };
      return { ok: false, detail: err.message };
    }
  }

  /**
   * Sends one message to one destination.
   *
   * `accepted` means the operator's mail server took the message, never that
   * it arrived: SMTP submission does not say. A channel with several
   * addresses is answered address by address, and a later attempt goes only
   * to the ones the host asks for.
   *
   * @param params - The rendered message and its destination.
   * @returns The message's `Message-ID` and how far it got. There is no
   *   provider id: SMTP gives none the host can use.
   * @throws {SmtpFailure} When the whole message was refused or put off.
   */
  async send(params: NotifySendParams): Promise<NotifySendResult> {
    const settings = this.#checked();
    const { destinationId, kind, addressJson } = params.destination;
    const { theme } = params;
    const id = messageId(params.message.notificationId, destinationId, settings.from);
    if (kind === "personal") {
      const { email } = parseAddress(addressJson);
      const [result] = await this.#submit(settings, params.message, [email], destinationId, theme);
      return { messageId: id, state: wholeState(result) };
    }
    const listed = parseRecipients(settings.to);
    const wanted = params.recipients;
    if (listed.length === 1 && wanted.length === 0) {
      const [result] = await this.#submit(settings, params.message, listed, destinationId, theme);
      return { messageId: id, state: wholeState(result) };
    }
    const keys = new Map<string, string>();
    for (const email of listed) keys.set(await recipientKey(destinationId, email), email);
    const asked = wanted.length === 0 ? [...keys.keys()] : wanted;
    const recipients: NotifyRecipientResult[] = [];
    const emails: string[] = [];
    for (const key of asked) {
      const email = keys.get(key);
      if (email !== undefined) emails.push(email);
      // Taken out of the `to` setting since the last attempt.
      else
        recipients.push({
          recipient: key,
          label: "An address no longer in the list",
          state: "rejected",
          code: "removed",
        });
    }
    if (emails.length > 0) {
      const results = await this.#submit(
        settings,
        params.message,
        emails,
        destinationId,
        theme,
        true,
      );
      for (const { email, state, code } of results) {
        recipients.push({
          recipient: await recipientKey(destinationId, email),
          label: maskEmail(email),
          state,
          ...(code === undefined ? {} : { code }),
        });
      }
    }
    return { messageId: id, recipients };
  }

  /**
   * Checks a patron's address without connecting.
   *
   * @param params - The address document as entered.
   * @returns The normalised document, labelled with the address.
   */
  validateDestination(params: NotifyValidateParams): NotifyValidated {
    const address = parseAddress(params.addressJson);
    return { addressJson: address.addressJson, label: address.email };
  }

  /**
   * Sends a test to mail-tester and polls for its result.
   *
   * @param settings - The checked settings.
   * @param message - The host's sample.
   * @param theme - The library's look.
   * @param account - The operator's mail-tester account.
   * @param deadline - When the whole check must be done (clock milliseconds).
   * @returns The result page and the last answer, or why it could not run. A
   *   poll that fails to reach mail-tester is tried again on the next one; the
   *   failure is the answer only when no poll got through.
   */
  async #mailTesterRun(
    settings: Settings,
    message: NotificationMessage,
    theme: MessageTheme | undefined,
    account: string,
    deadline: number,
  ): Promise<[string, Answer<MailTesterAnswer | undefined>]> {
    const { checkers, clock } = this.#outside;
    const id = `${account}-${this.#outside.token()}`;
    const report = `${MAIL_TESTER_URL}/${id}`;
    let address: string;
    try {
      address = parseEmail(`${id}@${MAIL_TESTER_DOMAIN}`, "the test address");
    } catch {
      return [report, fail("the account name makes no valid address")];
    }
    try {
      await this.#submit(settings, message, [address], "deliverability", theme);
    } catch (err) {
      if (!(err instanceof SmtpFailure)) throw err;
      return [report, fail(`${MAIL_SERVER_REFUSED} (${err.message})`)];
    }
    let answered = false;
    let unreachable: string | undefined;
    let last: Answer<MailTesterAnswer | undefined> = ok({ kind: "waiting" });
    for (let poll = 0; poll < MAIL_TESTER_POLLS; poll += 1) {
      if (clock() + MAIL_TESTER_POLL_GAP_MS + POLL_ROOM_MS > deadline) break;
      await checkers.pause(MAIL_TESTER_POLL_GAP_MS);
      let body: string;
      try {
        body = await checkers.mailTester(id);
      } catch (err) {
        unreachable = reason(err);
        continue;
      }
      answered = true;
      last = parseMailTester(body);
      if (!(last.ok && last.value?.kind === "waiting")) break;
    }
    if (!answered && unreachable !== undefined) last = fail(unreachable);
    return [report, last];
  }

  /**
   * Runs Postmark's spam check on the composed sample, reads the From
   * domain's SPF and DMARC records, and, when an account is set, sends the
   * sample through the server to mail-tester and reads its result.
   *
   * @param params - The host's sample message.
   * @returns The checks and merged advice.
   */
  async checkDeliverability(
    params: NotifyDeliverabilityParams,
  ): Promise<NotifyDeliverabilityReport> {
    const settings = this.#checked();
    const { checkers, clock } = this.#outside;
    const deadline = clock() + CHECK_BUDGET_MS;
    const checks: NotifyDeliverabilityCheck[] = [];
    const advice: NotifyDeliverabilityAdvice[] = [];

    const sample = await this.#compose(
      settings,
      params.message,
      [settings.from],
      "deliverability",
      params.theme,
    );
    const spam = await answer(checkers.spamcheck(sample), parseSpamcheck);
    const [postmark, postmarkAdvice] = postmarkFindings(spam);
    checks.push(postmark);
    advice.push(...postmarkAdvice);

    const at = settings.from.lastIndexOf("@");
    const domain = asciiLower(at < 0 ? "" : settings.from.slice(at + 1));
    const spf = await answer(checkers.txt(domain), parseDohTxt);
    const dmarc = await answer(checkers.txt(`_dmarc.${domain}`), parseDohTxt);
    const [dns, dnsAdvice] = dnsFindings(domain, spf, dmarc);
    checks.push(dns);
    advice.push(...dnsAdvice);

    let report = "";
    let tester: Answer<MailTesterAnswer | undefined>;
    const account = settings.mailTesterAccount;
    if (!account.ok) tester = fail(account.why);
    else if (account.value === undefined) tester = ok(undefined);
    else if (clock() + MAIL_TESTER_ROOM_MS > deadline)
      tester = fail("the other checks took too long; run the check again");
    else
      [report, tester] = await this.#mailTesterRun(
        settings,
        params.message,
        params.theme,
        account.value,
        deadline,
      );
    if (!tester.ok && tester.why.startsWith(MAIL_SERVER_REFUSED)) {
      const refusal = tester.why.slice(MAIL_SERVER_REFUSED.length);
      advice.push({
        outcome: "failed",
        title: "Fix the mail server settings",
        detail: `Your mail server did not accept the test message for mail-tester${refusal}. Check the server, connection security, user name, password and From address.`,
        sources: [MAIL_TESTER],
      });
    }
    const [testerCheck, testerAdvice] = mailTesterFindings(tester, report);
    checks.push(testerCheck);
    advice.push(...testerAdvice);
    return { checks, advice: mergeAdvice(advice) };
  }
}

/**
 * A checker failure's reason.
 *
 * @param err - What the checker threw.
 * @returns Its message when it is a {@link CheckerFailure}.
 * @throws When it is anything else.
 */
function reason(err: unknown): string {
  if (err instanceof CheckerFailure) return err.message;
  throw err;
}

/**
 * Waits for a checker and parses its body.
 *
 * @param pending - The checker call.
 * @param parse - The parser.
 * @returns The parsed answer, or the checker's failure.
 */
async function answer<T>(
  pending: Promise<string>,
  parse: (body: string) => Answer<T>,
): Promise<Answer<T>> {
  let body: string;
  try {
    body = await pending;
  } catch (err) {
    return fail(reason(err));
  }
  return parse(body);
}
