/**
 * What the library knows about a message it sent, in the page's words.
 *
 * A mail server or chat service that takes a message has not said that it
 * arrived. So nothing here says "arrived" unless the service reported it:
 * a notifier that hears nothing back can only ever show "Handed over".
 */

/** What sending a message came to, as the delivery log stores it. */
export type DeliveryState =
  "pending" | "accepted" | "delivered" | "ambiguous" | "failed" | "dropped";

/** What a service said about a message after it took it. */
export type DeliveryReportKind = "delivered" | "delayed" | "bounced" | "complaint";

/** A service's later report about a message. */
export interface DeliveryReportView {
  /** What it said. */
  kind: DeliveryReportKind;
  /** Its short machine code, when it gave one. */
  code: string | null;
  /** When it happened (RFC 3339). */
  at: string;
}

/** What became of one recipient of a message to several. */
export interface DeliveryRecipientView {
  /** Masked name of the recipient. */
  label: string;
  /** `deferred` is tried again; `rejected` is not. */
  state: "accepted" | "delivered" | "ambiguous" | "deferred" | "rejected";
  /** The service's short machine code, when it gave one. */
  code: string | null;
  /** What the service said later. */
  report: DeliveryReportView | null;
}

/** The part of a log row that says how the message fared. */
export interface DeliveryOutcomeView {
  /** What sending it came to. */
  state: DeliveryState;
  /** Send attempts made. */
  attempts: number;
  /** Why the last attempt failed, or why it was dropped. */
  reason: string | null;
  /** What the service said later. */
  report: DeliveryReportView | null;
}

/** One message a notifier sent, from `GET /api/notifications/deliveries`. */
export interface DeliveryView extends DeliveryOutcomeView {
  /** Delivery id. */
  id: string;
  /** The notification's title. */
  title: string;
  /** Each recipient, for a destination that sends to several. */
  recipients: DeliveryRecipientView[];
  /** When it was made (RFC 3339). */
  created_at: string;
}

/** One account mail, from `GET /api/notifications/account-mail/messages`. */
export interface AccountMailView extends DeliveryOutcomeView {
  /** Message id. */
  mail_id: string;
  /** What it says, such as `invite`. */
  kind: string;
  /** Who it is for, when they still have a name to show. */
  user_name: string | null;
  /** When it was queued (RFC 3339). */
  created_at: string;
}

/** An outcome in words. */
export interface OutcomeWords {
  /** The outcome in a word or two. */
  label: string;
  /** One sentence more, when there is more to say. */
  detail: string | null;
  /** `bad` when someone has to act for the message to get through. */
  tone: "good" | "plain" | "bad";
}

/**
 * Appends a service's machine code to a sentence.
 *
 * @param sentence - The sentence.
 * @param code - The code, when the service gave one.
 * @returns The sentence, with the code in brackets.
 */
function withCode(sentence: string, code: string | null): string {
  return code ? `${sentence} (${code})` : sentence;
}

/**
 * The words of a service's report.
 *
 * @param report - The report.
 * @returns The outcome in words.
 */
function reportWords(report: DeliveryReportView): OutcomeWords {
  switch (report.kind) {
    case "delivered":
      return { label: "Delivered", detail: null, tone: "good" };
    case "delayed":
      return {
        label: "Delayed",
        detail: withCode("The service is still trying", report.code),
        tone: "plain",
      };
    case "bounced":
      return {
        label: "Returned",
        detail: withCode("The address does not take mail", report.code),
        tone: "bad",
      };
    case "complaint":
      return { label: "Marked as spam", detail: null, tone: "bad" };
  }
}

/**
 * Says how a message fared: what the service reported last, or else what
 * sending it came to. A message still to be sent, whole or to some of its
 * recipients, says so whatever was reported about an earlier attempt.
 *
 * @param message - The log row.
 * @returns The outcome in words.
 */
export function outcomeWords(message: DeliveryOutcomeView): OutcomeWords {
  if (message.report && message.state !== "pending") return reportWords(message.report);
  switch (message.state) {
    case "pending":
      return message.attempts > 0
        ? { label: "Trying again", detail: message.reason, tone: "plain" }
        : { label: "Waiting to be sent", detail: null, tone: "plain" };
    case "accepted":
      return { label: "Handed over", detail: message.reason, tone: "plain" };
    case "delivered":
      return { label: "Delivered", detail: null, tone: "good" };
    case "ambiguous":
      return {
        label: "Not certain",
        detail: "The connection ended before the service answered, so it may have been sent",
        tone: "plain",
      };
    case "failed":
      return { label: "Not sent", detail: message.reason, tone: "bad" };
    case "dropped":
      return { label: "Not sent", detail: message.reason, tone: "plain" };
  }
}

/**
 * Says how one recipient fared.
 *
 * @param recipient - The recipient's row.
 * @returns The outcome in words.
 */
export function recipientWords(recipient: DeliveryRecipientView): OutcomeWords {
  if (recipient.report) return reportWords(recipient.report);
  switch (recipient.state) {
    case "accepted":
      return { label: "Handed over", detail: null, tone: "plain" };
    case "delivered":
      return { label: "Delivered", detail: null, tone: "good" };
    case "ambiguous":
      return { label: "Not certain", detail: null, tone: "plain" };
    case "deferred":
      return { label: withCode("Put off", recipient.code), detail: null, tone: "plain" };
    case "rejected":
      return { label: withCode("Refused", recipient.code), detail: null, tone: "bad" };
  }
}

/** What each account mail says, as a short name. */
const ACCOUNT_MAIL_NAMES: Record<string, string> = {
  test: "Test",
  invite: "Invitation",
  verify_email: "Email check",
  password_reset: "Password reset",
  password_changed: "Password changed",
  recovery_started: "Recovery started",
  recovery_completed: "Recovery completed",
  recovery_alert: "Recovery alert",
};

/**
 * Names an account mail.
 *
 * @param kind - Its kind on the wire.
 * @returns A short name; the kind itself when this page does not know it.
 */
export function accountMailName(kind: string): string {
  return ACCOUNT_MAIL_NAMES[kind] ?? kind;
}

/**
 * Explains, to whoever can correct it, that mail to an address fails.
 *
 * @param problem - `email_problem` of a user.
 * @returns The sentence, or `null` when nothing is known to be wrong.
 */
export function emailProblemWords(problem: string | null | undefined): string | null {
  switch (problem) {
    case "bounced":
      return "The last mail to this address was returned. Check it for a typing mistake, or use another address.";
    case "complaint":
      return "The last mail to this address was marked as spam, so the mail service may hold back the next one.";
    default:
      return null;
  }
}
