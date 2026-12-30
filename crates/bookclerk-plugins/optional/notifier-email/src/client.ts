/**
 * Moves an SMTP {@link Session}'s bytes over a connection.
 *
 * {@link converse} reads replies, feeds them to the session and writes what
 * it answers, upgrading the connection when it asks for TLS. The connection
 * comes from a Workers-style `connect()` (by default the SDK's, whose
 * sockets go through the host's egress relay: it checks the destination
 * against the approved `server` setting and runs TLS with the same
 * certificate roots as HTTPS). Tests pass an in-memory one.
 *
 * @module
 */

import type { TcpConnect, TcpSocket } from "@bookclerk/plugin-sdk/workerd";
import {
  type HostPort,
  type Security,
  type Session,
  SmtpFailure,
  readReply,
  unavailable,
} from "./smtp.ts";

/**
 * How long one submission may take from the first line to the last, in
 * milliseconds. It stays under the 30 seconds the host gives `send`, so a
 * server that takes the whole message and then says nothing is answered as
 * `ambiguous` here, not dropped by the host as a send to try again.
 */
export const SESSION_TIMEOUT_MS = 25_000;

/** Most unread bytes held from the server; a server that sends more without waiting for us is refused. */
export const MAX_BUFFERED_BYTES = 64 * 1024;

/** ASCII encoder for commands. */
const ASCII = new TextEncoder();

/**
 * Waits for `promise`, at most `limitMs`.
 *
 * @param limitMs - The longest wait.
 * @param step - What it is, for the error.
 * @param promise - The step.
 * @returns What the step resolves to.
 * @throws {SmtpFailure} `unavailable` when the server takes too long.
 */
