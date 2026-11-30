/**
 * The bucket's notification queue, consumed over the Cloudflare Queues
 * HTTP pull API, as the SDK's `NotificationQueue`.
 *
 * `pull` leases messages for the feed's lease time; `ack` acknowledges
 * handled ones and hands the rest back with no delay. Only this destination
 * may consume the queue: a message another consumer acknowledges is a
 * change the feed never sees.
 */

import {
  PluginError,
  QUEUE_LEASE_MS,
  type NotificationQueue,
  type Received,
} from "@bookclerk/plugin-sdk/workerd";

import { readReply } from "@bookclerk/bucket-store/body";
import { MAX_PULL_REPLY_BYTES, PullReplyError, parsePullReply } from "./r2-events.ts";
import type { Fetcher } from "@bookclerk/bucket-store/store";

/** The Cloudflare API base. */
export const API_BASE = "https://api.cloudflare.com/client/v4";
/** Most messages asked for per pull. */
const PULL_BATCH = 10;
/** How long a call may wait for its reply. */
const DEADLINE_MS = 60_000;

/** How to reach one queue. */
export interface QueueSettings {
  /** The account id. */
  account: string;
  /** The queue id. */
  queue: string;
  /** A Cloudflare API token with Queues Read and Write. */
  token: string;
  /** The API base; {@link API_BASE} when absent. */
  apiBase?: string;
}

/**
 * Whether `value` is a 32-hex-digit Cloudflare id (either case).
 *
 * @param value - The text.
 * @returns `true` when it is one.
 */
export function isHexId(value: string): boolean {
  return /^[0-9a-fA-F]{32}$/.test(value);
}

/**
 * Whether `token` may be sent as a bearer token: printable ASCII, no
 * spaces.
 *
 * @param token - The token.
 * @returns `true` when it may.
 */
export function isApiToken(token: string): boolean {
  return /^[\x21-\x7e]{1,1024}$/.test(token);
}

/** The bucket's queue; see the module docs. */
export class CloudflareQueue implements NotificationQueue {
  /** `…/accounts/<account>/queues/<queue>/messages`. */
  readonly #messagesUrl: string;
  /** The API token. */
  readonly #token: string;
  /** Sends requests. */
  readonly #fetch: Fetcher;

  /**
   * A queue client. Nothing is sent until the first call.
   *
   * @param settings - Account, queue and token.
   * @param fetcher - How requests are sent.
   * @throws {PluginError} `invalid_params` for a malformed id or token.
   */
  constructor(settings: QueueSettings, fetcher: Fetcher) {
    if (!isHexId(settings.account) || !isHexId(settings.queue)) {
      throw PluginError.fromWire("invalid_params", "the account and queue ids are 32 hex digits");
    }
    if (!isApiToken(settings.token)) {
      throw PluginError.fromWire("invalid_params", "the queue API token is not valid");
    }
    const base = (settings.apiBase ?? API_BASE).replace(/\/+$/, "");
    this.#messagesUrl = `${base}/accounts/${settings.account.toLowerCase()}/queues/${settings.queue.toLowerCase()}/messages`;
    this.#token = settings.token;
    this.#fetch = fetcher;
  }

  /**
   * Posts one call and reads its reply.
   *
   * @param action - `pull` or `ack`.
   * @param body - The JSON body.
   * @returns The messages the reply lists.
   */
  async #post(action: "pull" | "ack", body: unknown): Promise<ReturnType<typeof parsePullReply>> {
    const abort = new AbortController();
    const timer = setTimeout(() => {
      abort.abort();
    }, DEADLINE_MS);
    let reply: Response;
    try {
      reply = await this.#fetch(`${this.#messagesUrl}/${action}`, {
        method: "POST",
        headers: { authorization: `Bearer ${this.#token}`, "content-type": "application/json" },
        body: JSON.stringify(body),
        signal: abort.signal,
        redirect: "manual",
      });
    } catch (err) {
      throw PluginError.fromWire(
        "unavailable",
        `notification queue ${action}: ${abort.signal.aborted ? "no reply before the deadline" : String(err)}`,
      );
    } finally {
      clearTimeout(timer);
    }
    const bytes = await readReply(reply, MAX_PULL_REPLY_BYTES);
    let detail = "";
    try {
      const messages = parsePullReply(bytes);
      if (reply.ok) return messages;
    } catch (err) {
      if (!(err instanceof PullReplyError)) throw err;
      detail = err.message;
      if (reply.ok) {
        throw PluginError.fromWire("internal", `notification queue ${action}: ${detail}`);
      }
    }
    const code = reply.status === 401 || reply.status === 403 ? "forbidden" : "unavailable";
    throw PluginError.fromWire(
      code,
      `notification queue ${action}: HTTP ${reply.status}${detail === "" ? "" : ` ${detail}`}`,
    );
  }

  /**
   * Leases up to `max` messages.
   *
   * @param max - Most messages.
   * @returns The messages; Queues reports no drops, so `missed` is false.
   */
  async receive(max: number): Promise<Received> {
    const messages = await this.#post("pull", {
      batch_size: Math.min(Math.max(max, 1), PULL_BATCH),
      visibility_timeout_ms: QUEUE_LEASE_MS,
    });
    return {
      messages: messages.map((message) => ({ body: message.body, receipt: message.leaseId })),
      missed: false,
    };
  }

  /**
   * Acknowledges handled messages.
   *
   * @param receipts - Their leases.
   * @returns Resolves once acknowledged.
   */
  async delete(receipts: string[]): Promise<void> {
    if (receipts.length === 0) return;
    await this.#post("ack", { acks: receipts.map((lease_id) => ({ lease_id })), retries: [] });
  }

  /**
   * Hands messages back for the next pull.
   *
   * @param receipts - Their leases.
   * @returns Resolves once handed back.
   */
  async release(receipts: string[]): Promise<void> {
    if (receipts.length === 0) return;
    await this.#post("ack", {
      acks: [],
      retries: receipts.map((lease_id) => ({ lease_id, delay_seconds: 0 })),
    });
  }
}
