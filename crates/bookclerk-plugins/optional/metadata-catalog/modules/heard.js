/**
 * The hourly run that contributes what was heard in books: one vector of a
 * recording's transcript, which places its content among other books'.
 *
 * It walks the library's transcribed recordings once a day (`walk.ts`) and
 * sends the vectors of copies that came from a store, named by their
 * fingerprints. The catalog publishes one once two libraries' agree
 * (docs/adr/global-catalog.md#content-vectors), so a library that cannot
 * transcribe can still find books by what is said in them. The transcript
 * itself never reaches this plugin. Like `protocol.ts`, this module names no
 * SDK type.
 */
import { MAX_HEARD } from "./intake.js";
import { base64Url } from "./protocol.js";
import { goOn, hashOf, Run, SETTLED_SECONDS, settledKey, SKIPPED_SECONDS, } from "./walk.js";
/**
 * The plugin whose models every library can run. The library names a model
 * by its plugin; another plugin's model of the same id is another model.
 */
const EMBEDDER = "@embedder/";
/** Most audio files a copy may have for the catalog to take it. */
const MAX_PARTS = 2000;
/** Key of the walk's place. */
const WALK_KEY = "walk:vectors";
/**
 * Cuts a vector to one signed byte a number, the largest at 127.
 *
 * @param bytes - Little-endian 32-bit floats.
 * @returns The bytes, or `undefined` for one that points nowhere: empty, all
 *   zero, or with a number that is not finite.
 */
export function quantized(bytes) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const values = Array.from({ length: Math.floor(bytes.length / 4) }, (_, i) => view.getFloat32(4 * i, true));
    const most = values.reduce((max, value) => Math.max(max, Math.abs(value)), 0);
    if (!(most > 0 && most < Infinity))
        return undefined;
    return Uint8Array.from(values, (value) => Math.round((value / most) * 127) & 0xff);
}
/**
 * What a recording's vector is sent as.
 *
 * @param stored - The vector as the library lists it.
 * @returns What the catalog is sent; `undefined` for one that is not
 *   contributed, which is one of an upload, of another plugin's model, of
 *   more files than the catalog takes, or that points nowhere.
 */
export function heardOf(stored) {
    const { store, files, model, format, sampled, coveredMs } = stored;
    if (!store || !model.startsWith(EMBEDDER))
        return undefined;
    if (files.length === 0 || files.length > MAX_PARTS)
        return undefined;
    const vector = quantized(stored.vector);
    if (vector === undefined)
        return undefined;
    return {
        files: files.map((digest) => base64Url(Uint8Array.from(digest.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16)))),
        model: model.slice(EMBEDDER.length),
        format,
        sampled,
        covered_ms: coveredMs,
        vector: btoa(String.fromCharCode(...vector)),
    };
}
/** One run's vectors. */
class HeardRun extends Run {
    /** The note of a vector. */
    noteOf({ note }) {
        return note;
    }
    /** Notes what was not understood, so that a change to it is sent at once. */
    skippedNote({ said }) {
        return said;
    }
    /** Sends some vectors. */
    send(items) {
        return this.options.intake.hear(items.map(({ heard }) => heard));
    }
    /** Settles a vector; one the catalog has no room for is sent again in a week. */
    async settle(item, answer) {
        await this.note(item, item.said, answer === "later" ? SKIPPED_SECONDS : SETTLED_SECONDS);
        return true;
    }
    /**
     * Sends every vector of a page that is not settled.
     *
     * @param vectors - The page.
     * @returns Whether the page is done; false when the run ended first.
     */
    async page(vectors) {
        const { key, notes } = this.options;
        const queue = [];
        for (const stored of vectors) {
            const heard = heardOf(stored);
            if (heard === undefined)
                continue;
            // Two listed vectors can be of one recording, as when its model was
            // rebuilt or two editions hold the same files. The catalog keeps the
            // last one sent; each has a note of its own, or every walk would find
            // the other's and send both again.
            const { editionId, revision } = stored;
            const { files, model, format } = heard;
            const note = await settledKey(key, "vector", editionId, files, model, revision, format);
            const said = await hashOf(heard);
            if ((await notes.get(note)) !== said)
                queue.push({ note, said, heard });
        }
        return this.batches(queue, MAX_HEARD);
    }
}
/**
 * Runs once: goes on with the walk over the transcribed recordings where
 * the last run left it.
 *
 * @param options - What the run works with.
 * @returns What it did.
 * @throws Whatever the library or its notes fail with.
 */
export async function contributeHeard(options) {
    const { vectors } = options;
    const run = new HeardRun(options);
    const end = await goOn(options, {
        key: WALK_KEY,
        list: (query) => vectors.list(query),
        page: (page) => run.page(page.vectors),
        more: () => run.more(),
    });
    return { end, sent: run.offered, ...(run.skipped > 0 ? { skipped: run.skipped } : {}) };
}
