/**
 * TCP sockets for workerd plugins, shaped like Workers `connect()` from
 * `cloudflare:sockets`, with `startTls()` and `secureTransport: "on"` that
 * work under Bookclerk.
 *
 * The pinned workerd cannot upgrade a socket relayed through the egress
 * worker, so a socket that may use TLS is a framed tunnel: the SDK dials the
 * host with {@link STARTTLS_HOST_SUFFIX} appended, the egress gate checks the
 * real host against the plugin's `[capabilities.network] tcp` grant, and the
 * launcher's egress relay originates TLS when asked, verifying the server's
 * certificate for the dialed name against Mozilla's roots. Between the
 * plugin and the relay every byte is a frame: a kind byte, a big-endian
 * 16-bit payload length, then the payload (see the `egress_starttls` module
 * in `bookclerk-workerd`). This module hides the frames: plugins read and
 * write plaintext on {@link TcpSocket.readable} and {@link TcpSocket.writable}
 * as they would on Cloudflare.
 *
 * `secureTransport: "off"` (the default) is a plain socket with no framing.
 *
 * @example
 * ```ts
 * import { connect } from "@bookclerk/plugin-sdk/workerd";
 *
 * const plain = connect({ hostname: "smtp.example.com", port: 587 }, { secureTransport: "starttls" });
 * // ...read the greeting, send EHLO and STARTTLS, read "220"...
 * const secure = plain.startTls();
 * await secure.opened; // rejects when the certificate does not verify
 * ```
 */

/** Host-name suffix that asks the egress gate and relay for a framed tunnel. */
export const STARTTLS_HOST_SUFFIX = ".starttls.bookclerk.invalid";

/** Largest payload one frame carries, in bytes. */
export const MAX_TCP_FRAME_PAYLOAD = 16 * 1024;

/** Largest reason a TLS-failed frame carries, in bytes. */
export const MAX_TLS_FAILURE_REASON_BYTES = 512;

/** Frame kind for data, in either direction. */
const KIND_DATA = 0;
/** Frame kind for start TLS (to the relay) and TLS ready (from it). */
const KIND_TLS = 1;
/** Frame kind for TLS failed (from the relay). */
const KIND_TLS_FAILED = 2;
/** Frame kind for TLS closed (from the relay): an authenticated end. */
const KIND_TLS_CLOSED = 3;
/** Bytes in a frame header. */
const HEADER_BYTES = 3;

/** Where to connect, as Workers `connect()` takes it. */
export interface TcpSocketAddress {
  /** Host name or IP address; IPv6 without brackets. */
  hostname: string;
  /** TCP port, 1 to 65535. */
  port: number;
}

/** How the socket uses TLS, as Workers `SocketOptions.secureTransport`. */
export type SecureTransport = "off" | "on" | "starttls";

/** Options for `connect()`, as Workers `SocketOptions`. */
export interface TcpSocketOptions {
  /**
   * `"off"` (default): plain TCP. `"starttls"`: plain until
   * {@link TcpSocket.startTls}. `"on"`: TLS from the start.
   */
  secureTransport?: SecureTransport;
  /** Keep reading after the writable side closes (default `false`). */
  allowHalfOpen?: boolean;
}

/** What {@link TcpSocket.opened} resolves to, as Workers `SocketInfo`. */
export interface TcpSocketInfo {
  /** The peer address workerd reports, when it reports one. */
  remoteAddress?: string;
  /** The local address workerd reports, when it reports one. */
  localAddress?: string;
}

/** A TCP socket, as Workers `Socket`. */
export interface TcpSocket {
  /** Bytes from the server; plaintext after an upgrade. */
  readonly readable: ReadableStream<Uint8Array>;
  /** Bytes to the server; plaintext after an upgrade. */
  readonly writable: WritableStream<Uint8Array>;
  /** Resolves once connected (after the handshake for TLS). */
  readonly opened: Promise<TcpSocketInfo>;
  /** Resolves when the socket has closed. */
  readonly closed: Promise<void>;
  /** Closes both directions. */
  close(): Promise<void>;
  /**
   * Upgrades to TLS and returns the secure socket; this socket stops being
   * usable. Only on a socket opened with `secureTransport: "starttls"`, and
   * only once. Call it after reading the server's go-ahead.
   *
   * @throws TypeError when the socket was not opened for STARTTLS or has
   * already upgraded.
   */
  startTls(): TcpSocket;
}

