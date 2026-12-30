/**
 * The client against the SDK test kit's `connect()`: a scripted server
 * behind a fake of the host's egress relay, so `startTls()` and implicit
 * TLS run as they would on a host.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import { createTestConnect, type TestTcpConnection } from "@bookclerk/plugin-sdk/testkit";
import type { TcpConnect } from "@bookclerk/plugin-sdk/workerd";
import { MAX_BUFFERED_BYTES, SESSION_TIMEOUT_MS, converse, refused } from "../src/client.ts";
import { Session, SmtpFailure, type Security } from "../src/smtp.ts";
import { accepting, seen } from "./server.ts";

/** The server every test dials. */
const SERVER = { hostname: "smtp.example.com", port: 587 };

/**
 * A session for one message to one recipient.
 *
 * @param security - Connection security.
 * @param signIn - Whether to sign in.
 * @returns The session.
 */
function session(security: Security, signIn = false): Session {
  return new Session({
    security,
    heloName: "example.com",
    credentials: signIn ? { username: "user", password: "s3cret-pass" } : undefined,
    from: "from@example.com",
    recipients: ["to@example.com"],
    message: "Subject: x\r\n\r\n.dot\r\nbody\r\n",
  });
}

/**
 * Runs `f` and returns the failure it throws.
 *
 * @param f - The call.
 * @returns The failure.
 */
async function failure(f: () => Promise<unknown>): Promise<SmtpFailure> {
  try {
    await f();
  } catch (err) {
    assert.ok(err instanceof SmtpFailure, String(err));
    return err;
  }
  assert.fail("expected a failure");
}

test("a STARTTLS submission upgrades, says EHLO again and only then signs in", async () => {
  const s = seen();
  const connect = createTestConnect({
    serve: (conn) => accepting(conn, { starttls: true, auth: true }, s),
  });
  await converse(connect, SERVER, "starttls", session("starttls", true), 1000);
  assert.deepEqual(connect.dials, [{ hostname: "smtp.example.com", port: 587, tunnel: "framed" }]);
  assert.deepEqual(
    s.commands.map((c) => c.split(" ")[0]),
    ["EHLO", "STARTTLS", "EHLO", "AUTH", "MAIL", "RCPT", "DATA", "QUIT"],
  );
  // Nothing after STARTTLS goes in the clear, the password above all.
  assert.deepEqual(s.tls, [false, false, true, true, true, true, true, true]);
  assert.equal(s.data.join(""), "Subject: x\r\n\r\n..dot\r\nbody\r\n.\r\n");
});

test("implicit TLS asks the relay for TLS from the first byte", async () => {
  const s = seen();
  const connect = createTestConnect({
    serve: (conn) => accepting(conn, { implicitTls: true, auth: true }, s),
  });
  await converse(
    connect,
    { hostname: "smtp.example.com", port: 465 },
    "tls",
    session("tls", true),
    1000,
  );
  assert.equal(connect.dials[0]!.tunnel, "framed");
  assert.equal(s.commands[0], "EHLO example.com");
  assert.ok(s.commands.some((c) => c.startsWith("AUTH PLAIN ")));
  assert.ok(s.tls.every(Boolean));
});

test("an unauthenticated plaintext relay sends without TLS", async () => {
  const s = seen();
  const connect = createTestConnect({ serve: (conn) => accepting(conn, {}, s) });
  await converse(connect, { hostname: "relay.internal", port: 25 }, "none", session("none"), 1000);
  assert.deepEqual(connect.dials, [{ hostname: "relay.internal", port: 25, tunnel: "off" }]);
  assert.ok(s.commands.some((c) => c.startsWith("MAIL FROM:<from@example.com> SIZE=")));
});

test("a server that does not offer STARTTLS is refused before anything is sent", async () => {
  const s = seen();
  const connect = createTestConnect({ serve: (conn) => accepting(conn, { auth: true }, s) });
  const err = await failure(() =>
    converse(connect, SERVER, "starttls", session("starttls", true), 1000),
  );
  assert.equal(err.code, "invalid_params");
  assert.match(err.message, /STARTTLS/);
  assert.ok(!s.commands.some((c) => c.startsWith("AUTH")));
});

