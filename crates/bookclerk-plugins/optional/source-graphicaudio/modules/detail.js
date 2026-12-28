/**
 * GraphicAudio product pages read as full catalog records.
 *
 * Catalog search and series grids only show a title, a link and a cover. A
 * product page (`/catalog/product/view/id/<id>`) also shows the author, the
 * cast, the synopsis, the ISBN, the release date, the running time, the
 * genre, the review score and the price. {@link parseProductDetail} reads
 * those from the page's HTML without any I/O, so the `graphicaudio_catalog`
 * fuzz test and the unit tests drive the same code the guest runs.
 *
 * The page is untrusted store output: every field is optional, text is
 * trimmed and collapsed (the SDK's reader decodes references), numbers are
 * range-checked, and only `https` links are kept.
 */
import { creditsFromNames, identifier, normalizeIdentifier, parseHtml, sampleUrl, seriesEntries, } from "@bookclerk/plugin-sdk/workerd";
import { fullSizeImage } from "./magento.js";
import { asciiLower, collapse, seriesPath, trim } from "./util.js";
/** The publisher every GraphicAudio production is sold under. */
export const PUBLISHER = "GraphicAudio";
/**
 * Longest running time accepted from a page, in minutes (a week); a larger
 * value is a parse of something else and is dropped.
 */
export const MAX_LENGTH_MINUTES = 7 * 24 * 60;
/** Largest price accepted from a page, in cents ($100,000). */
export const MAX_PRICE_CENTS = 10_000_000;
/** The suffix GraphicAudio adds to page titles of its dramatisations. */
const DRAMATIZED_SUFFIX = "[Dramatized Adaptation]";
/** Magento's page-cache tag for the viewed product. */
const PRODUCT_TAG = "catalog_product_view_id_";
/** Month names, lower case, January first. */
const MONTHS = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
/**
 * A GraphicAudio genre line (`Fantasy, Science Fiction`) as flat labels.
 *
 * @param line - The genre text as the store prints it, if any.
 * @returns One one-piece label per non-blank comma-separated name.
 */
export function genreLabels(line) {
    if (line === undefined)
        return [];
    return line.split(",").flatMap((part) => {
        const name = trim(part);
        return name === "" ? [] : [{ path: [{ name }] }];
    });
}
/**
 * Whether `url` is an absolute `https` link.
 *
 * @param url - The link.
 * @returns Whether it starts `https://` and has more after it.
 */
export function isHttps(url) {
    return url.startsWith("https://") && url.length > "https://".length;
}
/**
 * Cents of a plain decimal amount (`9.9`, `24.99`, `10`).
 *
 * @param raw - The amount.
 * @returns The cents, or `undefined` for any other form, more than nine
 *   whole digits or more than two decimals.
 */
export function decimalCents(raw) {
    const m = /^([0-9]{1,9})(?:\.([0-9]{0,2}))?$/.exec(trim(raw));
    if (m === null)
        return undefined;
    const frac = m[2] ?? "";
    const fracCents = frac === "" ? 0 : frac.length === 1 ? Number(frac) * 10 : Number(frac);
    return Number(m[1]) * 100 + fracCents;
}
/**
 * Minutes of a running time such as `6 Hours`, `6.5 Hours` or
 * `5 Hours 30 Minutes`.
 *
 * @param raw - The running time.
 * @returns The minutes, or `undefined` when no hours or minutes are named,
 *   or the total is not between one minute and a week.
 */
export function runningMinutes(raw) {
    const parts = collapse(raw).split(" ").map(asciiLower);
    let total = 0;
    let seen = false;
    for (let i = 0; i + 1 < parts.length; i++) {
        const hundredths = decimalCents(parts[i] ?? "");
        if (hundredths === undefined)
            continue;
        const unit = parts[i + 1] ?? "";
        let minutes;
        if (unit.startsWith("hour") || unit.startsWith("hr")) {
            minutes = Math.floor((hundredths * 60) / 100);
        }
        else if (unit.startsWith("min")) {
            minutes = Math.floor(hundredths / 100);
        }
        else
            continue;
        total += minutes;
        seen = true;
    }
    return seen && total >= 1 && total <= MAX_LENGTH_MINUTES ? total : undefined;
}
/**
 * A calendar date as `YYYY-MM-DD`, when it exists.
 *
 * @param year - The year.
 * @param month - The month, 1 to 12.
 * @param day - The day of the month.
 * @returns The date, or `undefined` for a day the month does not have.
 */
