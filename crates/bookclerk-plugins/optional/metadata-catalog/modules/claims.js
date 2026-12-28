/**
 * The hourly run that contributes what stores say about their editions.
 *
 * It walks the library's store listings once a day (`walk.ts`) and states
 * each one's facts to the catalog, which publishes a fact once two libraries
 * have stated it (docs/adr/global-catalog.md#edition-claims). The library
 * lists only identifiers the store itself gives, never one a lookup found
 * by a likeness of titles. Nothing is sent about who has the edition. Like
 * `protocol.ts`, this module names no SDK type.
 */
import { MAX_CLAIMS } from "./intake.js";
import { normalizeAsin, normalizeIsbn, normalizeSource } from "./protocol.js";
import { goOn, hashOf, Run, SETTLED_SECONDS, settledKey, SKIPPED_SECONDS, } from "./walk.js";
/** What the service takes (`tools/catalog/edition-claim.ts`). */
export const CLAIM_LIMITS = {
    ids: 8,
    title: 500,
    name: 200,
    authors: 16,
    narrators: 64,
    series: 8,
    position: 16,
    minutes: 100_000,
    json: 8192,
    sourceId: 128,
};
/** The public package names the service takes. */
const SOURCE = /^(?:(?:bookclerk|cargo|pypi)\/[A-Za-z0-9][A-Za-z0-9._-]{0,127}|npm\/(?:@[a-z0-9~-][a-z0-9._~-]{0,99}\/)?[a-z0-9~-][a-z0-9._~-]{0,99})$/;
/** A date's leading year, month and day, where a time may follow. */
const DATE = /^(\d{4}(?:-(?:0[1-9]|1[0-2])(?:-(?:0[1-9]|[12]\d|3[01]))?)?)(?:$|[T ])/;
/** Sources whose ids are numbers. */
const NUMBERED = new Set(["librivox", "gutenberg", "goodreads", "hardcover"]);
/**
 * Labels that name no source of edition ids: the schemes every source
 * shares, Open Library and the catalog itself, whose ids are found by
 * looking up, and LibraryThing, which numbers works.
 */
const NO_LABEL = new Set([
    "isbn",
    "asin",
    "oclc",
    "lccn",
    "olid",
    "openlibrary",
    "catalog",
    "librarything",
]);
/**
 * The packages whose word the service takes on a label whose recordings it
 * imports by itself (`LABEL_SOURCES` in `tools/catalog/edition-claim.ts`).
 */
export const LABEL_SOURCES = new Map([
    ["librivox", ["bookclerk/bookclerk-plugin-source-librivox"]],
]);
/** Key of the walk's place. */
const WALK_KEY = "walk:listings";
/**
 * Cleans a line of text the way the service does, so that a claim says the
 * same before and after it is sent.
 *
 * @param value - The store's text.
 * @param max - Most UTF-16 code units.
 * @returns The text, or `undefined` when it is empty, broken or too long. It
 *   is never cut: a cut text is not what the store says.
 */
function line(value, max) {
    if (value === undefined || value.length > 4 * max || /\p{Cs}/u.test(value))
        return undefined;
    const text = value
        .replace(/\s+/g, " ")
        .replace(/(?![\u200c\u200d])[\p{Cc}\p{Cf}]/gu, "")
        .normalize("NFC")
        .replace(/ {2,}/g, " ")
        .trim();
    return text === "" || text.length > max ? undefined : text;
}
/**
 * Cleans a list of names.
 *
 * @param values - The store's names; blank ones are passed over.
 * @param max - Most names.
 * @returns The names, or `undefined` when there are none or too many, or one
 *   is too long: part of a cast is not what the store says.
 */
function names(values, max) {
    const out = [];
    for (const value of values) {
        if (value.trim() === "")
            continue;
        const name = line(value, CLAIM_LIMITS.name);
        if (name === undefined)
            return undefined;
        out.push(name);
    }
    return out.length === 0 || out.length > max ? undefined : out;
}
/**
 * The series a listing names.
 *
 * @param series - The store's series.
 * @returns Them, or `undefined` when there are none the service takes.
 */
