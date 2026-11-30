/**
 * Tests the SDK's `connect()` (framed tunnels, `startTls()`,
 * `secureTransport: "on"`) through the testkit's fake relay, and the frame
 * codec against the layout the launcher's relay
 * (`bookclerk-workerd::egress_starttls`) speaks.
 */
import assert from "node:assert/strict";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, "../dist");

const {
  RelayFrameDecoder,
  STARTTLS_HOST_SUFFIX,
  createConnect,
  encodeDataFrames,
  encodeStartTlsFrame,
  parseTcpAddress,
  MAX_TCP_FRAME_PAYLOAD,
} = await import(join(dist, "tcp.js"));
const { createTestConnect } = await import(join(dist, "testkit-tcp.js"));

const text = (s) => new TextEncoder().encode(s);
const decode = (b) => new TextDecoder().decode(b);

/**
 * Reads from `reader` until the text read ends with `suffix`.
 *
 * @param {ReadableStreamDefaultReader<Uint8Array>} reader - Where to read.
 * @param {string} suffix - Text that ends the read.
 * @returns {Promise<string>} Everything read.
 */
async function readUntil(reader, suffix) {
  let out = "";
  while (!out.endsWith(suffix)) {
    const { value, done } = await reader.read();
    if (done) throw new Error(`closed after ${JSON.stringify(out)}`);
    out += decode(value);
  }
  return out;
}

/**
 * A minimal SMTP server that upgrades on STARTTLS.
 *
 * @param {import("../dist/testkit-tcp.js").TestTcpConnection} conn - The server side.
 */
async function smtp(conn) {
  await conn.write("220 mail ready\r\n");
  assert.equal(await conn.readLine(), "EHLO test\r\n");
  await conn.write("250-mail\r\n250 STARTTLS\r\n");
  assert.equal(await conn.readLine(), "STARTTLS\r\n");
  assert.equal(conn.tls, false);
  await conn.write("220 go ahead\r\n");
  await conn.waitForTls();
  if (!conn.tls) return;
  assert.equal(await conn.readLine(), "EHLO test\r\n");
  await conn.write("250 secure\r\n");
}

let tests = 0;
async function test(name, fn) {
  await fn();
  tests += 1;
  console.log(`ok - ${name}`);
}

await test("a STARTTLS socket upgrades and carries plaintext both ways", async () => {
  const connect = createTestConnect({ serve: smtp });
  const plain = connect(
    { hostname: "mail.example.com", port: 587 },
    { secureTransport: "starttls" },
  );
  const info = await plain.opened;
  assert.equal(info.remoteAddress, "mail.example.com:587");
  const reader = plain.readable.getReader();
  const writer = plain.writable.getWriter();
  assert.equal(await readUntil(reader, "\r\n"), "220 mail ready\r\n");
  await writer.write(text("EHLO test\r\n"));
  assert.match(await readUntil(reader, "STARTTLS\r\n"), /250 STARTTLS/);
  await writer.write(text("STARTTLS\r\n"));
  assert.equal(await readUntil(reader, "\r\n"), "220 go ahead\r\n");
  reader.releaseLock();
  writer.releaseLock();
  const secure = plain.startTls();
  await secure.opened;
  const sw = secure.writable.getWriter();
  const sr = secure.readable.getReader();
  await sw.write(text("EHLO test\r\n"));
  assert.equal(await readUntil(sr, "\r\n"), "250 secure\r\n");
  assert.deepEqual(connect.dials, [{ hostname: "mail.example.com", port: 587, tunnel: "framed" }]);
  // The plain socket is spent.
  assert.throws(() => plain.startTls(), TypeError);
  assert.throws(() => secure.startTls(), TypeError);
  await assert.rejects(plain.writable.getWriter().write(text("x")), TypeError);
  await secure.close();
});