/**
 * The Workers `connect()` this module builds on: in an isolate,
 * `connect` from `cloudflare:sockets`; in tests, a fake.
 */
export type TcpDial = (
  address: TcpSocketAddress,
  options: { secureTransport: "off"; allowHalfOpen: boolean },
) => TcpSocket;

/** `connect()` as this module exports it. */
export type TcpConnect = (
  address: string | TcpSocketAddress,
  options?: TcpSocketOptions,
) => TcpSocket;

/** One frame the relay sent. */
export type RelayFrame =
  | { kind: "data"; bytes: Uint8Array }
  | { kind: "tlsReady" }
  | { kind: "tlsFailed"; reason: string }
  | { kind: "tlsClosed" };

/**
 * Splits the relay's byte stream into {@link RelayFrame}s. Sans-IO, so the
 * tests and fuzzing drive the same code the socket runs.
 */
export class RelayFrameDecoder {
  /**
   * Backing store; bytes in `[#start, #end)` are buffered and not yet
   * consumed. It grows geometrically, so delivery split into small reads
   * stays linear.
   */
  #buf: Uint8Array = new Uint8Array(0);
  /** Offset of the first unconsumed byte. */
  #start = 0;
  /** Offset just past the last buffered byte. */
  #end = 0;

  /**
   * Appends bytes read from the relay. Consumed bytes are dropped only when
   * room is needed, and the store at least doubles when it grows, so each
   * byte is copied a bounded number of times however the stream is split.
   *
   * @param bytes - The next bytes, in order.
   */
  push(bytes: Uint8Array): void {
    if (this.#end + bytes.length > this.#buf.length) {
      const held = this.#end - this.#start;
      const need = held + bytes.length;
      if (need <= this.#buf.length && held <= this.#buf.length / 2) {
        this.#buf.copyWithin(0, this.#start, this.#end);
      } else {
        const next = new Uint8Array(Math.max(need, this.#buf.length * 2, 64));
        next.set(this.#buf.subarray(this.#start, this.#end), 0);
        this.#buf = next;
      }
      this.#start = 0;
      this.#end = held;
    }
    this.#buf.set(bytes, this.#end);
    this.#end += bytes.length;
  }

  /**
   * Bytes buffered that do not yet make a whole frame.
   *
   * @returns The byte count.
   */
  get buffered(): number {
    return this.#end - this.#start;
  }

  /**
   * Takes the next complete frame, if one is buffered.
   *
   * @returns The frame, or `null` when more bytes are needed.
   * @throws TypeError when the header shows a malformed frame.
   */
  next(): RelayFrame | null {
    const buf = this.#buf;
    const at = this.#start;
    if (this.#end - at < HEADER_BYTES) return null;
    const kind = buf[at];
    const len = (buf[at + 1] << 8) | buf[at + 2];
    if (kind === KIND_DATA) {
      if (len === 0 || len > MAX_TCP_FRAME_PAYLOAD) {
        throw new TypeError(`relay sent a data frame of ${len} bytes`);
      }
    } else if (kind === KIND_TLS) {
      if (len !== 0) throw new TypeError(`relay sent a TLS-ready frame with ${len} bytes`);
    } else if (kind === KIND_TLS_FAILED) {
      if (len > MAX_TLS_FAILURE_REASON_BYTES) {
        throw new TypeError(`relay sent a TLS-failed reason of ${len} bytes`);
      }
    } else if (kind === KIND_TLS_CLOSED) {
      if (len !== 0) throw new TypeError(`relay sent a TLS-closed frame with ${len} bytes`);
    } else {
      throw new TypeError(`relay sent unknown frame kind ${kind}`);
    }
    if (this.#end - at < HEADER_BYTES + len) return null;
    const payload = buf.slice(at + HEADER_BYTES, at + HEADER_BYTES + len);
    this.#start = at + HEADER_BYTES + len;
    if (this.#start === this.#end) {
      this.#start = 0;
      this.#end = 0;
    }
    if (kind === KIND_DATA) return { kind: "data", bytes: payload };
    if (kind === KIND_TLS) return { kind: "tlsReady" };
    if (kind === KIND_TLS_CLOSED) return { kind: "tlsClosed" };
    return { kind: "tlsFailed", reason: new TextDecoder().decode(payload) };
  }
}

/**
 * Encodes plaintext for the server as data frames.
 *
 * @param bytes - Bytes to send; empty encodes nothing.
 * @returns One frame per {@link MAX_TCP_FRAME_PAYLOAD} bytes.
 */
export function encodeDataFrames(bytes: Uint8Array): Uint8Array {
  const count = Math.ceil(bytes.length / MAX_TCP_FRAME_PAYLOAD);
  const out = new Uint8Array(bytes.length + count * HEADER_BYTES);
  let at = 0;
  for (let start = 0; start < bytes.length; start += MAX_TCP_FRAME_PAYLOAD) {
    const chunk = bytes.subarray(start, start + MAX_TCP_FRAME_PAYLOAD);
    out[at] = KIND_DATA;
    out[at + 1] = chunk.length >> 8;
    out[at + 2] = chunk.length & 0xff;
    out.set(chunk, at + HEADER_BYTES);
    at += HEADER_BYTES + chunk.length;
  }
  return out;
}

/**
 * The start-TLS frame.
 *
 * @returns The three-byte frame.
 */
export function encodeStartTlsFrame(): Uint8Array {
  return Uint8Array.of(KIND_TLS, 0, 0);
}

/**
 * Parses a `"host:port"` address as Workers `connect()` does.
 *
 * @param address - `host:port`, IPv6 in brackets, or an address object.
 * @returns The validated address.
 * @throws TypeError for a missing host or a port outside 1 to 65535.
 */
export function parseTcpAddress(address: string | TcpSocketAddress): TcpSocketAddress {
  let hostname: string;
  let port: number;
  if (typeof address === "string") {
    const idx = address.lastIndexOf(":");
    if (idx <= 0) throw new TypeError(`connect address ${address} has no port`);
    hostname = address.slice(0, idx);
    if (hostname.startsWith("[") && hostname.endsWith("]")) hostname = hostname.slice(1, -1);
    port = Number(address.slice(idx + 1));
  } else {
    hostname = address.hostname;
    port = address.port;
  }
  if (typeof hostname !== "string" || hostname.length === 0) {
    throw new TypeError("connect address has no host");
  }
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new TypeError(`connect port ${String(port)} is not 1 to 65535`);
  }
  return { hostname, port };
}

/**
 * Removes the framing suffix from an address workerd reports.
 *
 * @param text - The reported address, if any.
 * @returns The address without the suffix.
 */
function withoutSuffix(text: string | undefined): string | undefined {
  if (text === undefined) return undefined;
  const at = text.toLowerCase().indexOf(STARTTLS_HOST_SUFFIX);
  return at === -1 ? text : text.slice(0, at) + text.slice(at + STARTTLS_HOST_SUFFIX.length);
}

/** A promise with its settle functions. */
interface Deferred<T> {
  /** The promise. */
  promise: Promise<T>;
  /** Fulfils it. */
  resolve: (value: T) => void;
  /** Rejects it. */
  reject: (reason: unknown) => void;
}

/**
 * A new {@link Deferred} whose rejection is never reported as unhandled.
 *
 * @returns The deferred.
 */
function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  promise.catch(() => undefined);
  return { promise, resolve, reject };
}

/** Where a framed tunnel is in its life. */
type TunnelState = "plain" | "upgrading" | "secure" | "closed" | "failed";

/**
 * One framed tunnel and the socket views on it: the plain view, then, after
 * an upgrade, the secure one.
 *
 * Reads are pulled: the tunnel reads the raw socket only when a view's
 * reader asks for bytes or an upgrade waits for the relay's answer, so a slow
 * or absent reader holds the relay (and the server) back instead of filling
 * memory. Each view's readable has a high-water mark of zero and gets one
 * data frame per pull.
 *
 * The TLS boundary is strict. Once the plugin asks to upgrade, plaintext the
 * plain view has not read (bytes buffered in the decoder) or any data frame
 * that arrives before the relay's TLS-ready answer fails the tunnel, since
 * it could only be bytes an attacker injected before the handshake. The
 * secure view reads and writes only after TLS is ready, and its readable
 * ends cleanly only when the relay reports the server's `close_notify` (a
 * TLS-closed frame); a tunnel that stops without one errors the read, since
 * the reply may be truncated.
 */
class FramedTunnel {
  /** The raw socket to the relay. */
  readonly #raw: TcpSocket;
  /** Reader on the raw socket; only {@link FramedTunnel.#nextFrame} reads it. */
  readonly #reader: ReadableStreamDefaultReader<Uint8Array>;
  /** Writer on the raw socket, shared by every view in order. */
  readonly #writer: WritableStreamDefaultWriter<Uint8Array>;
  /** Frames from the relay. */
  readonly #decoder = new RelayFrameDecoder();
  /** Info the raw socket reported, with the suffix removed. */
  readonly #info: Promise<TcpSocketInfo>;
  /** Writes queued so far, so frames go out in order. */
  #writes: Promise<void> = Promise.resolve();
  /** Frame reads queued so far, so one read of the raw socket runs at a time. */
  #reads: Promise<void> = Promise.resolve();
  /** Where the tunnel is. */
  #state: TunnelState = "plain";
  /** Which view is current: 0 for the plain view, 1 for the secure one. */
  #generation = 0;
  /** Controller of the current view's readable, to end it with the tunnel. */
  #sink: ReadableStreamDefaultController<Uint8Array> | null = null;
  /** The upgrade, settled by the relay's answer. */
  readonly #upgrade = deferred<void>();
  /** Set once the tunnel failed; later reads and writes report it. */
  #failure: unknown = null;
  /** Whether the raw writer has been closed (a half-close). */
  #writerClosed = false;
  /** Whether the relay reported the server's authenticated end of TLS. */
  #tlsClosed = false;
  /** Resolves when the raw socket closes. */
  readonly closed: Promise<void>;

  /**
   * @param raw - The raw socket to the relay.
   */
  constructor(raw: TcpSocket) {
    this.#raw = raw;
    this.#reader = raw.readable.getReader();
    this.#writer = raw.writable.getWriter();
    this.#info = raw.opened.then((info) => ({
      remoteAddress: withoutSuffix(info?.remoteAddress),
      localAddress: withoutSuffix(info?.localAddress),
    }));
    this.#info.catch(() => undefined);
    this.closed = raw.closed;
    this.closed.catch(() => undefined);
  }