function seriesOf(series) {
    const out = series.flatMap(({ name, position }) => {
        const title = line(name, CLAIM_LIMITS.name);
        if (title === undefined)
            return [];
        const place = line(position, CLAIM_LIMITS.position);
        return [place === undefined ? { name: title } : { name: title, position: place }];
    });
    return out.length === 0 || out.length > CLAIM_LIMITS.series ? undefined : out;
}
/**
 * Reads an id a store numbers its editions by.
 *
 * @param raw - `label:value`.
 * @returns `[label, value]`, or `undefined` when the service takes no such id.
 */
function sourceId(raw) {
    const pair = normalizeSource(raw);
    if (pair === undefined)
        return undefined;
    const at = pair.indexOf(":");
    const label = pair.slice(0, at);
    const value = pair.slice(at + 1).normalize("NFC");
    if (!/^[a-z0-9]/.test(label) || NO_LABEL.has(label))
        return undefined;
    const valid = NUMBERED.has(label)
        ? /^[1-9]\d{0,11}$/.test(value)
        : !/[\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}]/u.test(value) &&
            new TextEncoder().encode(value).length <= CLAIM_LIMITS.sourceId;
    return valid ? [label, value] : undefined;
}
/**
 * The identifiers an edition is stated under.
 *
 * @param listing - The listing.
 * @param source - The package it was read through.
 * @returns `[scheme, value]` pairs, normalized, distinct and sorted, ASIN and
 *   ISBN first, at most the service's cap.
 */
function idsOf(listing, source) {
    const ids = new Map();
    for (const { scheme, value } of listing.identifiers) {
        let id;
        if (scheme === "asin")
            id = ["asin", normalizeAsin(value)];
        else if (scheme === "isbn")
            id = ["isbn", normalizeIsbn(value)];
        else if (scheme === "sourceEdition")
            id = sourceId(value);
        if (id?.[1] === undefined)
            continue;
        if (LABEL_SOURCES.get(id[0])?.includes(source) === false)
            continue;
        const rank = ["asin", "isbn"].indexOf(id[0]);
        ids.set(`${rank < 0 ? 2 : rank}:${id.join(":")}`, [id[0], id[1]]);
    }
    return [...ids.entries()]
        .sort(([a], [b]) => (a < b ? -1 : 1))
        .slice(0, CLAIM_LIMITS.ids)
        .map(([, id]) => id);
}
/**
 * What a listing is stated as.
 *
 * @param listing - The listing.
 * @param language - Reads the language the store writes.
 * @returns The claim; `undefined` for one that is not contributed, which is
 *   one of a plugin without a public name, without an identifier the store
 *   gives or without a title the service takes. A fact the service would not
 *   take is left out.
 */
export function claimOf(listing, language) {
    const { sourcePackage: source, lengthMinutes: minutes } = listing;
    if (source === undefined || !SOURCE.test(source))
        return undefined;
    const ids = idsOf(listing, source);
    const title = line(listing.title, CLAIM_LIMITS.title);
    if (ids.length === 0 || title === undefined)
        return undefined;
    const subtitle = line(listing.subtitle, CLAIM_LIMITS.title);
    const authors = names(listing.authors, CLAIM_LIMITS.authors);
    const narrators = names(listing.narrators, CLAIM_LIMITS.narrators);
    const publisher = line(listing.publisher, CLAIM_LIMITS.name);
    const published = DATE.exec(listing.publishedAt?.trim() ?? "")?.[1];
    const code = language(listing.language ?? "");
    const series = seriesOf(listing.series);
    const { abridgement, mediaKind: media } = listing;
    const data = {
        title,
        ...(subtitle === undefined ? {} : { subtitle }),
        ...(authors === undefined ? {} : { authors }),
        ...(narrators === undefined ? {} : { narrators }),
        ...(publisher === undefined ? {} : { publisher }),
        ...(published === undefined ? {} : { published }),
        ...(minutes !== undefined &&
            Number.isInteger(minutes) &&
            minutes >= 1 &&
            minutes <= CLAIM_LIMITS.minutes
            ? { minutes }
            : {}),
        ...(code !== undefined && /^[a-z]{2,3}$/.test(code) ? { language: code } : {}),
        ...(abridgement === "abridged" || abridgement === "unabridged"
            ? { abridged: abridgement === "abridged" }
            : {}),
        ...(media === "audio" || media === "ebook" || media === "print" ? { media } : {}),
        ...(series === undefined ? {} : { series }),
    };
    for (const longest of ["narrators", "authors", "series"])
        if (JSON.stringify(data).length > CLAIM_LIMITS.json)
            delete data[longest];
    return { kind: "edition", source, ids, data };
}
/** Most things said of an edition that its note keeps. */
const MAX_SAID = 8;
/**
 * Reads what was said of an edition.
 *
 * @param text - The stored note, or null.
 * @returns What was said, the latest first; nothing when the note cannot be
 *   read.
 */