function isoDate(year, month, day) {
    if (month < 1 || month > 12 || day < 1)
        return undefined;
    const last = new Date(Date.UTC(year, month, 0)).getUTCDate();
    if (day > last)
        return undefined;
    const pad = (n, width) => String(n).padStart(width, "0");
    return `${pad(year, 4)}-${pad(month, 2)}-${pad(day, 2)}`;
}
/**
 * A release date such as `Dec 1, 2013`, `December 1, 2013`, `12/01/2013`
 * or `2013-12-01` as `YYYY-MM-DD`.
 *
 * @param raw - The date as the page prints it.
 * @returns The ISO date, or `undefined` for another form or a day that
 *   does not exist.
 */
export function releaseDate(raw) {
    const s = trim(raw);
    const named = /^([A-Za-z]+) ([0-9]{1,2}), ([0-9]{4})$/.exec(s);
    if (named !== null) {
        const word = asciiLower(named[1] ?? "");
        const month = MONTHS.findIndex((m) => m === word || (word.length === 3 && m.startsWith(word)));
        return month < 0 ? undefined : isoDate(Number(named[3]), month + 1, Number(named[2]));
    }
    const us = /^([0-9]{1,2})\/([0-9]{1,2})\/([0-9]{4})$/.exec(s);
    if (us !== null)
        return isoDate(Number(us[3]), Number(us[1]), Number(us[2]));
    const iso = /^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})$/.exec(s);
    if (iso !== null)
        return isoDate(Number(iso[1]), Number(iso[2]), Number(iso[3]));
    return undefined;
}
/**
 * Whether a series name is GraphicAudio's label for titles in no series.
 *
 * @param name - The series name.
 * @returns Whether its letters and digits start `standalone` (any case).
 */
export function isStandAlone(name) {
    return asciiLower(name.replace(/[^A-Za-z0-9]/g, "")).startsWith("standalone");
}
/** Read-only queries over one parsed page. */
class Page {
    /** The parsed page. */
    root;
    /**
     * Wraps a parsed page.
     *
     * @param root - The page's root.
     */
    constructor(root) {
        this.root = root;
    }
    /**
     * The collapsed, non-blank texts of every element matching `selector`.
     *
     * @param selector - The selector.
     * @returns The texts, in page order.
     */
    texts(selector) {
        return this.root.select(selector).flatMap((el) => {
            const t = collapse(el.text());
            return t === "" ? [] : [t];
        });
    }
    /**
     * The collapsed text of the first element matching `selector`.
     *
     * @param selector - The selector.
     * @returns The text, or `undefined` when none is non-blank.
     */
    firstText(selector) {
        return this.texts(selector)[0];
    }
    /**
     * The first non-blank value of attribute `name` on an element matching
     * `selector`, collapsed.
     *
     * @param selector - The selector.
     * @param name - The attribute.
     * @returns The value, or `undefined`.
     */
    attr(selector, name) {
        for (const el of this.root.select(selector)) {
            const v = el.attr(name);
            if (v === undefined)
                continue;
            const cleaned = collapse(v);
            if (cleaned !== "")
                return cleaned;
        }
        return undefined;
    }
    /**
     * The `content` of the first meta matching `selector`.
     *
     * @param selector - The selector.
     * @returns The value, or `undefined`.
     */
    meta(selector) {
        return this.attr(selector, "content");
    }
    /**
     * The text of the first element matching `selector`, after `prefix`.
     *
     * @param selector - The selector.
     * @param prefix - The label printed before the value.
     * @returns The value, or `undefined` when blank.
     */
    labelled(selector, prefix) {
        const t = this.firstText(selector);
        if (t === undefined)
            return undefined;
        const rest = trim(t.startsWith(prefix) ? t.slice(prefix.length) : t);
        return rest === "" ? undefined : rest;
    }
    /**
     * The names in a "Director & Cast" attribute row with this label.
     *
     * @param label - The row's label (any ASCII case).
     * @returns The linked names, or none.
     */
    attributeValues(label) {
        const want = asciiLower(label);
        const row = this.root.select(".additional-attributes-wrapper .attribute").find((r) => {
            const l = r.selectFirst(".attribute-label");
            return l !== undefined && asciiLower(collapse(l.text())) === want;
        });
        if (row === undefined)
            return [];
        return row.select(".attribute-value a").flatMap((a) => {
            const n = collapse(a.text());
            return n === "" ? [] : [n];
        });
    }
}
/**
 * The page's own product id: Magento's page-cache tag first (it names only
 * the viewed product), else the first `data-product-id`. Digits only.
 *
 * @param page - The page.
 * @param html - Its raw text.
 * @returns The id, or `undefined`.
 */