  /**
   * Runs `task` after every earlier frame read, so only one reads the raw
   * socket at a time.
   *
   * @param task - The read to run.
   * @returns What `task` returns.
   */
  #serialRead<T>(task: () => Promise<T>): Promise<T> {
    const next = this.#reads.then(task);
    this.#reads = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  }

  /**
   * The next frame from the relay, reading the raw socket when the decoder
   * holds no whole frame. Call only inside {@link FramedTunnel.#serialRead}.
   *
   * @returns The frame, or `null` once the relay ended on a frame boundary.
   * @throws TypeError for a malformed frame or an end inside a frame.
   */
  async #nextFrame(): Promise<RelayFrame | null> {
    for (;;) {
      const frame = this.#decoder.next();
      if (frame) return frame;
      const { value, done } = await this.#reader.read();
      if (done) {
        if (this.#decoder.buffered > 0) throw new TypeError("relay ended inside a frame");
        return null;
      }
      this.#decoder.push(value);
    }
  }

  /**
   * Applies one control frame, or refuses a data frame that arrived while
   * the upgrade waits.
   *
   * @param frame - A frame read while the tunnel was upgrading, or a control
   *   frame read at any time.
   * @throws TypeError or Error for a frame the state does not allow.
   */
  #control(frame: RelayFrame): void {
    switch (frame.kind) {
      case "data":
        throw new TypeError("the server sent data while TLS was starting");
      case "tlsReady":
        if (this.#state !== "upgrading") throw new TypeError("relay sent TLS ready unasked");
        this.#state = "secure";
        this.#upgrade.resolve();
        return;
      case "tlsFailed":
        if (this.#state !== "upgrading") throw new TypeError("relay sent TLS failed unasked");
        throw new Error(`TLS handshake failed: ${frame.reason}`);
      case "tlsClosed":
        if (this.#state !== "secure" || this.#tlsClosed) {
          throw new TypeError("relay sent TLS closed unasked");
        }
        this.#tlsClosed = true;
        return;
    }
  }

  /**
   * Reads the next plaintext for the view of `generation`.
   *
   * @param generation - The view asking.
   * @returns The bytes, or `null` when the view's stream has ended.
   */
  #readData(generation: number): Promise<Uint8Array | null> {
    const read = this.#serialRead(async () => {
      for (;;) {
        if (this.#failure !== null) throw this.#failure;
        if (generation !== this.#generation || this.#state === "closed") return null;
        if (this.#tlsClosed) return null;
        const frame = await this.#nextFrame();
        if (frame === null) {
          // Inside TLS only the relay's TLS-closed frame is a clean end; a
          // tunnel that just stops may have lost the rest of the reply.
          if (this.#state === "secure") {
            throw new Error(
              "the TLS session ended without close_notify; the reply may be truncated",
            );
          }
          this.#ended();
          return null;
        }
        if (frame.kind === "data" && this.#state !== "upgrading") {
          if (generation === this.#generation) return frame.bytes;
          throw new TypeError("the server sent data while TLS was starting");
        }
        this.#control(frame);
      }
    });
    read.catch((err: unknown) => this.#fail(err));
    return read;
  }

  /** Reads relay frames until the upgrade is answered. */
  #driveUpgrade(): void {
    this.#serialRead(async () => {
      while (this.#state === "upgrading") {
        const frame = await this.#nextFrame();
        if (frame === null) {
          this.#ended();
          return;
        }
        this.#control(frame);
      }
    }).catch((err: unknown) => this.#fail(err));
  }

  /** Handles the relay ending on a frame boundary. */
  #ended(): void {
    if (this.#state === "upgrading") {
      this.#fail(new Error("the connection closed before TLS was ready"));
    }
  }

