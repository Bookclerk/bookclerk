/**
 * The bucket's notification queue on Amazon SQS, as the SDK's
 * `NotificationQueue`, over the SQS JSON protocol signed with SigV4.
 *
 * `receive` leases messages for the feed's lease time (their visibility
 * timeout); `delete` removes handled ones; `release` makes the rest visible
 * again at once. Only this destination may read the queue: a message
 * another reader deletes is a change the feed never sees.
 */

import {
  PluginError,
  QUEUE_LEASE_MS,
  type NotificationQueue,
  type Received,
} from "@bookclerk/plugin-sdk/workerd";

import { readReply } from "@bookclerk/bucket-store/body";
import { sha256Hex } from "@bookclerk/bucket-store/hash";
import {
  MAX_RECEIVE_MESSAGES,
  MAX_RECEIVE_REPLY_BYTES,
  parseReceiveReply,
  sqsErrorText,
} from "./s3-events.ts";
import { signRequest, type S3Credentials } from "@bookclerk/bucket-store/sigv4";
import type { Fetcher } from "@bookclerk/bucket-store/store";

/** How long a call may wait for its reply. */
const DEADLINE_MS = 60_000;
/** Seconds a receive waits for a message when the queue is empty. */
const RECEIVE_WAIT_SECONDS = 1;
/** Most entries in one batch call (the SQS maximum). */
const BATCH = 10;

/** An Amazon SQS queue URL, checked at the boundary. */
export interface QueueUrl {
  /** The URL as given. */
  url: string;
  /** The origin requests go to. */
  origin: string;
  /** The AWS region in its host name. */
  region: string;
}

/**
 * The region in an SQS host name, or `null` when the host is not SQS.
 *
 * @param host - The host name.
 * @returns The region.
 */
function queueRegion(host: string): string | null {
  let region: string | null = null;
  if (host.startsWith("sqs.")) {
    const rest = host.slice(4);
    if (rest.endsWith(".amazonaws.com")) region = rest.slice(0, -".amazonaws.com".length);
    else if (rest.endsWith(".amazonaws.com.cn"))
      region = rest.slice(0, -".amazonaws.com.cn".length);
  }
  if (region === null && host.endsWith(".queue.amazonaws.com")) {
    region = host.slice(0, -".queue.amazonaws.com".length);
  }
  return region !== null && /^[a-z0-9-]+$/.test(region) ? region : null;
}

/**
 * Parses and checks a queue URL.
 *
 * Accepted: `https://sqs.<region>.amazonaws.com/<account>/<name>` (also
 * `.amazonaws.com.cn`) and the legacy
 * `https://<region>.queue.amazonaws.com/<account>/<name>`, where the
 * account is 12 digits and the name 1 to 80 letters, digits, `-` or `_`,
 * counting an optional `.fifo` suffix.
 *
 * @param url - The setting.
 * @returns The queue.
 * @throws {PluginError} `invalid_params` naming what is wrong.
 */
export function parseQueueUrl(url: string): QueueUrl {
  const invalid = (why: string): PluginError =>
    PluginError.fromWire("invalid_params", `notification queue URL ${why}`);
  if (!url.startsWith("https://")) throw invalid("must start with https://");
  const rest = url.slice("https://".length);
  const slash = rest.indexOf("/");
  if (slash < 0) throw invalid("needs an account and a queue name");
  const host = rest.slice(0, slash);
  const path = rest.slice(slash + 1);
  const region = queueRegion(host);
  if (region === null) {
    throw invalid("must be an Amazon SQS queue (https://sqs.<region>.amazonaws.com/...)");
  }
  const split = path.indexOf("/");
  if (split < 0) throw invalid("needs an account and a queue name");
  const account = path.slice(0, split);
  const name = path.slice(split + 1);
  if (!/^[0-9]{12}$/.test(account)) throw invalid("needs a 12-digit account id");
  const base = name.endsWith(".fifo") ? name.slice(0, -5) : name;
  if (base === "" || name.length > 80 || !/^[A-Za-z0-9_-]+$/.test(base)) {
    throw invalid("has an invalid queue name");
  }
  return { url, origin: `https://${host}`, region };
}

/** The bucket's queue; see the module docs. */
export class SqsQueue implements NotificationQueue {
  /** The queue. */
  readonly #queue: QueueUrl;
  /** Where the access key comes from. */
  readonly #credentials: () => Promise<S3Credentials>;
  /** Sends requests. */
  readonly #fetch: Fetcher;
  /** The clock requests are signed with. */
  readonly #now: () => Date;

