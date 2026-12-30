/**
 * Email notifier (workerd guest): one SMTP submission per message.
 *
 * Exports the `notifier` entrypoint `plugin.toml` declares. The work is in
 * `notifier.ts`; this module reads the bindings, wires in the SDK's
 * `connect()` (sockets through the host's egress relay, which also runs
 * STARTTLS and implicit TLS), the HTTPS checkers and React Email's edge
 * renderer, and turns typed failures into `PluginError`. Nothing here logs:
 * a message may carry an account-mail link, and settings hold a password.
 *
 * @module
 */

import { renderBranded } from "@bookclerk/email/render";
import {
  BookclerkEntrypoint,
  NotifierEntrypoint,
  PluginError,
  connect,
  type HealthOk,
  type NotifyDeliverabilityParams,
  type NotifyDeliverabilityReport,
  type NotifySendParams,
  type NotifySendResult,
  type NotifyValidateParams,
  type NotifyValidated,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import { HttpCheckers } from "./checkers.ts";
import { EmailNotifier, randomBoundary, randomToken, readSettings } from "./notifier.ts";
import { SmtpFailure } from "./smtp.ts";

/**
 * Runs `call`, turning an `SmtpFailure` into a `PluginError` with its code.
 *
 * @param call - The work.
 * @returns What `call` returns.
 * @throws {PluginError} When `call` fails.
 */
async function guarded<T>(call: () => T | Promise<T>): Promise<T> {
  try {
    return await call();
  } catch (err) {
    if (err instanceof SmtpFailure) throw new PluginError(err.code, err.message);
    throw err;
  }
}

/** `notifier` entrypoint: one SMTP submission per message. */
export class Notifier extends NotifierEntrypoint<Env> {
  /**
   * The notifier for this invocation's bindings.
   *
   * @returns The notifier.
   */
  #notifier(): EmailNotifier {
    let settings;
    try {
      settings = readSettings(this.env.CONFIG, this.env.SECRETS, this.env.NETWORK);
    } catch (err) {
      if (!(err instanceof SmtpFailure)) throw err;
      settings = err;
    }
    return new EmailNotifier(settings, {
      connect,
      checkers: new HttpCheckers(),
      render: renderBranded,
      token: randomToken,
      boundary: randomBoundary,
      now: () => Math.floor(Date.now() / 1000),
      clock: () => performance.now(),
    });
  }

  /**
   * Checks the settings without connecting, so a probe never signs in.
   *
   * @returns Ready, not configured yet, or why not.
   */
  override health(): Promise<HealthOk> {
    return guarded(() => this.#notifier().health());
  }

  /**
   * Sends one message to one destination.
   *
   * @param params - The rendered message and its destination.
   * @returns The message's id and how far it got, recipient by recipient for
   *   a channel with several.
   */
  override send(params: NotifySendParams): Promise<NotifySendResult> {
    return guarded(() => this.#notifier().send(params));
  }

  /**
   * Checks a patron's address without connecting.
   *
   * @param params - The address document as entered.
   * @returns The normalised document and its label.
   */
  override validateDestination(params: NotifyValidateParams): Promise<NotifyValidated> {
    return guarded(() => this.#notifier().validateDestination(params));
  }

  /**
   * Runs the operator's deliverability check.
   *
   * @param params - The host's sample message.
   * @returns The checks and merged advice.
   */
  override checkDeliverability(
    params: NotifyDeliverabilityParams,
  ): Promise<NotifyDeliverabilityReport> {
    return guarded(() => this.#notifier().checkDeliverability(params));
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class EmailPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Email (SMTP)" };
  }
}
