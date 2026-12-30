/**
 * A scripted SMTP server for the SDK test kit's `connect()`, shared by the
 * client and notifier tests.
 */

import type { TestTcpConnection } from "@bookclerk/plugin-sdk/testkit";

/** How the scripted server behaves. */
export interface ServerScript {
  /** Offer STARTTLS in the first EHLO and accept it. */
  readonly starttls?: boolean;
  /** Offer AUTH PLAIN once TLS is up (or always, for implicit TLS). */
  readonly auth?: boolean;
  /** Wait for implicit TLS before the greeting. */
  readonly implicitTls?: boolean;
  /** The reply to the final `.`; default `250 queued`; `null` drops the connection instead. */
  readonly accept?: string | null;
  /** Offer DSN. */
  readonly dsn?: boolean;
  /** The reply to `RCPT TO` for an address; `250 ok` for the others. */
  readonly rcpt?: Readonly<Record<string, string>>;
}

/** What the server saw: commands (trimmed) and the message lines. */
export interface Seen {
  /** Commands in order, without their line end. */
  readonly commands: string[];
  /** The DATA lines, line ends included, up to and including `.`. */
  readonly data: string[];
  /** Whether each command arrived over TLS. */
  readonly tls: boolean[];
}

/**
 * Runs one accepting session on `conn`.
 *
 * @param conn - The server side of the connection.
 * @param script - How to behave.
 * @param seen - Filled in as commands arrive.
 */
export async function accepting(
  conn: TestTcpConnection,
  script: ServerScript,
  seen: Seen,
): Promise<void> {
  if (script.implicitTls) await conn.waitForTls();
  await conn.write("220 mx.example.com ready\r\n");
  let inData = false;
  for (;;) {
    const line = await conn.readLine();
    if (line === null) return;
    if (inData) {
      seen.data.push(line);
      if (line === ".\r\n") {
        inData = false;
        if (script.accept === null) {
          await conn.close();
          return;
        }
        await conn.write(`${script.accept ?? "250 queued"}\r\n`);
      }
      continue;
    }
    seen.commands.push(line.replace(/\r?\n$/, ""));
    seen.tls.push(conn.tls);
    const verb = line.split(/\s/)[0]!.toUpperCase();
    if (verb === "EHLO") {
      const caps = ["250-mx.example.com", "250-SIZE 10000000"];
      if (script.starttls && !conn.tls) caps.push("250-STARTTLS");
      if (script.auth && (conn.tls || !script.starttls)) caps.push("250-AUTH PLAIN LOGIN");
      if (script.dsn) caps.push("250-DSN");
      caps.push("250 8BITMIME");
      await conn.write(`${caps.join("\r\n")}\r\n`);
    } else if (verb === "STARTTLS") {
      await conn.write("220 go ahead\r\n");
      await conn.waitForTls();
    } else if (verb === "AUTH") {
      await conn.write("235 ok\r\n");
    } else if (verb === "RCPT") {
      const address = /<([^>]*)>/.exec(line)?.[1] ?? "";
      await conn.write(`${script.rcpt?.[address] ?? "250 ok"}\r\n`);
    } else if (verb === "DATA") {
      inData = true;
      await conn.write("354 go\r\n");
    } else if (verb === "QUIT") {
      await conn.write("221 bye\r\n");
      return;
    } else {
      await conn.write("250 ok\r\n");
    }
  }
}

/**
 * An empty record.
 *
 * @returns Nothing seen yet.
 */
export function seen(): Seen {
  return { commands: [], data: [], tls: [] };
}

/**
 * Decodes quoted-printable text.
 *
 * @param text - Encoded text.
 * @returns The decoded string.
 */
export function decodeQp(text: string): string {
  const joined = text.replace(/=\r\n/g, "");
  const bytes: number[] = [];
  for (let i = 0; i < joined.length; i += 1) {
    const c = joined[i]!;
    if (c === "=" && /^[0-9A-F]{2}$/.test(joined.slice(i + 1, i + 3))) {
      bytes.push(parseInt(joined.slice(i + 1, i + 3), 16));
      i += 2;
    } else {
      bytes.push(c.charCodeAt(0));
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}
