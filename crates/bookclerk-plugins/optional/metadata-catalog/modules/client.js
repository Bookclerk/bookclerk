/**
 * Requests to the catalog service: signing in and the read routes.
 *
 * `fetch` is passed in so the tests can answer it; in the isolate it is the
 * global `fetch`, which the host's egress gate limits to the host
 * `plugin.toml` declares. Like `protocol.ts`, this module names no SDK type.
 */
import { MAX_PREFIXES, ORIGIN, PATHS, ProviderFailure, SESSION_WORK_BITS, base64Url, catalogIdHex, hasLeadingZeros, parseRecords, parseTitleRecords, parseSearch, parseRows, parseSession, prefixOf, sessionText, } from "./protocol.js";
/** Longest a request may take before it is abandoned, in milliseconds. */
export const REQUEST_TIMEOUT_MS = 10_000;
/**
 * Largest answer read, in bytes: 50 prefixes hold a few thousand records of
 * a few hundred bytes each.
 */
export const MAX_BODY_BYTES = 16 * 1024 * 1024;
/**
 * Requests sent without waiting after a quiet time. With {@link SPACING_MS}
 * it keeps any minute under the 30 requests the service allows a key.
 */
export const BURST = 6;
/** Milliseconds between requests once a burst is used up. */
export const SPACING_MS = 2_500;
/** Longest a call waits for its turn before it is refused instead, in milliseconds. */
export const MAX_WAIT_MS = 10_000;
/** Milliseconds before a token's end at which it is no longer used. */
const TOKEN_MARGIN_MS = 60_000;
/**
 * Milliseconds after a failed sign-in before another is tried, so a catalog
 * that is down does not cost a second of hashing for every book asked about.
 */
export const SIGN_IN_PAUSE_MS = 60_000;
/** Longest pause asked for, in milliseconds. */
const MAX_PAUSE_MS = 3_600_000;
/** Pause when the catalog names none, in milliseconds. */
const DEFAULT_PAUSE_MS = 60_000;
/**
 * Reads a response body, stopping as soon as it passes `max` bytes.
 *
 * @param response - The response to read.
 * @param max - Most bytes accepted.
 * @returns The body, or `undefined` when it is larger than `max`.
 */
export async function readCapped(response, max) {
    const reader = response.body?.getReader();
    if (reader === undefined)
        return new Uint8Array();
    const chunks = [];
    let total = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done)
            break;
        total += value.byteLength;
        if (total > max) {
            await reader.cancel();
            return undefined;
        }
        chunks.push(value);
    }
    const out = new Uint8Array(total);
    let at = 0;
    for (const chunk of chunks) {
        out.set(chunk, at);
        at += chunk.byteLength;
    }
    return out;
}
/**
 * Milliseconds a `Retry-After` header asks to wait.
 *
 * @param header - The header's value, a number of seconds.
 * @returns At most an hour; a minute when the header is absent or unusable.
 */
export function pauseMs(header) {
    if (header === null || !/^\d{1,9}$/.test(header.trim()))
        return DEFAULT_PAUSE_MS;
    return Math.min(Number(header) * 1000, MAX_PAUSE_MS);
}
export async function proof(text, workBits, tries = Infinity, first = 0) {
    const encoder = new TextEncoder();
    for (let nonce = first; nonce < first + tries; nonce++) {
        const bytes = encoder.encode(text(nonce));
        const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
        if (hasLeadingZeros(digest, workBits))
            return { nonce, text: bytes };
    }
    return undefined;
}
/**
 * Makes a key pair and signs a sign-in request with it.
 *
 * The key pair is new for every sign-in and kept nowhere: reading needs no
 * standing, so nothing ties one hour's lookups to the next hour's and the
 * plugin has no secret to store.
 *
 * @param url - The sign-in route's address.
 * @param at - Current time, whole seconds since the Unix epoch.
 * @param workBits - Leading zero bits the hash needs.
 * @returns The request body.
 */