async function timed<T>(limitMs: number, step: string, promise: Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(unavailable(`the server did not answer ${step} in time`)),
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
 * Maps a failure to open the socket: one the network grant does not cover
 * is `network_not_granted`, anything else `unavailable`.
 *
 * @param err - What `connect()` or the first read threw.
 * @returns The failure.
 */
export function refused(err: unknown): SmtpFailure {
  const detail = err instanceof Error ? err.message : String(err);
  if (detail.includes("network_not_granted")) {
    return new SmtpFailure(
      "network_not_granted",
      "the host refused the connection to the server; approve its destination in the plugin's network settings",
    );
  }
  if (/TLS handshake|certificate|tls/i.test(detail)) return tlsFailed();
  return unavailable("the server could not be reached");
}

/**
 * The failure for a TLS handshake that did not verify.
 *
 * @returns The failure.
 */
function tlsFailed(): SmtpFailure {
  return unavailable(
    "the TLS handshake failed (the server's certificate must be valid for its name)",
  );
}

/** One side of an open socket. */
interface Link {
  /** The socket. */
  socket: TcpSocket;
  /** Its reader. */
  reader: ReadableStreamDefaultReader<Uint8Array>;
  /** Its writer. */
  writer: WritableStreamDefaultWriter<Uint8Array>;
}

/**
 * Takes the reader and writer of a socket.
 *
 * @param socket - The socket.
 * @returns The link.
 */
function link(socket: TcpSocket): Link {
  return { socket, reader: socket.readable.getReader(), writer: socket.writable.getWriter() };
}

/**
 * Closes a socket and drops any error doing so.
 *
 * @param socket - The socket.
 */
async function closeQuietly(socket: TcpSocket): Promise<void> {
  await socket.close().catch(() => undefined);
}

/**
 * Runs one session over a fresh connection to `server`.
 *
 * A connection that fails once the whole message is written is not an
 * error: the server may have it, so the session ends with those copies
 * `ambiguous` ({@link Session.lost}).
 *
 * @param connect - Where sockets come from.
 * @param server - The approved server.
 * @param security - How the connection is protected.
 * @param session - The protocol state.
 * @param limitMs - How long the whole session may take (at most
 *   {@link SESSION_TIMEOUT_MS} in the guest).
 * @throws {SmtpFailure} When the server refuses, misbehaves, or can't be
 *   reached; the session's mapping decides which errors the host retries.
 */
export async function converse(
  connect: TcpConnect,
  server: HostPort,
  security: Security,
  session: Session,
  limitMs: number,
): Promise<void> {
  const ends = performance.now() + limitMs;
  /**
   * Waits for one step within what is left of the session's time.
   *
   * @param step - What it is, for the error.
   * @param promise - The step.
   * @returns What the step resolves to.
   */
  const within = <T>(step: string, promise: Promise<T>): Promise<T> =>
    timed(Math.max(0, ends - performance.now()), step, promise);
  let socket: TcpSocket;
  try {
    socket = connect(
      { hostname: server.hostname, port: server.port },
      {
        secureTransport: security === "tls" ? "on" : security === "starttls" ? "starttls" : "off",
        allowHalfOpen: false,
      },
    );
  } catch (err) {
    throw refused(err);
  }
  let io = link(socket);
  // A refused grant or failed TLS shows on `opened`; read it so the reason
  // is the right one rather than a read error.
  try {
    await within("the connection", socket.opened);
  } catch (err) {
    await closeQuietly(socket);
    if (err instanceof SmtpFailure) throw err;
    throw refused(err);
  }
  let buffer = new Uint8Array(0);
  try {
    for (;;) {
      let found = readReply(buffer);
      while (found === undefined) {
        let chunk: ReadableStreamReadResult<Uint8Array>;
        try {
          chunk = await within("in time", io.reader.read());
        } catch (err) {
          if (err instanceof SmtpFailure) throw err;
          throw session.isTls() || security === "tls"
            ? tlsReadFailure(err)
            : unavailable("the connection to the server failed");
        }
        if (chunk.done) throw unavailable("the server closed the connection");
        const next = new Uint8Array(buffer.length + chunk.value.length);
        next.set(buffer);
        next.set(chunk.value, buffer.length);
        buffer = next;
        if (buffer.length > MAX_BUFFERED_BYTES)
          throw unavailable("the server sent more than it was asked for");
        found = readReply(buffer);
      }
      buffer = buffer.slice(found.used);
      let step = session.onReply(found.reply);
      if (step.kind === "starttls") {
        // Anything the server sent after its 220 came in the clear and must
        // not be read as if it came over TLS (RFC 3207 section 6).
        if (buffer.length > 0) throw unavailable("the server sent data before TLS started");
        io.reader.releaseLock();
        io.writer.releaseLock();
        const secure = io.socket.startTls();
        socket = secure;
        io = link(secure);
        try {
          await within("the TLS handshake", secure.opened);
        } catch (err) {
          if (err instanceof SmtpFailure) throw err;
          throw tlsFailed();
        }
        step = session.tlsStarted();
      }
      if (step.kind === "starttls") throw unavailable("STARTTLS was asked for twice");
      const written = within("a write", io.writer.write(ASCII.encode(step.data))).catch(
        (err: unknown) => {
          throw err instanceof SmtpFailure
            ? err
            : unavailable("the connection to the server failed");
        },
      );
      if (step.kind === "done") {
        // The message was accepted; a failed QUIT or close changes nothing.
        await written.catch(() => undefined);
        return;
      }
      await written;
      session.written();
    }
  } catch (err) {
    if (!(err instanceof SmtpFailure) || !session.unanswered()) throw err;
    session.lost();
  } finally {
    await closeQuietly(socket);
  }
}

/**
 * Maps a read that failed over TLS: a session cut without `close_notify` or
 * a handshake failure shows as a read error.
 *
 * @param err - What the read threw.
 * @returns The failure.
 */
function tlsReadFailure(err: unknown): SmtpFailure {
  const detail = err instanceof Error ? err.message : String(err);
  if (/handshake|certificate/i.test(detail)) return tlsFailed();
  return unavailable("the connection to the server failed");
}