await test("secureTransport on upgrades before the first byte", async () => {
  const connect = createTestConnect({
    async serve(conn) {
      await conn.waitForTls();
      assert.equal(conn.tls, true);
      assert.equal(await conn.readLine(), "PING\n");
      await conn.write("PONG\n");
    },
  });
  const socket = connect("db.example.com:5432", { secureTransport: "on" });
  await socket.opened;
  await socket.writable.getWriter().write(text("PING\n"));
  assert.equal(await readUntil(socket.readable.getReader(), "\n"), "PONG\n");
  assert.throws(() => socket.startTls(), TypeError);
});

await test("a failed handshake rejects opened and errors the stream", async () => {
  const connect = createTestConnect({
    serve: smtp,
    tlsFailure: () => "invalid peer certificate: NotValidForName",
  });
  const plain = connect(
    { hostname: "mail.example.com", port: 587 },
    { secureTransport: "starttls" },
  );
  const reader = plain.readable.getReader();
  const writer = plain.writable.getWriter();
  await readUntil(reader, "\r\n");
  await writer.write(text("EHLO test\r\n"));
  await readUntil(reader, "STARTTLS\r\n");
  await writer.write(text("STARTTLS\r\n"));
  await readUntil(reader, "\r\n");
  reader.releaseLock();
  writer.releaseLock();
  const secure = plain.startTls();
  await assert.rejects(secure.opened, /TLS handshake failed: invalid peer certificate/);
  await assert.rejects(secure.readable.getReader().read(), /TLS handshake failed/);
});

await test("a refused grant rejects opened with network_not_granted", async () => {
  const connect = createTestConnect({ serve: smtp, allows: () => false });
  const socket = connect(
    { hostname: "mail.example.com", port: 25 },
    { secureTransport: "starttls" },
  );
  await assert.rejects(socket.opened, /network_not_granted/);
});

await test("a plain socket is not framed", async () => {
  const connect = createTestConnect({
    async serve(conn) {
      const got = await conn.read();
      await conn.write(got);
    },
  });
  const socket = connect({ hostname: "echo.example.com", port: 7 });
  await socket.writable.getWriter().write(text("raw"));
  assert.equal(await readUntil(socket.readable.getReader(), "raw"), "raw");
  assert.equal(connect.dials[0].tunnel, "off");
  assert.throws(() => socket.startTls(), TypeError);
});

await test("large writes split into bounded frames and arrive whole", async () => {
  const big = new Uint8Array(MAX_TCP_FRAME_PAYLOAD * 3 + 17).map((_, i) => i % 251);
  let received = 0;
  const connect = createTestConnect({
    async serve(conn) {
      while (received < big.length) {
        const chunk = await conn.read();
        assert.ok(chunk.length <= MAX_TCP_FRAME_PAYLOAD);
        received += chunk.length;
      }
      await conn.write(big);
    },
  });
  const socket = connect(
    { hostname: "bulk.example.com", port: 9000 },
    { secureTransport: "starttls" },
  );
  await socket.writable.getWriter().write(big);
  const reader = socket.readable.getReader();
  let back = 0;
  while (back < big.length) {
    const { value, done } = await reader.read();
    assert.ok(!done);
    back += value.length;
  }
  assert.equal(received, big.length);
  assert.equal(back, big.length);
});

await test("bad addresses and IPv6 TLS targets are refused before dialing", async () => {
  const dials = [];
  const connect = createConnect((address) => {
    dials.push(address);
    throw new Error("unreachable");
  });
  assert.throws(() => connect("nohost"), TypeError);
  assert.throws(() => connect({ hostname: "a", port: 0 }), TypeError);
  assert.throws(() => connect({ hostname: "a", port: 70000 }), TypeError);
  assert.throws(
    () => connect({ hostname: "::1", port: 443 }, { secureTransport: "on" }),
    TypeError,
  );
  assert.throws(
    () => connect({ hostname: `x${STARTTLS_HOST_SUFFIX}`, port: 1 }, { secureTransport: "on" }),
    TypeError,
  );
  assert.throws(() => connect({ hostname: "a", port: 1 }, { secureTransport: "maybe" }), TypeError);
  assert.equal(dials.length, 0);
  assert.deepEqual(parseTcpAddress("[::1]:25"), { hostname: "::1", port: 25 });
});

