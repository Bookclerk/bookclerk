/**
 * Books as LibriVox's API describes them: the reader for its answers, sans
 * IO, so the fuzz test and the client drive the same code.
 */
import { archiveFile } from "./archive.js";
import { asObject, objects, shapeError, text, whole } from "./parse.js";
/** LibriVox's and the Internet Archive's hosts, as `URL` writes a host. */
const OWN_HOST = /^([a-z0-9-]+\.)*(librivox|archive)\.org$/;
/** LibriVox's book ids. */
const BOOK_ID = /^[1-9][0-9]{0,8}$/;
/**
 * A LibriVox book id.
 *
 * @param raw - The id as a person or the host gives it.
 * @returns The id, or `undefined` when it is not 1 to 9 digits with no
 *   leading zero.
 */
export function bookId(raw) {
    const id = raw?.trim() ?? "";
    return BOOK_ID.test(id) ? id : undefined;
}
/**
 * A link on one of LibriVox's or the Internet Archive's own hosts.
 *
 * @param raw - The link, if any.
 * @returns It as an `https` URL, or `undefined` for anything else.
 */
export function ownLink(raw) {
    if (raw === undefined || !URL.canParse(raw))
        return undefined;
    const url = new URL(raw);
    if (url.port !== "")
        return undefined;
    if (url.protocol === "http:")
        url.protocol = "https:";
    const own = OWN_HOST.test(url.hostname);
    return own && url.protocol === "https:" && url.username === "" && url.password === ""
        ? url.href
        : undefined;
}
/**
 * Reads one author or translator.
 *
 * @param o - The JSON object.
 * @returns The person, or `undefined` without a name.
 */
function readPerson(o) {
    const name = [text(o, "first_name"), text(o, "last_name")].filter(Boolean).join(" ");
    return name === "" ? undefined : { id: text(o, "id") ?? "", name };
}
/**
 * Reads one section.
 *
 * @param o - The JSON object.
 * @returns The section.
 */
function readSection(o) {
    const section = {
        readers: objects(o["readers"]).flatMap((reader) => {
            const name = text(reader, "display_name");
            return name === undefined ? [] : [{ id: text(reader, "reader_id") ?? "", name }];
        }),
    };
    const title = text(o, "title");
    if (title !== undefined)
        section.title = title;
    const file = archiveFile(text(o, "listen_url"));
    if (file !== undefined)
        section.file = file;
    const seconds = whole(o, "playtime");
    if (seconds !== undefined)
        section.seconds = seconds;
    return section;
}
/**
 * Reads one book.
 *
 * @param o - The JSON object.
 * @returns The book, or `undefined` when it has no id or title to name it by.
 */
function readBook(o) {
    const rawId = o["id"];
    const id = bookId(typeof rawId === "number" ? String(rawId) : text(o, "id"));
    const title = text(o, "title");
    if (id === undefined || title === undefined)
        return undefined;
    const people = (key) => objects(o[key])
        .map(readPerson)
        .filter((person) => person !== undefined);
    const book = {
        id,
        title,
        seconds: whole(o, "totaltimesecs") ?? 0,
        authors: people("authors"),
        translators: people("translators"),
        genres: objects(o["genres"]).flatMap((genre) => text(genre, "name") ?? []),
        sections: objects(o["sections"]).map(readSection),
    };
    const description = text(o, "description");
    if (description !== undefined)
        book.description = description;
    const language = text(o, "language");
    if (language !== undefined)
        book.language = language;
    const page = ownLink(text(o, "url_librivox"));
    if (page !== undefined)
        book.page = page;
    const cover = ownLink(text(o, "coverart_jpg"));
    if (cover !== undefined)
        book.cover = cover;
    return book;
}
/**
 * Whether a book can be listened to: LibriVox's API also names recordings
 * its volunteers are still making, which have no length or page yet.
 *
 * @param book - The book.
 * @returns True for a finished recording.
 */
export function isPublished(book) {
    return book.seconds > 0 && book.page !== undefined;
}
/**
 * The finished recordings in an answer of the audiobooks feed.
 *
 * @param answer - The parsed JSON of the answer.
 * @returns The books in LibriVox's order, each id once; none for LibriVox's
 *   "Audiobooks could not be found".
 * @throws `unavailable` for an answer that is neither.
 */
export function publishedBooks(answer) {
    const o = asObject(answer);
    if (o === undefined)
        throw shapeError("LibriVox did not answer with an object");
    if (!Array.isArray(o["books"])) {
        if (text(o, "error") !== undefined)
            return [];
        throw shapeError("LibriVox answered no books and no error");
    }
    const seen = new Set();
    return objects(o["books"]).flatMap((item) => {
        const book = readBook(item);
        if (book === undefined || seen.has(book.id) || !isPublished(book))
            return [];
        seen.add(book.id);
        return [book];
    });
}