  /**
   * Ends the tunnel with `err`.
   *
   * @param err - Why the tunnel ended.
   */
  #fail(err: unknown): void {
    if (this.#failure !== null || this.#state === "closed") return;
    this.#failure = err;
    this.#state = "failed";
    this.#upgrade.reject(err);
    try {
      this.#sink?.error(err);
    } catch {
      /* already closed */
    }
    void this.#raw.close().catch(() => undefined);
  }

  /** Closes the tunnel on purpose: both directions and any upgrade. */
  async #close(): Promise<void> {
    if (this.#state === "closed" || this.#state === "failed") return;
    if (this.#state === "upgrading") {
      this.#upgrade.reject(new Error("the socket closed before TLS was ready"));
    }
    this.#state = "closed";
    try {
      this.#sink?.close();
    } catch {
      /* the reader cancelled, or the stream already ended */
    }
    await this.#raw.close();
  }

  /**
   * Queues `bytes` (already framed) behind earlier writes.
   *
   * @param bytes - Framed bytes for the relay.
   * @returns Settles when the bytes are written.
   */
  #write(bytes: Uint8Array): Promise<void> {
    const next = this.#writes.then(() => {
      if (this.#failure !== null) throw this.#failure;
      if (this.#state === "closed") throw new TypeError("the socket is closed");
      if (this.#writerClosed) throw new TypeError("the socket's writable is closed");
      return this.#writer.write(bytes);
    });
    this.#writes = next.catch(() => undefined);
    return next;
  }