/**
 * A raw relay socket the test drives byte by byte, behind the SDK's
 * `createConnect`.
 *
 * @param {(() => Promise<Uint8Array | null>) | undefined} source - Bytes to
 *   hand out per pull; without one, the test pushes with `send`.
 * @returns {{ connect: Function, state: object }} The `connect()` and what the raw socket saw.
 */
function scriptedRelay(source) {
  const state = { writes: [], writerClosed: false, rawClosed: false, cancelled: false, pulls: 0 };
  let ctrl;
  let resolveClosed;
  const closed = new Promise((resolve) => {
    resolveClosed = resolve;
  });
  const readable = new ReadableStream(
    {
      start(c) {
        ctrl = c;
      },
      async pull(c) {
        state.pulls += 1;
        if (!source) return;
        const next = await source();
        if (next === null) c.close();
        else c.enqueue(next);
      },
      cancel() {
        state.cancelled = true;
      },
    },
    { highWaterMark: 0 },
  );
  const writable = new WritableStream({
    write(chunk) {
      state.writes.push(Uint8Array.from(chunk));
    },
    close() {
      state.writerClosed = true;
    },
  });
  const raw = {
    readable,
    writable,
    opened: Promise.resolve({}),
    closed,
    close: async () => {
      state.rawClosed = true;
      resolveClosed();
      try {
        ctrl.close();
      } catch {
        /* already closed */
      }
    },
    startTls() {
      throw new TypeError("raw");
    },
  };
  state.send = (bytes) => ctrl.enqueue(Uint8Array.from(bytes));
  state.end = () => ctrl.close();
  state.sent = () => state.writes.flatMap((w) => [...w]);
  return { connect: createConnect(() => raw), state };
}

const READY = [1, 0, 0];
const CLOSED = [3, 0, 0];
const frame = (s) => [...encodeDataFrames(text(s))];
const tick = () => new Promise((resolve) => setTimeout(resolve, 10));

/**
 * Opens a STARTTLS socket on a scripted relay and reads the go-ahead.
 *
 * @param {Array<number>} greeting - Raw bytes the relay sends first.
 * @returns {Promise<{ plain: object, state: object, reader: object }>} The plain socket.
 */
async function toGoAhead(greeting = frame("220 go\r\n")) {
  const { connect, state } = scriptedRelay();
  const plain = connect(
    { hostname: "mail.example.com", port: 587 },
    { secureTransport: "starttls" },
  );
  state.send(greeting);
  const reader = plain.readable.getReader();
  assert.equal(decode((await reader.read()).value), "220 go\r\n");
  reader.releaseLock();
  return { plain, state };
}

await test("plaintext the plugin did not read fails the upgrade", async () => {
  // The go-ahead and an injected line arrive in one read: the plugin read
  // one frame, so the second is still buffered when it upgrades.
  const { plain, state } = await toGoAhead([...frame("220 go\r\n"), ...frame("250 evil\r\n")]);
  const secure = plain.startTls();
  await assert.rejects(secure.opened, /did not read before TLS/);
  await assert.rejects(secure.readable.getReader().read(), /did not read before TLS/);
  assert.ok(state.rawClosed);
  assert.deepEqual(state.sent(), [], "no start frame went out");
});

for (const [name, chunks] of [
  ["coalesced with TLS ready", [[...frame("250 evil\r\n"), ...READY]]],
  ["fragmented", [frame("250 evil\r\n").slice(0, 4), frame("250 evil\r\n").slice(4), READY]],
  ["a partial frame", [frame("250 evil\r\n").slice(0, 2), frame("250 evil\r\n").slice(2), READY]],
]) {
  await test(`data before TLS ready fails the upgrade (${name})`, async () => {
    const { plain, state } = await toGoAhead();
    const secure = plain.startTls();
    const sr = secure.readable.getReader();
    const pending = sr.read();
    await tick();
    for (const chunk of chunks) state.send(chunk);
    await assert.rejects(secure.opened, /sent data while TLS was starting/);
    await assert.rejects(pending, /sent data while TLS was starting/);
    assert.ok(state.rawClosed);
  });
}