export function parseSaid(text) {
    let value;
    try {
        value = JSON.parse(text ?? "[]");
    }
    catch {
        return [];
    }
    return (Array.isArray(value) ? value : []).filter((said) => Array.isArray(said) && typeof said[0] === "string" && typeof said[1] === "number");
}
/** One run's claims. */
class ClaimRun extends Run {
    /** The note of a claim. */
    noteOf({ note }) {
        return note;
    }
    /** Notes what was not understood, so that a change to it is sent at once. */
    skippedNote({ said }) {
        return said;
    }
    /** States some claims. */
    send(items) {
        return this.options.intake.claim(items.map(({ claim }) => claim));
    }
    /** Settles a claim; one the catalog has no room for is stated again in a week. */
    async settle(item, answer) {
        await this.note(item, item.said, answer === "later" ? SKIPPED_SECONDS : SETTLED_SECONDS);
        return true;
    }
    /**
     * What an edition's note holds once a claim is answered.
     *
     * @param text - The note, or null.
     * @param hash - The claim's hash.
     * @returns The note's new text; `undefined` when the claim is not to be
     *   sent. The catalog keeps the last claim a library makes, so one is sent
     *   when it differs from the last. Two listings of one edition that
     *   disagree would then replace each other every day, so what was said in
     *   the last week is not said again.
     */
    saying(text, hash) {
        const now = this.options.now();
        const said = parseSaid(text);
        const recent = said.filter(([, at]) => Math.abs(now - at) < SKIPPED_SECONDS * 1000);
        if (said[0]?.[0] === hash || recent.some(([was]) => was === hash))
            return undefined;
        return JSON.stringify([[hash, now], ...recent].slice(0, MAX_SAID));
    }
    /**
     * States every listing of a page that is not settled. Of two listings
     * that one source has for one edition, the first speaks.
     *
     * @param listings - The page.
     * @param language - Reads the languages stores write.
     * @returns Whether the page is done; false when the run ended first.
     */
    async page(listings, language) {
        const { key, notes } = this.options;
        const seen = new Set();
        const queue = [];
        for (const listing of listings) {
            const claim = claimOf(listing, language);
            if (claim === undefined)
                continue;
            // What the catalog files a claim under: its first identifier and its source.
            const note = await settledKey(key, "edition", claim.source, claim.ids[0]);
            if (seen.has(note))
                continue;
            seen.add(note);
            const said = this.saying(await notes.get(note), await hashOf(claim));
            if (said !== undefined)
                queue.push({ note, said, claim });
        }
        return this.batches(queue, MAX_CLAIMS);
    }
}
/**
 * Runs once: goes on with the walk over the store listings where the last
 * run left it.
 *
 * @param options - What the run works with.
 * @returns What it did.
 * @throws Whatever the library or its notes fail with.
 */
export async function claimListings(options) {
    const { listings, language } = options;
    const run = new ClaimRun(options);
    const end = await goOn(options, {
        key: WALK_KEY,
        list: (query) => listings.list(query),
        page: (page) => run.page(page.listings, language),
        more: () => run.more(),
    });
    return { end, stated: run.offered, ...(run.skipped > 0 ? { skipped: run.skipped } : {}) };
}
