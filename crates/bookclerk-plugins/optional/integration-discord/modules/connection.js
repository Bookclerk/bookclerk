/**
 * The connection to the hosted bot: registering this library once, and
 * opening the one WebSocket the host then holds while the plugin sleeps.
 */
import { PING, PONG, PROTOCOL, write } from "./frames.js";
import { headerOf } from "./store.js";
/** Host of the hosted bot. */
export const BOT_HOST = "discord.bookclerk.app";
/** Bytes of the library's secret. */
const SECRET_BYTES = 32;
/** Longest reply to a registration that is read, in UTF-16 code units. */
const MAX_REPLY = 1024;
/** Time between heartbeats, in milliseconds. */
export const HEARTBEAT_MS = 5 * 60_000;
/**
 * Bytes as unpadded base64url.
 *
 * @param bytes - The bytes.
 * @returns The text.
 */
export function base64url(bytes) {
    return btoa(String.fromCharCode(...bytes))
        .replaceAll("+", "-")
        .replaceAll("/", "_")
        .replace(/=+$/, "");
}
/**
 * SHA-256 of a text's UTF-8 bytes, as unpadded base64url.
 *
 * @param text - The text.
 * @returns The digest.
 */
export async function sha256(text) {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
    return base64url(new Uint8Array(digest));
}
/**
 * Reads the bot's reply to a registration.
 *
 * @param body - The reply's text.
 * @returns The library's id, or `undefined` for anything else.
 */
export function parseRegistered(body) {
    if (body.length > MAX_REPLY)
        return undefined;
    let json;
    try {
        json = JSON.parse(body);
    }
    catch {
        return undefined;
    }
    const id = json?.id;
    return typeof id === "string" && /^[A-Za-z0-9_-]{22}$/.test(id) ? id : undefined;
}
/**
 * Registers the library. Only the secret's hash leaves it.
 *
 * @param line - How to reach the bot.
 * @returns The sign-in, kept.
 * @throws {Error} When the bot refuses or cannot be reached.
 */
async function register(line) {
    const secret = base64url(crypto.getRandomValues(new Uint8Array(SECRET_BYTES)));
    const response = await line.fetch(`https://${BOT_HOST}/v1/libraries`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name: line.name, secretHash: await sha256(secret) }),
        redirect: "manual",
    });
    const body = await response.text();
    const library = response.status === 201 ? parseRegistered(body) : undefined;
    if (library === undefined)
        throw new Error(`the bot did not register this library (HTTP ${String(response.status)})`);
    return line.store.keepSignIn({ library, secret });
}
/**
 * Whether the bot does not know this library any more. The host reports a
 * refused socket only in words.
 *
 * @param error - What `connect` threw.
 * @returns True for the bot's 401.
 */
function isUnknown(error) {
    return error instanceof Error && /\bHTTP 401$/.test(error.message);
}
/**
 * Opens the socket.
 *
 * @param line - How to reach the bot.
 * @param signIn - The library's sign-in.
 * @returns The socket, with its heartbeat set and the library's name sent.
 * @throws The host's error when it cannot be opened.
 */
async function open(line, signIn) {
    const socket = await line.sockets.connect(`wss://${BOT_HOST}/v1/connect`, {
        protocols: [PROTOCOL],
        headers: { Authorization: headerOf(signIn) },
    });
    try {
        await socket.setHeartbeat({ intervalMs: HEARTBEAT_MS, message: PING, acks: [PONG] });
        await socket.send(write({ type: "hello", name: line.name }));
    }
    catch (error) {
        // Without its heartbeat a dead connection would look open for good.
        await socket.close(1011, "not set up");
        throw error;
    }
    return socket;
}
/**
 * The open socket, or a new one. A library the bot has forgotten, because
 * it was away for half a year, registers again.
 *
 * @param line - How to reach the bot.
 * @returns The socket.
 * @throws When the bot cannot be reached or refuses.
 */
export async function connected(line) {
    const held = (await line.sockets.getWebSockets()).at(-1);
    if (held !== undefined)
        return held;
    const signIn = (await line.store.signIn()) ?? (await register(line));
    try {
        return await open(line, signIn);
    }
    catch (error) {
        if (!isUnknown(error))
            throw error;
        await line.store.dropSignIn(signIn.library);
        return open(line, await register(line));
    }
}