await test("TLS ready and the first secure data in one read both arrive", async () => {
  const { plain, state } = await toGoAhead();
  const secure = plain.startTls();
  await tick();
  state.send([...READY, ...frame("250 secure\r\n")]);
  await secure.opened;
  assert.equal(decode((await secure.readable.getReader().read()).value), "250 secure\r\n");
});

await test("secure writes wait for TLS ready and never precede the start frame", async () => {
  const { plain, state } = await toGoAhead();
  const plainWriter = plain.writable.getWriter();
  // A write still queued when the upgrade starts either went out before the
  // start frame or is refused; it never follows the start frame.
  const early = plainWriter.write(text("STARTTLS\r\n")).catch(() => undefined);
  const secure = plain.startTls();
  const late = plainWriter.write(text("leak\r\n"));
  late.catch(() => undefined);
  const sw = secure.writable.getWriter();
  const queued = sw.write(text("EHLO\r\n"));
  await tick();
  await early;
  await assert.rejects(late, TypeError);
  const before = state.sent();
  const start = before.lastIndexOf(1);
  assert.deepEqual(before.slice(start), [1, 0, 0], "nothing after the start frame yet");
  assert.ok(!decode(Uint8Array.from(before)).includes("leak"));
  state.send(READY);
  await queued;
  assert.deepEqual(state.sent().slice(start + 3), frame("EHLO\r\n"));
});

await test("an upgrade with a plain read still waiting settles", async () => {
  // TypeScript sends the start frame at once, so a read waiting on the
  // silent server cannot hold the upgrade back; the read ends with it.
  const { plain, state } = await toGoAhead();
  const reader = plain.readable.getReader();
  const pending = reader.read();
  await tick();
  const secure = plain.startTls();
  await tick();
  assert.deepEqual(state.sent().slice(-3), [1, 0, 0], "the start frame went out");
  state.send(READY);
  await secure.opened;
  assert.equal((await pending).done, true);
});

await test("TLS closed ends secure reads cleanly; a cut session fails them", async () => {
  for (const [ending, clean] of [
    [CLOSED, true],
    [[], false],
  ]) {
    const { plain, state } = await toGoAhead();
    const secure = plain.startTls();
    await tick();
    state.send([...READY, ...frame("250 reply\r\n"), ...ending]);
    state.end();
    const reader = secure.readable.getReader();
    assert.equal(decode((await reader.read()).value), "250 reply\r\n");
    if (clean) assert.equal((await reader.read()).done, true);
    else await assert.rejects(reader.read(), /without close_notify; the reply may be truncated/);
  }
});

await test("the testkit server ends TLS cleanly on close and can cut instead", async () => {
  for (const cut of [false, true]) {
    const connect = createTestConnect({
      async serve(conn) {
        await conn.waitForTls();
        await conn.write("bye\n");
        if (cut) await conn.cut();
      },
    });
    const socket = connect("db.example.com:5432", { secureTransport: "on" });
    await socket.opened;
    const reader = socket.readable.getReader();
    assert.equal(decode((await reader.read()).value), "bye\n");
    if (cut) await assert.rejects(reader.read(), /truncated/);
    else assert.equal((await reader.read()).done, true);
  }
});

await test("the end of the connection before TLS ready fails the upgrade", async () => {
  const { plain, state } = await toGoAhead();
  const secure = plain.startTls();
  await tick();
  state.end();
  await assert.rejects(secure.opened, /closed before TLS was ready/);
});

await test("closing during the handshake rejects opened and closes the connection", async () => {
  const { plain, state } = await toGoAhead();
  const secure = plain.startTls();
  await secure.close();
  await assert.rejects(secure.opened, /closed before TLS was ready/);
  assert.ok(state.rawClosed);
});

await test("a reader that does not read holds the relay back", async () => {
  let made = 0;
  const { connect, state } = scriptedRelay(async () => {
    made += 1;
    return encodeDataFrames(new Uint8Array(1024).fill(made % 256));
  });
  const socket = connect(
    { hostname: "bulk.example.com", port: 9 },
    { secureTransport: "starttls" },
  );
  await socket.opened;
  await tick();
  assert.equal(state.pulls, 0, "nothing read without a reader");
  const reader = socket.readable.getReader();
  for (let i = 0; i < 3; i++) await reader.read();
  await tick();
  assert.ok(state.pulls <= 4, `pulled ${state.pulls} times for 3 reads`);
  await reader.cancel("done");
  assert.ok(state.cancelled);
});