  /**
   * A queue client. Nothing is sent until the first call.
   *
   * @param queue - The checked queue URL.
   * @param credentials - The access key source.
   * @param fetcher - How requests are sent.
   * @param now - The signing clock; the system clock when absent.
   */
  constructor(
    queue: QueueUrl,
    credentials: () => Promise<S3Credentials>,
    fetcher: Fetcher,
    now?: () => Date,
  ) {
    this.#queue = queue;
    this.#credentials = credentials;
    this.#fetch = fetcher;
    this.#now = now ?? (() => new Date());
  }

  /**
   * Signs and posts one call, and reads its reply.
   *
   * @param action - The SQS action, such as `ReceiveMessage`.
   * @param body - The JSON request.
   * @returns The reply body.
   */
  async #post(action: string, body: unknown): Promise<Uint8Array> {
    const payload = new TextEncoder().encode(JSON.stringify(body));
    const url = new URL(`${this.#queue.origin}/`);
    const headers = await signRequest(
      {
        method: "POST",
        url,
        headers: {
          "content-type": "application/x-amz-json-1.0",
          "x-amz-target": `AmazonSQS.${action}`,
        },
        payloadSha256: await sha256Hex(payload),
        region: this.#queue.region,
        service: "sqs",
        now: this.#now(),
      },
      await this.#credentials(),
    );
    const signal = AbortSignal.timeout(DEADLINE_MS);
    let reply: Response;
    try {
      reply = await this.#fetch(url.toString(), {
        method: "POST",
        headers,
        body: payload,
        signal,
        redirect: "manual",
      });
    } catch (err) {
      throw PluginError.fromWire(
        "unavailable",
        `notification queue ${action}: ${signal.aborted ? "no reply before the deadline" : String(err)}`,
      );
    }
    const bytes = await readReply(reply, MAX_RECEIVE_REPLY_BYTES);
    if (reply.ok) return bytes;
    const detail = sqsErrorText(bytes);
    const code =
      reply.status === 401 || reply.status === 403
        ? "forbidden"
        : reply.status >= 500 || reply.status === 429
          ? "unavailable"
          : "internal";
    throw PluginError.fromWire(
      code,
      `notification queue ${action}: HTTP ${reply.status}${detail === "" ? "" : ` ${detail}`}`,
    );
  }

  /**
   * Leases up to `max` messages.
   *
   * @param max - Most messages.
   * @returns The messages; SQS reports no drops, so `missed` is false.
   */
  async receive(max: number): Promise<Received> {
    const bytes = await this.#post("ReceiveMessage", {
      QueueUrl: this.#queue.url,
      MaxNumberOfMessages: Math.min(Math.max(max, 1), MAX_RECEIVE_MESSAGES),
      VisibilityTimeout: Math.floor(QUEUE_LEASE_MS / 1000),
      WaitTimeSeconds: RECEIVE_WAIT_SECONDS,
    });
    try {
      const messages = parseReceiveReply(bytes);
      return {
        messages: messages.map((message) => ({ body: message.body, receipt: message.receipt })),
        missed: false,
      };
    } catch (err) {
      // The reader fails only with a `ReceiveReplyError` (its fuzz target
      // checks).
      throw PluginError.fromWire(
        "internal",
        `notification queue ReceiveMessage: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  /**
   * Sends one batch action per ten receipts. Entries SQS refuses (an
   * expired receipt) are let go: their messages come back, and the feed's
   * changes are hints, so a repeat is harmless.
   *
   * @param action - `DeleteMessageBatch` or `ChangeMessageVisibilityBatch`.
   * @param receipts - The receipts.
   * @param extra - Fields every entry carries.
   * @returns Resolves once sent.
   */
  async #batch(action: string, receipts: string[], extra: Record<string, unknown>): Promise<void> {
    for (let start = 0; start < receipts.length; start += BATCH) {
      const entries = receipts
        .slice(start, start + BATCH)
        .map((receipt, index) => ({ Id: String(index), ReceiptHandle: receipt, ...extra }));
      await this.#post(action, { QueueUrl: this.#queue.url, Entries: entries });
    }
  }

  /**
   * Deletes handled messages.
   *
   * @param receipts - Their receipt handles.
   * @returns Resolves once sent.
   */
  delete(receipts: string[]): Promise<void> {
    return this.#batch("DeleteMessageBatch", receipts, {});
  }

  /**
   * Makes messages visible again at once.
   *
   * @param receipts - Their receipt handles.
   * @returns Resolves once sent.
   */
  release(receipts: string[]): Promise<void> {
    return this.#batch("ChangeMessageVisibilityBatch", receipts, { VisibilityTimeout: 0 });
  }
}
