/**
 * The protocol with the hosted bot: JSON text messages over the WebSocket
 * this plugin opened. This is the library's side of `tools/discord/frames.ts`;
 * a test sends everything written here through the bot's own parser.
 *
 * The parser is sans-IO, so the fuzz test drives the code the plugin runs.
 */
/** The WebSocket subprotocol, with the protocol's version. */
export const PROTOCOL = "bookclerk-discord.v1";
/** The heartbeat, which the host sends while the plugin sleeps. */
export const PING = '{"type":"ping"}';
/** What the bot answers {@link PING} with. */
export const PONG = '{"type":"pong"}';
/** Largest message either side reads, in UTF-16 code units. */
export const MAX_FRAME = 16 * 1024;
/** Most books in one answer or post. */
export const MAX_BOOKS = 10;
/** The image servers the bot shows covers from; a test compares the lists. */
export const COVER_HOSTS = [
    "assets.hardcover.app",
    "covers.libro.fm",
    "covers.openlibrary.org",
    "img.chirpbooks.com",
    "m.media-amazon.com",
    "www.graphicaudio.net",
];
/**
 * Whether a link is a credential-free public HTTPS address. No local
 * suffixes, literal IP addresses, query strings or fragments cross here.
 *
 * @param value - The proposed URL.
 * @returns Whether a store page or sample may use it.
 */