await test("closing the writable half-closes, and a stale socket's close does nothing", async () => {
  const { plain, state } = await toGoAhead();
  const secure = plain.startTls();
  await tick();
  state.send(READY);
  await secure.opened;
  // The spent plain socket: closing it, its writable, or aborting does nothing.
  await plain.close();
  await plain.writable.close();
  assert.ok(!state.rawClosed && !state.writerClosed);
  const sw = secure.writable.getWriter();
  await sw.write(text("QUIT\r\n"));
  await sw.close();
  assert.ok(state.writerClosed, "the relay sees the plugin's EOF");
  assert.ok(!state.rawClosed);
  state.send([...frame("221 bye\r\n"), ...CLOSED]);
  const sr = secure.readable.getReader();
  assert.equal(decode((await sr.read()).value), "221 bye\r\n");
  state.end();
  assert.equal((await sr.read()).done, true, "TLS closed is a clean end");
  await secure.close();
  assert.ok(state.rawClosed);
});

await test("aborting the writable closes the connection", async () => {
  const { connect, state } = scriptedRelay();
  const socket = connect({ hostname: "a.example.com", port: 1 }, { secureTransport: "starttls" });
  await socket.writable.abort(new Error("stop"));
  assert.ok(state.rawClosed);
});

await test("random relay answers to an upgrade match the state machine's rules", async () => {
  let seed = 11;
  const rand = (n) => {
    seed = (seed * 1103515245 + 12345) % 2 ** 31;
    return seed % n;
  };
  for (let round = 0; round < 300; round++) {
    const kinds = ["data", "ready", "failed", "closed"];
    const events = Array.from({ length: rand(6) }, () => kinds[rand(4)]);
    const bytes = events.flatMap((kind, i) =>
      kind === "data"
        ? frame(`d${i}`)
        : kind === "ready"
          ? READY
          : kind === "closed"
            ? CLOSED
            : [2, 0, 1, 120],
    );
    // Oracle: the first answer decides the upgrade; after ready, data
    // frames are the secure stream. TLS closed ends it cleanly; another
    // answer (unasked) or the transport ending first is an error.
    const first = events[0];
    const want = [];
    let tail = "error";
    if (first === "ready") {
      for (let i = 1; i < events.length; i++) {
        if (events[i] === "closed") {
          tail = "end";
          break;
        }
        if (events[i] !== "data") break;
        want.push(`d${i}`);
      }
    }
    const { plain, state } = await toGoAhead();
    const secure = plain.startTls();
    const opened = secure.opened.then(
      () => "ok",
      (err) => String(err),
    );
    for (let i = 0; i < bytes.length;) {
      const n = 1 + rand(4);
      state.send(bytes.slice(i, i + n));
      i += n;
    }
    state.end();
    const outcome = await opened;
    const label = JSON.stringify(events);
    if (first === "ready") {
      assert.equal(outcome, "ok", label);
      const reader = secure.readable.getReader();
      const got = [];
      let err = null;
      for (;;) {
        try {
          const { value, done } = await reader.read();
          if (done) break;
          got.push(decode(value));
        } catch (e) {
          err = e;
          break;
        }
      }
      assert.equal(got.join(""), want.join(""), label);
      assert.equal(err !== null, tail === "error", label);
    } else if (first === "data") {
      assert.match(outcome, /sent data while TLS was starting/, label);
    } else if (first === "failed") {
      assert.match(outcome, /TLS handshake failed/, label);
    } else if (first === "closed") {
      assert.match(outcome, /TLS closed unasked/, label);
    } else {
      assert.match(outcome, /closed before TLS was ready/, label);
    }
  }
});