export async function sessionBody(url, at, workBits) {
    const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, false, [
        "sign",
        "verify",
    ]));
    const raw = (await crypto.subtle.exportKey("raw", pair.publicKey));
    const key = base64Url(new Uint8Array(raw));
    const { nonce, text } = await proof((n) => sessionText(url, key, at, n), workBits);
    const sig = await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, text);
    return JSON.stringify({ v: 1, key, at, nonce, sig: base64Url(new Uint8Array(sig)) });
}
/** A signed-in connection to the catalog. One lives as long as the isolate. */
export class CatalogClient {
    /** How to reach the catalog. */
    options;
    /**
     * The token in use. Only plain values are kept between calls, since an
     * isolate may not share a pending request between two of them.
     */
    session;
    /** The last sign-in's failure, and until when it answers for the next. */
    failed;
    /** When the last request's turn ends if they are {@link SPACING_MS} apart. */
    busyUntil = 0;
    /**
     * Creates a client; it signs in when it first asks something.
     *
     * @param options - How to reach the catalog.
     */
    constructor(options) {
        this.options = options;
    }
    /**
     * Current time.
     *
     * @returns Milliseconds since the Unix epoch.
     */
    now() {
        return (this.options.now ?? Date.now)();
    }
    /**
     * Sends one POST.
     *
     * @param path - The route.
     * @param body - JSON text.
     * @param token - Bearer token, if any.
     * @returns The response, whatever its status.
     * @throws {ProviderFailure} `unavailable` when the request fails or times out.
     */
    async send(path, body, token, titles = false) {
        try {
            return await this.options.fetch(`${ORIGIN}${path}`, {
                method: "POST",
                headers: {
                    accept: "application/json",
                    ...(titles ? { "x-catalog-view": "titles" } : {}),
                    "content-type": "application/json",
                    ...(token === undefined ? {} : { authorization: `Bearer ${token}` }),
                },
                body,
                // The service never redirects, and a token must not follow one.
                redirect: "manual",
                signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
            });
        }
        catch (err) {
            const reason = err instanceof Error ? err.message : String(err);
            throw new ProviderFailure("unavailable", `Catalog request failed: ${reason}`);
        }
    }
    /**
     * Reads a successful answer as JSON.
     *
     * @param response - The response.
     * @returns The parsed body.
     * @throws {ProviderFailure} `rate_limited` on HTTP 429, `unavailable` on
     *   any other error status or a body that is too large or not JSON.
     */
    async read(response) {
        if (response.status === 429) {
            throw new ProviderFailure("rate_limited", "The catalog asked for fewer requests (HTTP 429)", pauseMs(response.headers.get("retry-after")));
        }
        if (response.status !== 200)
            throw new ProviderFailure("unavailable", `The catalog answered HTTP ${response.status}`);
        let bytes;
        try {
            bytes = await readCapped(response, MAX_BODY_BYTES);
        }
        catch (err) {
            const reason = err instanceof Error ? err.message : String(err);
            throw new ProviderFailure("unavailable", `The catalog's answer failed: ${reason}`);
        }
        if (bytes === undefined)
            throw new ProviderFailure("unavailable", "The catalog sent an answer that is too large");
        try {
            return JSON.parse(new TextDecoder().decode(bytes));
        }
        catch {
            throw new ProviderFailure("unavailable", "The catalog sent an answer that is not JSON");
        }
    }
    /**
     * The token to use, signing in when there is none or it is about to end.
     *
     * @returns The token.
     * @throws {ProviderFailure} When signing in fails, or failed less than a
     *   minute ago.
     */
    async token() {
        if (this.session !== undefined && this.now() < this.session.until)
            return this.session.token;
        if (this.failed !== undefined && this.now() < this.failed.until)
            throw this.failed.failure;
        try {
            const { token, seconds } = await this.signIn();
            this.failed = undefined;
            this.session = { token, until: this.now() + seconds * 1000 - TOKEN_MARGIN_MS };
            return token;
        }
        catch (err) {
            if (err instanceof ProviderFailure)
                this.failed = { failure: err, until: this.now() + (err.retryAfterMs ?? SIGN_IN_PAUSE_MS) };
            throw err;
        }
    }
    /**
     * Signs in.
     *
     * @returns The new token and its life.
     * @throws {ProviderFailure} When the request fails or is refused.
     */
    async signIn() {
        const body = await sessionBody(`${ORIGIN}${PATHS.session}`, Math.floor(this.now() / 1000), this.options.workBits ?? SESSION_WORK_BITS);
        const response = await this.send(PATHS.session, body);
        if (response.status === 403)
            throw new ProviderFailure("unavailable", "The catalog refused the sign-in; check that this machine's clock is right");
        return parseSession(await this.read(response));
    }
    /**
     * Waits for this request's turn, so a library filling in many books
     * stays under the service's rate instead of losing answers to HTTP 429.
     *
     * @throws {ProviderFailure} `rate_limited` when the turn is more than
     *   {@link MAX_WAIT_MS} away.
     */
    async turn() {
        const now = this.now();
        const busyUntil = Math.max(this.busyUntil, now) + SPACING_MS;
        const wait = busyUntil - now - BURST * SPACING_MS;
        if (wait > MAX_WAIT_MS)
            throw new ProviderFailure("rate_limited", "Too many lookups are waiting", wait);
        this.busyUntil = busyUntil;
        if (wait <= 0)
            return;
        const sleep = this.options.sleep ?? ((ms) => new Promise((done) => setTimeout(done, ms)));
        await sleep(wait);
    }
    /**
     * Asks a read route, signing in again once when it refuses the token.
     *
     * @param path - The route.
     * @param prefixes - 1 to {@link MAX_PREFIXES} prefixes.
     * @returns The parsed body.
     * @throws {ProviderFailure} When a request fails.
     */
    async ask(path, prefixes, titles = false) {
        return this.post(path, JSON.stringify({ prefixes }), titles);
    }
    /**
     * Send only an explicitly entered global query. Metadata refreshes never call this.
     *
     * @param text - Text supplied to the catalog command.
     * @param limit - Maximum number of results.
     * @returns Checked results in rank order.
     */
    async search(text, limit) {
        return parseSearch(await this.post(PATHS.search, JSON.stringify({ text, limit })), limit);
    }
    /** Apply the same sign-in, pacing and single token refresh to each read route. */
    async post(path, body, titles = false) {
        await this.turn();
        let response = await this.send(path, body, await this.token(), titles);
        if (response.status === 401) {
            await response.body?.cancel();
            this.session = undefined;
            response = await this.send(path, body, await this.token(), titles);
        }
        return this.read(response);
    }
    /** Requests the whole title prefix. Older servers return ordinary rows alone. */
    async titles(key) {
        const prefix = prefixOf(key);
        const body = await this.ask(PATHS.lookup, [prefix], true);
        const rows = parseRows(body, prefix);
        const records = parseTitleRecords(body);
        if (!records)
            return { rows };
        return { rows, records };
    }
    /**
     * Every index row under one key's prefix.
     *
     * @param key - The whole key; only its prefix is sent.
     * @returns The rows, sorted by key.
     * @throws {ProviderFailure} When the request fails.
     */
    async rows(key) {
        return (await this.rowsOfAll([key])).get(key) ?? [];
    }
    /**
     * Every index row under the prefixes of some keys, in one request.
     *
     * @param keys - The whole keys, at most {@link MAX_PREFIXES}; only their
     *   prefixes are sent.
     * @returns The rows under each key's prefix, sorted by key.
     * @throws {ProviderFailure} When the request fails.
     */
    async rowsOfAll(keys) {
        const prefixes = [...new Set(keys.map(prefixOf))].sort();
        const body = await this.ask(PATHS.lookup, prefixes);
        return new Map(keys.map((key) => [key, parseRows(body, prefixOf(key))]));
    }
    /**
     * Every record under the prefixes of some catalog ids.
     *
     * @param ids - Catalog ids of one kind; those past {@link MAX_PREFIXES}
     *   distinct prefixes are not read.
     * @param letter - What the ids name.
     * @param needed - The ids the answer depends on; the others are cover.
     * @param rule - Whether the answer needs all of them, or the first of them
     *   that exists.
     * @returns The records, neighbours of the asked ids included; none
     *   without a request when no id is given.
     * @throws {ProviderFailure} When the request fails.
     */
    async records(ids, letter, needed, rule = "all") {
        const prefixes = new Set();
        for (const id of ids) {
            const digits = catalogIdHex(id, letter);
            if (digits !== undefined && prefixes.size < MAX_PREFIXES)
                prefixes.add(prefixOf(digits));
        }
        if (prefixes.size === 0)
            return { records: new Map(), cut: false };
        // Sorted, so the order says nothing about which one was wanted.
        const answer = parseRecords(await this.ask(PATHS.records, [...prefixes].sort()), prefixes);
        // Those after the first that exists do not matter to it.
        const found = rule === "first" ? needed.findIndex((id) => answer.records.has(id)) : -1;
        const cut = (found === -1 ? needed : needed.slice(0, found)).some((id) => {
            const digits = catalogIdHex(id, letter);
            return (digits !== undefined && !answer.records.has(id) && answer.truncated.has(prefixOf(digits)));
        });
        return { records: answer.records, cut };
    }
}