export function isOfferUrl(value) {
    if (typeof value !== "string" || value.length > 500 || !URL.canParse(value))
        return false;
    const url = new URL(value);
    return (url.href === value &&
        url.protocol === "https:" &&
        url.username === "" &&
        url.password === "" &&
        !/[?#]/.test(value) &&
        /^[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,63}$/.test(url.hostname) &&
        !/\.(?:internal|invalid|local|localhost|lan|home|arpa|intranet|corp|test|onion|localdomain)$/.test(url.hostname));
}
/**
 * Whether a patron can be shown a library book link. Only the daemon
 * can establish the configured public origin and verify the holding.
 *
 * @param value - The proposed book URL.
 * @returns Whether the private detail may link to this page.
 */
export function isLibraryUrl(value) {
    if (!isOfferUrl(value))
        return false;
    const url = new URL(value);
    return !url.hostname.endsWith(".example") && /^\/books\/[A-Za-z0-9_-]{1,128}$/.test(url.pathname);
}
/**
 * Check the store and product path for an unheld recording in Discover.
 * The daemon verifies the public origin and the recording match.
 *
 * @param value - Address supplied with a private match.
 * @returns Whether the page is safe to include in the personal reply.
 */
export function isDiscoverUrl(value) {
    if (!isOfferUrl(value))
        return false;
    const url = new URL(value);
    return (!url.hostname.endsWith(".example") &&
        /^\/books\/[A-Za-z0-9_-]{1,128}\/[A-Za-z0-9_-]{1,128}$/.test(url.pathname));
}
/** Most books the bot asks about at once, as many as the host compares. */
export const MAX_ASKED_BOOKS = 48;
/** Every {@link RequestRefusal}. */
const REFUSALS = [
    "code",
    "not_paired",
    "forbidden",
    "later",
];
/**
 * Whether a value names a request or a question.
 *
 * @param value - Candidate.
 * @returns True for 1 to 32 base64url characters.
 */
function isId(value) {
    return typeof value === "string" && /^[A-Za-z0-9_-]{1,32}$/.test(value);
}
/**
 * Whether a value is a Discord id.
 *
 * @param value - Candidate.
 * @returns True for a decimal number of 1 to 20 digits.
 */
function isSnowflake(value) {
    return typeof value === "string" && /^[0-9]{1,20}$/.test(value);
}
/**
 * Whether a value is the SHA-256 of a code.
 *
 * @param value - Candidate.
 * @returns True for 43 base64url characters; the host checks the rest.
 */
export function isCodeHash(value) {
    return typeof value === "string" && /^[A-Za-z0-9_-]{43}$/.test(value);
}
/**
 * Whether a value is a JSON object.
 *
 * @param value - Parsed JSON.
 * @returns True for an object that is no array.
 */
function isObject(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}
/**
 * Reads a book the bot asks about.
 *
 * @param value - Candidate.
 * @returns The book, or `undefined` without a title or with a field that is
 *   no text.
 */
function parseAsked(value) {
    if (!isObject(value) || typeof value["title"] !== "string" || value["title"] === "")
        return undefined;
    const book = { title: value["title"] };
    for (const field of ["authors", "series", "genres", "description", "asin", "isbn"]) {
        const text = value[field];
        if (text === undefined)
            continue;
        if (typeof text !== "string")
            return undefined;
        book[field] = text;
    }
    const format = value["format"];
    if (format === undefined)
        return book;
    if (format !== "audio" && format !== "ebook" && format !== "print")
        return undefined;
    return { ...book, format };
}
/**
 * Reads the books the bot asks about.
 *
 * @param value - Candidate.
 * @returns The books, or `undefined` when there are none, too many or one
 *   cannot be read.
 */
function parseAskedBooks(value) {
    if (!Array.isArray(value) || value.length === 0 || value.length > MAX_ASKED_BOOKS)
        return undefined;
    const books = [];
    for (const one of value) {
        const book = parseAsked(one);
        if (book === undefined)
            return undefined;
        books.push(book);
    }
    return books;
}
/**
 * Reads a question.
 *
 * @param value - The `question` object.
 * @returns The question, or `undefined`.
 */
function parseQuestion(value) {
    if (!isObject(value))
        return undefined;
    const { kind, query, code, name, guild } = value;
    switch (kind) {
        case "wish": {
            const id = value["wishlistId"];
            return typeof id === "string" && /^[A-Za-z0-9_-]{44,91}$/.test(id)
                ? { kind, wishlistId: id }
                : undefined;
        }
        case "detail": {
            const id = value["workId"];
            return typeof id === "string" && /^[A-Za-z0-9_-]{44,91}$/.test(id)
                ? { kind, workId: id }
                : undefined;
        }
        case "search":
            if (typeof query !== "string")
                return undefined;
            return value["withAccess"] === true ? { kind, query, withAccess: true } : { kind, query };
        case "recommend":
            return { kind };
        case "tastes": {
            const books = parseAskedBooks(value["books"]);
            return books === undefined ? undefined : { kind, books };
        }
        case "suits": {
            const book = parseAsked(value["book"]);
            return book === undefined ? undefined : { kind, book };
        }
        case "link":
            return isCodeHash(code) && typeof name === "string" ? { kind, code, name } : undefined;
        case "pair":
            return isCodeHash(code) && isSnowflake(guild) ? { kind, code, guild } : undefined;
        default:
            return undefined;
    }
}
/**
 * Reads one message from the bot.
 *
 * @param text - The message.
 * @returns The message, or `undefined` for one that is malformed or unknown,
 *   such as one a newer bot sends.
 */
export function parseFrame(text) {
    if (text.length > MAX_FRAME)
        return undefined;
    let json;
    try {
        json = JSON.parse(text);
    }
    catch {
        return undefined;
    }
    if (!isObject(json))
        return undefined;
    const { type, nonce, user, guild, id, reason } = json;
    switch (type) {
        case "ask": {
            const question = parseQuestion(json["question"]);
            return question !== undefined && isId(nonce) && isSnowflake(user)
                ? { type, nonce, user, question }
                : undefined;
        }
        case "unlinked":
            return isSnowflake(user) ? { type, user } : undefined;
        case "unpaired":
            return isSnowflake(guild) ? { type, guild } : undefined;
        case "done":
            return isId(id) ? { type, id } : undefined;
        case "refused":
            return isId(id) && typeof reason === "string" && REFUSALS.includes(reason)
                ? { type, id, reason: reason }
                : undefined;
        case "late":
            return isId(nonce) ? { type, nonce } : undefined;
        case "unreadable":
            return { type };
        default:
            return undefined;
    }
}
/**
 * Counts books instead of naming them until the message fits. Books with
 * many long names can be too much for one message together, never alone.
 *
 * @param frame - The message.
 * @param list - Its books.
 * @param rebuild - Makes the message with fewer books.
 * @returns The message's text.
 */
function fitting(frame, list, rebuild) {
    let text = JSON.stringify(frame);
    for (let kept = list.books.length - 1; text.length > MAX_FRAME && kept > 0; kept--) {
        const more = list.more + list.books.length - kept;
        text = JSON.stringify(rebuild({ books: list.books.slice(0, kept), more }));
    }
    return text;
}
/**
 * Writes a message to the bot.
 *
 * @param frame - The message.
 * @returns Its text, at most {@link MAX_FRAME} long; books that do not fit
 *   are only counted.
 */
export function write(frame) {
    if (frame.type === "added")
        return fitting(frame, frame, (list) => ({ ...frame, ...list }));
    if (frame.type === "answer" && frame.answer.kind === "books") {
        const { nonce, answer } = frame;
        return fitting(frame, answer, (list) => ({
            type: "answer",
            nonce,
            answer: { kind: "books", ...list },
        }));
    }
    return JSON.stringify(frame);
}
