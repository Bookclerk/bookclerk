/**
 * Writes one batch over a TCP stream (syslog over TLS, GELF over TCP) with
 * the SDK's `connect()`: open, write every framed message, close.
 *
 * Stream protocols answer nothing, so a batch whose bytes were all written
 * and whose socket closed cleanly counts as taken. A failure to connect is
 * worth a retry unless the host refused the destination, the server's
 * certificate did not verify or the server refused the TLS handshake,
 * which only the operator can fix. A failure
 * part way through is a retry too; the receiver may then see some messages
 * twice.
 *
 * @module
 */

import type { ObservabilityOutcome, TcpConnect, TcpSocket } from "@bookclerk/plugin-sdk/workerd";

import { clip } from "./http.ts";
import { SEND_TIMEOUT_MS } from "./send.ts";

/** Where and how to connect. */
export interface StreamTarget {
  /** Host name or address, without brackets. */
  hostname: string;
  /** TCP port, 1 to 65535. */
  port: number;
  /** Whether to speak TLS from the start (the relay checks the certificate). */
  tls: boolean;
}

/** Why a stream send stopped. */
class StreamFailure extends Error {
  /** The outcome to report. */
  readonly outcome: ObservabilityOutcome;

  /**
   * @param outcome - The outcome to report.
   */
  constructor(outcome: ObservabilityOutcome) {
    super(outcome.kind);
    this.outcome = outcome;
  }
}

/**
 * The outcome for a socket that would not open.
 *
 * @param err - What `connect()` or `opened` threw.
 * @returns `failed` for a destination the host refused, a certificate
 *   that did not verify or a server that refused the handshake; `retry`
 *   for anything else, a handshake cut short included.
 */
export function connectFailure(err: unknown): ObservabilityOutcome {
  const detail = err instanceof Error ? err.message : String(err);
  if (detail.includes("network_not_granted")) {
    return {
      kind: "failed",
      value:
        "the host refused the connection; approve the server's destination in the plugin's network settings",
    };
  }
  // The relay words every TLS failure "the TLS handshake failed: ...";
  // only a certificate that does not verify or a server that refuses the
  // handshake (a fatal alert) needs the operator. A reset or early close
  // during the handshake is transport trouble worth a retry.
  if (/certificate|fatal alert/i.test(detail)) {
    return {
      kind: "failed",
      value: clip(`the TLS connection could not be set up: ${detail}`),
    };
  }
  return { kind: "retry", value: { message: clip(`the server could not be reached: ${detail}`) } };
}

/**
 * Races a step against a timeout.
 *
 * @param limitMs - How long the step may take.
 * @param step - What it is, for the message.
 * @param promise - The step.
 * @returns What the step resolved to.
 * @throws {StreamFailure} A `retry` when the step took too long.
 */
async function timed<T>(limitMs: number, step: string, promise: Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () =>
        reject(new StreamFailure({ kind: "retry", value: { message: `${step} took too long` } })),
      limitMs,
    );
  });
  try {
    return await Promise.race([promise, timeout]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Opens a socket, writes `payload` and closes it.
 *
 * @param connect - The SDK's `connect()` (a fake in tests).
 * @param target - Where to send.
 * @param payload - Every message of the batch, already framed.
 * @param limitMs - How long each step may take; the send timeout by default.
 * @returns `ok` once every byte was written and the socket closed, else
 *   what the failure means (see the module notes).
 */
export async function sendStream(
  connect: TcpConnect,
  target: StreamTarget,
  payload: Uint8Array,
  limitMs: number = SEND_TIMEOUT_MS,
): Promise<ObservabilityOutcome> {
  let socket: TcpSocket;
  try {
    socket = connect(
      { hostname: target.hostname, port: target.port },
      { secureTransport: target.tls ? "on" : "off", allowHalfOpen: false },
    );
  } catch (err) {
    return connectFailure(err);
  }
  try {
    try {
      await timed(limitMs, "the connection", socket.opened);
    } catch (err) {
      if (err instanceof StreamFailure) throw err;
      throw new StreamFailure(connectFailure(err));
    }
    const writer = socket.writable.getWriter();
    try {
      await timed(limitMs, "the write", writer.write(payload));
      await timed(limitMs, "closing the connection", writer.close());
    } catch (err) {
      if (err instanceof StreamFailure) throw err;
      const detail = err instanceof Error ? err.message : String(err);
      throw new StreamFailure({
        kind: "retry",
        value: { message: clip(`the connection broke while sending: ${detail}`) },
      });
    }
    return { kind: "ok" };
  } catch (err) {
    if (err instanceof StreamFailure) return err.outcome;
    throw err;
  } finally {
    await socket.close().catch(() => undefined);
  }
}

/**
 * Joins byte strings.
 *
 * @param parts - The pieces, in order.
 * @returns One array holding them all.
 */
export function concat(parts: readonly Uint8Array[]): Uint8Array {
  let length = 0;
  for (const part of parts) length += part.length;
  const out = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}