function productId(page, html) {
    const at = html.indexOf(PRODUCT_TAG);
    let id = at < 0 ? "" : (/^[0-9]*/.exec(html.slice(at + PRODUCT_TAG.length))?.[0] ?? "");
    if (id === "") {
        const attr = page.attr("[data-product-id]", "data-product-id");
        id = attr !== undefined && /^[0-9]*$/.test(attr) ? attr : "";
    }
    return id !== "" && id.length <= 20 ? id : undefined;
}
/**
 * The product's title: the page's `title` meta without the dramatisation
 * suffix, else the episode name under the heading.
 *
 * @param page - The page.
 * @returns The title, or `undefined`.
 */
function title(page) {
    const meta = page.meta('meta[name="title"]');
    if (meta !== undefined) {
        const t = trim(meta.endsWith(DRAMATIZED_SUFFIX) ? meta.slice(0, -DRAMATIZED_SUFFIX.length) : meta);
        if (t !== "")
            return t;
    }
    return page.firstText("h1 .episode-name");
}
/**
 * The leading number of the episode name (`1 : The Final Empire (1 of 3)`),
 * read from its own text, without its screen-reader prefix.
 *
 * @param page - The page.
 * @returns One to four digits, or `undefined`.
 */
function seriesIndex(page) {
    const el = page.root.selectFirst("h1 .episode-name");
    if (el === undefined)
        return undefined;
    const own = el.children.map((c) => (c.type === "text" ? c.text : "")).join("");
    const digits = /^[0-9]*/.exec(trim(own))?.[0] ?? "";
    return digits !== "" && digits.length <= 4 ? digits : undefined;
}
/**
 * The synopsis as plain text: `<br>` becomes a line break, blank runs
 * collapse to one blank line, and markup is dropped.
 *
 * @param page - The page.
 * @returns The synopsis, or `undefined` when blank.
 */
function description(page) {
    const el = page.root.selectFirst(".product-description");
    if (el === undefined)
        return undefined;
    let raw = "";
    // A stack rather than recursion: a page may nest deeper than the call stack.
    const stack = [el];
    for (let node = stack.pop(); node !== undefined; node = stack.pop()) {
        if (node.type === "text")
            raw += node.text;
        else if (node.name === "br")
            raw += "\n";
        else
            for (let i = node.children.length - 1; i >= 0; i--)
                stack.push(node.children[i]);
    }
    let out = "";
    let blank = false;
    for (const line of raw.split("\n").map(collapse)) {
        if (line === "") {
            blank = out !== "";
            continue;
        }
        if (out !== "")
            out += blank ? "\n\n" : "\n";
        out += line;
        blank = false;
    }
    return out === "" ? undefined : out;
}
/**
 * A decimal number as Rust's `f64` parser reads it (no hex, no blank).
 *
 * @param raw - The text.
 * @returns The number, or `undefined`.
 */