  /**
   * Half-closes the tunnel after queued writes: the relay keeps the reply
   * coming until the server ends.
   */
  async #closeWriter(): Promise<void> {
    await this.#writes;
    if (this.#writerClosed || this.#failure !== null || this.#state === "closed") return;
    this.#writerClosed = true;
    await this.#writer.close();
  }

  /**
   * A socket view that is current from now on.
   *
   * A view stops being current when it upgrades. A stale view's readable
   * has ended, its writes reject, and closing or aborting it does nothing:
   * the secure view owns the connection.
   *
   * @param opened - What the view's `opened` resolves to.
   * @param canUpgrade - Whether the view offers `startTls()`.
   * @returns The view.
   */
  view(opened: Promise<TcpSocketInfo>, canUpgrade: boolean): TcpSocket {
    const generation = this.#generation;
    const current = (): boolean => generation === this.#generation;
    const readable = new ReadableStream<Uint8Array>(
      {
        start: (controller) => {
          this.#sink = controller;
        },
        pull: async (controller) => {
          await opened;
          const bytes = await this.#readData(generation);
          try {
            if (bytes === null) controller.close();
            else controller.enqueue(bytes);
          } catch {
            /* the stream already ended (an upgrade closed it) */
          }
        },
        cancel: async (reason) => {
          if (current()) await this.#reader.cancel(reason);
        },
      },
      { highWaterMark: 0 },
    );
    const writable = new WritableStream<Uint8Array>({
      write: async (chunk) => {
        if (!current()) throw new TypeError("the socket upgraded; write to the secure socket");
        await opened;
        // The upgrade may have started while this write waited.
        if (!current()) throw new TypeError("the socket upgraded; write to the secure socket");
        if (chunk.length > 0) await this.#write(encodeDataFrames(chunk));
      },
      close: async () => {
        if (current()) await this.#closeWriter();
      },
      abort: async () => {
        if (current()) await this.#close();
      },
    });
    const socket: TcpSocket = {
      readable,
      writable,
      opened,
      closed: this.closed,
      close: async () => {
        if (current()) await this.#close();
      },
      startTls: () => {
        if (!canUpgrade || !current() || this.#state !== "plain") {
          throw new TypeError('startTls() needs a socket opened with secureTransport: "starttls"');
        }
        return this.startTls();
      },
    };
    return socket;
  }