await test("the frame codec matches the relay's layout", async () => {
  assert.deepEqual([...encodeStartTlsFrame()], [1, 0, 0]);
  assert.deepEqual([...encodeDataFrames(text("hi"))], [0, 0, 2, 104, 105]);
  assert.equal(encodeDataFrames(new Uint8Array(0)).length, 0);
  const d = new RelayFrameDecoder();
  d.push(Uint8Array.of(0, 0, 2, 104));
  assert.equal(d.next(), null);
  d.push(Uint8Array.of(105, 1, 0, 0, 2, 0, 2, 110, 111, 3, 0, 0));
  assert.deepEqual(d.next(), { kind: "data", bytes: Uint8Array.of(104, 105) });
  assert.deepEqual(d.next(), { kind: "tlsReady" });
  assert.deepEqual(d.next(), { kind: "tlsFailed", reason: "no" });
  assert.deepEqual(d.next(), { kind: "tlsClosed" });
  assert.equal(d.next(), null);
  // A frame delivered a byte at a time arrives whole.
  const big = encodeDataFrames(new Uint8Array(MAX_TCP_FRAME_PAYLOAD).fill(7));
  const slow = new RelayFrameDecoder();
  for (let i = 0; i < big.length; i++) {
    slow.push(big.subarray(i, i + 1));
    if (i < big.length - 1) assert.equal(slow.next(), null);
  }
  assert.equal(slow.next().bytes.length, MAX_TCP_FRAME_PAYLOAD);
  assert.equal(slow.buffered, 0);
  for (const bad of [
    [0, 0, 0],
    [0, 0x40, 0x01],
    [1, 0, 1],
    [2, 0x02, 0x01],
    [3, 0, 1],
    [4, 0, 0],
  ]) {
    const decoder = new RelayFrameDecoder();
    decoder.push(Uint8Array.from(bad));
    assert.throws(() => decoder.next(), TypeError, JSON.stringify(bad));
  }
});

await test("random frame streams decode like an independent reading", async () => {
  let seed = 7;
  const rand = (n) => {
    seed = (seed * 1103515245 + 12345) % 2 ** 31;
    return seed % n;
  };
  for (let round = 0; round < 3000; round++) {
    const bytes = Uint8Array.from({ length: rand(40) }, () =>
      rand(4) === 0 ? rand(256) : [0, 1, 2, 0, 0, 3, 4][rand(7)],
    );
    // Reference: whole-buffer reading of the documented layout.
    const expected = [];
    let error = false;
    let at = 0;
    while (bytes.length - at >= 3) {
      const kind = bytes[at];
      const len = (bytes[at + 1] << 8) | bytes[at + 2];
      const ok =
        (kind === 0 && len >= 1 && len <= 16384) ||
        (kind === 1 && len === 0) ||
        (kind === 2 && len <= 512) ||
        (kind === 3 && len === 0);
      if (!ok) {
        error = true;
        break;
      }
      if (bytes.length - at - 3 < len) break;
      expected.push([kind, [...bytes.slice(at + 3, at + 3 + len)]]);
      at += 3 + len;
    }
    const decoder = new RelayFrameDecoder();
    const got = [];
    let threw = false;
    const step = 1 + rand(5);
    outer: for (let i = 0; i < bytes.length; i += step) {
      decoder.push(bytes.slice(i, i + step));
      for (;;) {
        let frame;
        try {
          frame = decoder.next();
        } catch {
          threw = true;
          break outer;
        }
        if (!frame) break;
        if (frame.kind === "data") got.push([0, [...frame.bytes]]);
        else if (frame.kind === "tlsReady") got.push([1, []]);
        else if (frame.kind === "tlsClosed") got.push([3, []]);
        else got.push([2, [...text(frame.reason)]]);
      }
    }
    assert.equal(threw, error, JSON.stringify([...bytes]));
    // A failure reason is decoded as text, so compare kinds and data only.
    assert.deepEqual(
      got.map(([k, b]) => (k === 2 ? [2] : [k, b])),
      expected.map(([k, b]) => (k === 2 ? [2] : [k, b])),
    );
  }
});

console.log(`${tests} tcp tests passed`);