function plainNumber(raw) {
    return /^[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$/.test(raw)
        ? Number(raw)
        : undefined;
}
/**
 * The review score out of five and the review count, when the page shows
 * them and they are in range; a count only comes with a score.
 *
 * @param page - The page.
 * @returns The score and count.
 */
function rating(page) {
    const first = page.attr(".aw-ar-rating-container[title]", "title")?.split(" ")[0];
    const n = first === undefined ? undefined : plainNumber(first);
    const score = n !== undefined && Number.isFinite(n) && n >= 0 && n <= 5 ? n : undefined;
    if (score === undefined)
        return {};
    let count;
    for (const t of page.texts(".aw-advanced-reviews-summary-container a.action.view")) {
        const open = t.indexOf("(");
        if (open < 0)
            continue;
        const digits = /^[0-9]+/.exec(t.slice(open + 1))?.[0];
        if (digits === undefined || digits.length > 18)
            continue;
        count = Number(digits);
        break;
    }
    return count !== undefined && count <= 100_000_000 ? { score, count } : { score };
}
/**
 * The dollar form of a price.
 *
 * @param cents - The price in cents, not negative.
 * @returns `$D.CC`.
 */
export function dollars(cents) {
    return `$${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, "0")}`;
}
/**
 * The path of the series page a product page links to, the store's id for
 * the series.
 *
 * @param page - The product page.
 * @returns The path, or `undefined` when the page links no series page.
 */
function seriesLink(page) {
    // Every link is read, not only those whose href matches the path's case:
    // the store's paths are case-insensitive and `seriesPath` folds case.
    for (const a of page.root.select("a[href]")) {
        const path = seriesPath(a.attr("href") ?? "");
        if (path !== undefined)
            return path;
    }
    return undefined;
}
/**
 * Reads one GraphicAudio product page as a catalog record.
 *
 * @param html - The product page's HTML, as the store sent it.
 * @returns The record, or `undefined` when the page names no numeric
 *   product id or no title (a search page, an error page, or something else).
 */
export function parseProductDetail(html) {
    const page = new Page(parseHtml(html));
    const id = productId(page, html);
    if (id === undefined)
        return undefined;
    const name = title(page);
    if (name === undefined)
        return undefined;
    // Titles outside a series sit under a "Stand-Alone Title" pseudo-series.
    const seriesName = page.firstText("h1 .series-name");
    const series = seriesName !== undefined && !isStandAlone(seriesName) ? seriesName : undefined;
    const position = series === undefined ? undefined : seriesIndex(page);
    const identifiers = [];
    const rawIsbn = page.labelled('.product-isbn [aria-hidden="true"]', "ISBN #:");
    const isbn = rawIsbn === undefined ? undefined : normalizeIdentifier("isbn", rawIsbn);
    if (isbn !== undefined && /^[0-9]{13}$/.test(isbn)) {
        const made = identifier("isbn", isbn);
        if (made !== undefined)
            identifiers.push(made);
    }
    const hit = {
        productId: id,
        title: name,
        origin: "details",
        publisher: PUBLISHER,
        genres: genreLabels(page.labelled(".product-genre", "Genre:")),
        abridgement: "unknown",
        workKind: "book",
        expressionKind: "dramatisation",
        mediaKind: "audio",
        identifiers,
        credits: [
            ...creditsFromNames(page.texts('.product-author [itemprop="author"]'), "author"),
            // A dramatisation's voices are its narration: the flat views show them
            // as narrators, as the other stores list a full cast.
            ...creditsFromNames(page.attributeValues("Starring"), "narrator"),
        ],
        seriesEntries: seriesEntries(series, position, series === undefined ? undefined : seriesLink(page)),
        explicitness: "unknown",
    };
    const url = page.meta('meta[property="og:url"]');
    if (url !== undefined && isHttps(url))
        hit.url = url;
    const cover = page.attr('link[itemprop="image"]', "href");
    if (cover !== undefined && isHttps(cover))
        hit.coverUrl = fullSizeImage(cover);
    const synopsis = description(page);
    if (synopsis !== undefined)
        hit.description = synopsis;
    const running = page.labelled(".product-runningtime", "Approximate Running Time:");
    const minutes = running === undefined ? undefined : runningMinutes(running);
    if (minutes !== undefined)
        hit.lengthMinutes = BigInt(minutes);
    const released = page.labelled(".product-releasedate", "Release Date:");
    const date = released === undefined ? undefined : releaseDate(released);
    if (date !== undefined)
        hit.publishedAt = date;
    const currency = page.meta('meta[property="product:price:currency"]');
    const amount = page.meta('meta[property="product:price:amount"]');
    const cents = amount === undefined ? undefined : decimalCents(amount);
    if (currency !== undefined &&
        /^[A-Z]{3}$/.test(currency) &&
        cents !== undefined &&
        cents <= MAX_PRICE_CENTS) {
        hit.priceCents = BigInt(cents);
        hit.currency = currency;
        if (currency === "USD")
            hit.priceLabel = dollars(cents);
    }
    const { score, count } = rating(page);
    if (score !== undefined)
        hit.ratingOverall = score;
    if (count !== undefined)
        hit.ratingCount = BigInt(count);
    // The page's own sample player; other players on the page (store
    // promotions) are for other titles.
    const sampleRaw = page.attr(".product-media-player audio", "src");
    const sample = sampleRaw === undefined ? undefined : sampleUrl(sampleRaw);
    if (sample !== undefined)
        hit.sampleUrl = bucketAddress(sample);
    return hit;
}
/** The store's sample bucket, as its pages link it: a path on the shared S3 host. */
const SAMPLES_ON_SHARED_HOST = "https://s3.amazonaws.com/graphicaudiosamples/";
/** The same bucket under its own host, the one `[capabilities.media_hosts]` lists. */
const SAMPLES_ON_OWN_HOST = "https://graphicaudiosamples.s3.amazonaws.com/";
/**
 * A sample's address under the sample bucket's own host. The shared S3 host
 * serves everyone's buckets, so the manifest does not ask for it.
 *
 * @param url - The sample's address, as {@link sampleUrl} accepts it.
 * @returns The same file under the bucket's host, or `url` itself when it is
 *   not in that bucket.
 */
function bucketAddress(url) {
    return url.startsWith(SAMPLES_ON_SHARED_HOST)
        ? SAMPLES_ON_OWN_HOST + url.slice(SAMPLES_ON_SHARED_HOST.length)
        : url;
}