test("a certificate the relay rejects fails the upgrade", async () => {
  const s = seen();
  const connect = createTestConnect({
    serve: (conn) => accepting(conn, { starttls: true, auth: true }, s),
    tlsFailure: () => "invalid peer certificate: UnknownIssuer",
  });
  const err = await failure(() =>
    converse(connect, SERVER, "starttls", session("starttls", true), 1000),
  );
  assert.equal(err.code, "unavailable");
  assert.match(err.message, /TLS handshake/);
  assert.ok(!s.commands.some((c) => c.startsWith("AUTH")));
});

test("data sent before TLS is refused", async () => {
  const connect = createTestConnect({
    serve: async (conn: TestTcpConnection) => {
      await conn.write("220 mx\r\n");
      await conn.readLine();
      await conn.write("250-mx\r\n250 STARTTLS\r\n");
      await conn.readLine();
      // A meddler's injected command rides along with the 220.
      await conn.write("220 go\r\n250 injected\r\n");
      await conn.readLine();
    },
  });
  const err = await failure(() => converse(connect, SERVER, "starttls", session("starttls"), 1000));
  assert.match(err.message, /before TLS/);
});

test("a certificate the relay rejects fails implicit TLS before anything is sent", async () => {
  const s = seen();
  const connect = createTestConnect({
    serve: (conn) => accepting(conn, { implicitTls: true, auth: true }, s),
    tlsFailure: () => "invalid peer certificate: NotValidForName",
  });
  const err = await failure(() => converse(connect, SERVER, "tls", session("tls", true), 1000));
  assert.match(err.message, /TLS handshake/);
  assert.deepEqual(s.commands, []);
});

test("a refused grant names the grant", async () => {
  const connect = createTestConnect({ serve: () => undefined, allows: () => false });
  const err = await failure(() => converse(connect, SERVER, "starttls", session("starttls"), 1000));
  assert.equal(err.code, "network_not_granted");
  assert.equal(refused(new Error("boom")).code, "unavailable");
  assert.match(refused(new Error("certificate expired")).message, /TLS handshake/);
  assert.equal(refused("network_not_granted: x").code, "network_not_granted");
});

test("a dial that throws is unavailable", async () => {
  const connect = (() => {
    throw new Error("no route");
  }) as never;
  const err = await failure(() => converse(connect, SERVER, "none", session("none"), 1000));
  assert.equal(err.code, "unavailable");
});

test("a closed connection, a flood and a silent server are reported", async () => {
  const closed = createTestConnect({
    serve: async (conn) => {
      await conn.write("220 mx\r\n");
      await conn.close();
    },
  });
  assert.match(
    (await failure(() => converse(closed, SERVER, "none", session("none"), 1000))).message,
    /closed the connection/,
  );

  const flood = createTestConnect({
    serve: async (conn) => {
      await conn.write(
        `220-${"x".repeat(1000)}\r\n`.repeat(Math.ceil(MAX_BUFFERED_BYTES / 1000) + 2),
      );
    },
  });
  const err = await failure(() => converse(flood, SERVER, "none", session("none"), 1000));
  assert.equal(err.code, "unavailable");

  const silent = createTestConnect({
    serve: async (conn) => {
      await conn.read();
    },
  });
  assert.match(
    (await failure(() => converse(silent, SERVER, "none", session("none"), 20))).message,
    /in time/,
  );
});

test("a cut TLS session is a failed connection, not a success", async () => {
  const connect = createTestConnect({
    serve: async (conn) => {
      await conn.write("220 mx\r\n");
      await conn.readLine();
      await conn.write("250-mx\r\n250 STARTTLS\r\n");
      await conn.readLine();
      await conn.write("220 go\r\n");
      await conn.waitForTls();
      await conn.readLine();
      await conn.cut();
    },
  });
  const err = await failure(() => converse(connect, SERVER, "starttls", session("starttls"), 1000));
  assert.equal(err.code, "unavailable");
});

test("a refusal after the message is the server's answer", async () => {
  const s = seen();
  const connect = createTestConnect({
    serve: (conn) => accepting(conn, { accept: "554 rejected as spam" }, s),
  });
  const err = await failure(() => converse(connect, SERVER, "none", session("none"), 1000));
  assert.equal(err.code, "invalid_params");
});

