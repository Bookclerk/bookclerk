/**
 * A fake `connect()` for tests: records what was written and can fail at
 * each step.
 */

import type { TcpConnect, TcpSocket } from "@bookclerk/plugin-sdk/workerd";

/** How the fake behaves. */
export interface FakeBehaviour {
  /** Thrown by `connect()` itself. */
  throwOnConnect?: Error;
  /** Rejects `opened`. */
  rejectOpen?: Error;
  /** Never settles `opened`. */
  hangOpen?: boolean;
  /** Fails every write. */
  failWrite?: Error;
}

/** What the fake saw. */
export interface FakeLog {
  /** Each `connect()` call's address and options. */
  calls: { address: unknown; options: unknown }[];
  /** Bytes written, per connection. */
  written: Uint8Array[][];
  /** How many sockets were closed. */
  closed: number;
}

/**
 * A fake `connect()`.
 *
 * @param behaviour - Failures to inject.
 * @returns The function and what it saw.
 */
export function fakeConnect(behaviour: FakeBehaviour = {}): { connect: TcpConnect; log: FakeLog } {
  const log: FakeLog = { calls: [], written: [], closed: 0 };
  const connect = ((address: unknown, options: unknown) => {
    log.calls.push({ address, options });
    if (behaviour.throwOnConnect !== undefined) throw behaviour.throwOnConnect;
    const chunks: Uint8Array[] = [];
    log.written.push(chunks);
    const opened: Promise<unknown> =
      behaviour.rejectOpen !== undefined
        ? Promise.reject(behaviour.rejectOpen)
        : behaviour.hangOpen === true
          ? new Promise(() => undefined)
          : Promise.resolve({ remoteAddress: "192.0.2.1:6514" });
    opened.catch(() => undefined);
    const writable = new WritableStream<Uint8Array>({
      write(chunk) {
        if (behaviour.failWrite !== undefined) throw behaviour.failWrite;
        chunks.push(chunk);
      },
    });
    const socket = {
      opened,
      writable,
      readable: new ReadableStream(),
      closed: Promise.resolve(),
      close: () => {
        log.closed += 1;
        return Promise.resolve();
      },
    };
    return socket as unknown as TcpSocket;
  }) as unknown as TcpConnect;
  return { connect, log };
}