  /**
   * Sends the start-TLS frame and returns the secure view.
   *
   * Plaintext the plain view never read fails the upgrade: the plugin
   * decided to upgrade without seeing it, so it may be injected.
   *
   * @returns The view whose `opened` settles with the relay's answer.
   */
  startTls(): TcpSocket {
    const previous = this.#sink;
    this.#state = "upgrading";
    this.#generation += 1;
    const secure = this.view(
      Promise.all([this.#info, this.#upgrade.promise]).then(([info]) => info),
      false,
    );
    try {
      previous?.close();
    } catch {
      /* the reader cancelled */
    }
    if (this.#decoder.buffered > 0) {
      this.#fail(new TypeError("the server sent data the plugin did not read before TLS"));
      return secure;
    }
    this.#write(encodeStartTlsFrame()).catch((err: unknown) => this.#fail(err));
    this.#driveUpgrade();
    return secure;
  }

  /**
   * What the plain view's `opened` resolves to.
   *
   * @returns The connection info promise.
   */
  get info(): Promise<TcpSocketInfo> {
    return this.#info;
  }
}

/**
 * Builds `connect()` over a Workers-style `dial`.
 *
 * @param dial - `connect` from `cloudflare:sockets`, or a test fake.
 * @returns A `connect()` with working `startTls()` and `secureTransport: "on"`.
 */
export function createConnect(dial: TcpDial): TcpConnect {
  return (address, options = {}) => {
    const target = parseTcpAddress(address);
    const mode = options.secureTransport ?? "off";
    const allowHalfOpen = options.allowHalfOpen ?? false;
    if (mode === "off") {
      return dial(target, { secureTransport: "off", allowHalfOpen });
    }
    if (mode !== "on" && mode !== "starttls") {
      throw new TypeError(`secureTransport ${String(mode)} is not off, on or starttls`);
    }
    if (target.hostname.includes(":")) {
      throw new TypeError("TLS sockets need a host name or IPv4 address, not IPv6");
    }
    if (target.hostname.toLowerCase().endsWith(STARTTLS_HOST_SUFFIX)) {
      throw new TypeError(`connect host may not end in ${STARTTLS_HOST_SUFFIX}`);
    }
    const raw = dial(
      { hostname: `${target.hostname}${STARTTLS_HOST_SUFFIX}`, port: target.port },
      { secureTransport: "off", allowHalfOpen },
    );
    const tunnel = new FramedTunnel(raw);
    return mode === "on" ? tunnel.startTls() : tunnel.view(tunnel.info, true);
  };
}