test("a lost answer to the whole message leaves its copies unknown", async () => {
  const s = seen();
  const connect = createTestConnect({ serve: (conn) => accepting(conn, { accept: null }, s) });
  const sent = session("none");
  await converse(connect, SERVER, "none", sent, 1000);
  assert.ok(sent.finished());
  assert.deepEqual(sent.results(), [
    { email: "to@example.com", state: "ambiguous", code: undefined },
  ]);
  assert.equal(s.data.at(-1), ".\r\n");
});

test("a connection lost while the message is written is a failure to retry", async () => {
  // Bytes the transport took say nothing about the message's end, so only a
  // write that finished leaves the copies unknown.
  const connect = createTestConnect({
    serve: async (conn) => {
      await conn.write("220 mx\r\n");
      for (let line = await conn.readLine(); line !== null; line = await conn.readLine()) {
        if (/^(EHLO|MAIL|RCPT)/.test(line)) await conn.write("250 ok\r\n");
        if (line === "DATA\r\n") {
          await conn.write("354 go\r\n");
          return;
        }
      }
    },
  });
  const failing: TcpConnect = (address, options) => {
    const socket = connect(address, options);
    const writer = socket.writable.getWriter();
    const writable = new WritableStream<Uint8Array>({
      async write(chunk) {
        if (new TextDecoder().decode(chunk).endsWith("\r\n.\r\n")) throw new Error("reset");
        await writer.write(chunk);
      },
    });
    return new Proxy(socket, {
      get: (target, key) => {
        if (key === "writable") return writable;
        const value: unknown = Reflect.get(target, key, target);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
  };
  const sent = session("none");
  const err = await failure(() => converse(failing, SERVER, "none", sent, 1000));
  assert.equal(err.code, "unavailable");
  assert.ok(!sent.finished());
});

test("a server that spends the session's time before the last answer still leaves an unknown one", async () => {
  // Each reply is well inside the limit; only the session as a whole is not.
  const connect = createTestConnect({
    serve: async (conn) => {
      await conn.write("220 mx\r\n");
      for (let line = await conn.readLine(); line !== null; line = await conn.readLine()) {
        if (line === ".\r\n") {
          await conn.readLine();
          return;
        }
        if (/^(EHLO|MAIL|RCPT|DATA)/.test(line)) await new Promise((done) => setTimeout(done, 100));
        if (/^(EHLO|MAIL|RCPT)/.test(line)) await conn.write("250 ok\r\n");
        if (line === "DATA\r\n") await conn.write("354 go\r\n");
      }
    },
  });
  const sent = session("none");
  const started = performance.now();
  await converse(connect, SERVER, "none", sent, 1000);
  assert.equal(sent.results()[0]?.state, "ambiguous");
  // Four slow replies and then a full limit of its own would be 1400 ms.
  assert.ok(performance.now() - started < 1300);
});

test("the session ends before the host's own limit on a send", () => {
  assert.ok(SESSION_TIMEOUT_MS <= 25_000);
});

test("a server silent after the message, or answering nonsense, is unknown too", async () => {
  for (const reply of ["", "hello\r\n", "354 more?\r\n"]) {
    const connect = createTestConnect({
      serve: async (conn) => {
        await conn.write("220 mx\r\n");
        for (let line = await conn.readLine(); line !== null; line = await conn.readLine()) {
          if (line === ".\r\n") {
            await conn.write(reply);
            await conn.readLine();
            return;
          }
          if (/^(EHLO|MAIL|RCPT)/.test(line)) await conn.write("250 ok\r\n");
          if (line === "DATA\r\n") await conn.write("354 go\r\n");
        }
      },
    });
    const sent = session("none");
    await converse(connect, SERVER, "none", sent, 50);
    assert.equal(sent.results()[0]?.state, "ambiguous", JSON.stringify(reply));
  }
});

test("a message the server puts off is a failure to retry, not an unknown one", async () => {
  const s = seen();
  const connect = createTestConnect({
    serve: (conn) => accepting(conn, { accept: "421 going down" }, s),
  });
  const err = await failure(() => converse(connect, SERVER, "none", session("none"), 1000));
  assert.equal(err.code, "unavailable");
});
