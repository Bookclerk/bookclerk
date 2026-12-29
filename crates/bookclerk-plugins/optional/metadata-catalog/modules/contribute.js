/**
 * The hourly run that contributes audio fingerprints.
 *
 * It walks the library's stored copies once a day (`walk.ts`), offers the
 * fingerprints of those that came from a store, and uploads the ones the
 * catalog asks for. Like `protocol.ts`, this module names no SDK type.
 */
import { IntakeFailure, MAX_OFFERS, MAX_OFFER_IDS, MAX_PRINT_BYTES, } from "./intake.js";
import { base64Url, normalizeAsin, normalizeIsbn } from "./protocol.js";
import { goOn, LIBRARY_SPACING_MS, Run, SETTLED_SECONDS, settledKey, } from "./walk.js";
/** Bytes one run uploads before it leaves the rest to the next one. */
export const RUN_BYTES = 64 * 1024 * 1024;
/** Key of the walk's place. */
const WALK_KEY = "walk";
/** Most audio files a copy may have for the catalog to take it. */
const MAX_PARTS = 2000;
/**
 * The identifiers a copy is offered under: the ISBNs and ASINs its store
 * gave the edition.
 *
 * The library also keeps identifiers a lookup found by the title. Every
 * library runs the same lookup, so two of them would vouch for the same
 * wrong one, and the catalog would publish the audio under it.
 *
 * @param copy - The copy.
 * @returns `[scheme, value]` pairs, normalized, sorted and distinct, at most
 *   {@link MAX_OFFER_IDS}; none for a copy that is not contributed, which is
 *   one that did not come from a store, or has no such identifier or more
 *   files than the catalog takes.
 */
export function offerIds(copy) {
    if (!copy.store || copy.files.length === 0 || copy.files.length > MAX_PARTS)
        return [];
    const ids = new Map();
    for (const { scheme, value } of copy.storeIdentifiers ?? []) {
        let id;
        if (scheme === "isbn")
            id = ["isbn", normalizeIsbn(value)];
        else if (scheme === "asin")
            id = ["asin", normalizeAsin(value)];
        else
            continue;
        if (id[1] !== undefined)
            ids.set(id.join(":"), [id[0], id[1]]);
    }
    return [...ids.entries()]
        .sort(([a], [b]) => (a < b ? -1 : 1))
        .slice(0, MAX_OFFER_IDS)
        .map(([, id]) => id);
}
/**
 * Bytes of a hex text.
 *
 * @param hex - An even number of hex digits.
 * @returns The bytes.
 */
function fromHex(hex) {
    return Uint8Array.from(hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
}
/** One run's fingerprints. */
class PrintRun extends Run {
    /** The library's fingerprints. */
    prints;
    /** Bytes it may still upload. */
    bytesLeft = RUN_BYTES;
    /** Digests uploaded, as the library writes them. */
    sent = new Set();
    /**
     * Starts a run's clock.
     *
     * @param options - What the run works with.
     */
    constructor(options) {
        super(options);
        this.prints = options.prints;
    }
    /**
     * Fingerprints uploaded.
     *
     * @returns Their number.
     */
    get uploaded() {
        return this.sent.size;
    }
    /** Whether there is time and allowance left. */
    more() {
        return this.bytesLeft > 0 && super.more();
    }
    /** The note of the copy a fingerprint is of. */
    noteOf({ copy }) {
        return copy.note;
    }
    /** Offers some fingerprints. */
    send(items) {
        return this.options.intake.offer(items.map((item) => item.offer));
    }
    /** Uploads a fingerprint the catalog asks for, and settles its copy with its last one. */
    async settle(item, answer) {
        // Too many uploads are open; they lapse within the hour.
        if (answer === "later")
            return false;
        if (answer === "send") {
            if (!this.more())
                return false;
            try {
                if (!(await this.upload(item.digest)))
                    return true;
            }
            catch (err) {
                await this.skip(item, err);
                return true;
            }
        }
        item.copy.left -= 1;
        if (item.copy.left === 0)
            await this.note(item, "1", SETTLED_SECONDS);
        return true;
    }
    /**
     * Reads a whole fingerprint from the library.
     *
     * @param digest - Its digest, hex.
     * @returns Its bytes, or `undefined` when the library no longer has it,
     *   cannot read it, or they are not what the digest names.
     */
    async read(digest) {
        let out;
        let at = 0;
        do {
            let part;
            try {
                await this.options.sleep(LIBRARY_SPACING_MS);
                part = await this.prints.get({ digest, offset: at });
            }
            catch (err) {
                // `internal`: this one is damaged, and must not hold the rest back.
                const { code } = err;
                if (code === "not_found" || code === "internal")
                    return undefined;
                throw err;
            }
            out ??= new Uint8Array(Math.min(part.size, MAX_PRINT_BYTES));
            if (part.bytes.length === 0 || part.bytes.length > out.length - at)
                return undefined;
            out.set(part.bytes, at);
            at += part.bytes.length;
        } while (at < out.length);
        const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", out));
        return base64Url(hash) === base64Url(fromHex(digest)) ? out : undefined;
    }
    /**
     * Uploads a fingerprint the catalog asked for, once a run.
     *
     * @param digest - Its digest, hex.
     * @returns Whether the catalog has it now.
     * @throws {IntakeFailure} When the catalog does not take it.
     */
    async upload(digest) {
        if (this.sent.has(digest))
            return true;
        const print = await this.read(digest);
        if (print === undefined)
            return false;
        try {
            await this.options.intake.upload(print);
        }
        catch (err) {
            // An answer lost on the way: the next walk's offer is told `counted`.
            if (err instanceof IntakeFailure && err.reason === "not_asked")
                return false;
            throw err;
        }
        this.inRow = 0;
        this.sent.add(digest);
        this.bytesLeft -= print.length;
        return true;
    }
    /**
     * Offers every copy of a page that is not settled.
     *
     * @param copies - The page.
     * @returns Whether the page is done; false when the run ended first.
     */
    async page(copies) {
        const { key, notes } = this.options;
        const queue = [];
        for (const copy of copies) {
            const ids = offerIds(copy);
            if (ids.length === 0)
                continue;
            const note = await settledKey(key, ids, copy.files.map((file) => file.digest));
            if ((await notes.get(note)) !== null)
                continue;
            const pending = { note, left: copy.files.length };
            copy.files.forEach((file, part) => {
                queue.push({
                    copy: pending,
                    digest: file.digest,
                    offer: {
                        ids,
                        part,
                        parts: copy.files.length,
                        algorithm: file.algorithm,
                        digest: base64Url(fromHex(file.digest)),
                        hashes: file.hashes,
                        duration_ms: file.durationMs,
                    },
                });
            });
        }
        return this.batches(queue, MAX_OFFERS);
    }
}
/**
 * Runs once: goes on with the walk over the library where the last run
 * left it.
 *
 * @param options - What the run works with.
 * @returns What it did.
 * @throws Whatever the library or its notes fail with.
 */
export async function contribute(options) {
    const { prints } = options;
    const run = new PrintRun(options);
    const end = await goOn(options, {
        key: WALK_KEY,
        list: (query) => prints.list(query),
        page: ({ copies }) => run.page(copies),
        more: () => run.more(),
    });
    return {
        end,
        offered: run.offered,
        uploaded: run.uploaded,
        ...(run.skipped > 0 ? { skipped: run.skipped } : {}),
    };
}
