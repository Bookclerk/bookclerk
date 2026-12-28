/**
 * What there is of a work: the formats it comes in, the versions of each
 * (another reader, a full cast, an abridgement, another language), and the
 * editions of each version, which differ only in who published them and when.
 *
 * @module
 */
import type { Edition, StoreEdition, WorkDetail, WorkFormat } from "@/lib/api";
import type { CatalogTitle } from "@/lib/catalogTitle";
import { WORK_FORMATS, isAudioFormat } from "@/lib/formats";
import { languageName } from "@/lib/recording";

/**
 * Whether the library has an edition: someone holds it, or its file is here.
 *
 * @param edition - The edition.
 * @returns True when it does.
 */
export function hasEdition(edition: Edition): boolean {
  return (
    edition.acquire_status === "acquired" || edition.listings.some((l) => l.holdings.length > 0)
  );
}

/**
 * The editions of a work in one format, those the library has first and,
 * among them, those whose file is here.
 *
 * @param work - The work.
 * @param format - The format.
 * @returns The editions; otherwise in the work's own order.
 */
export function editionsIn(work: WorkDetail, format: WorkFormat): Edition[] {
  const rank = (e: Edition) => (e.acquire_status === "acquired" ? 0 : hasEdition(e) ? 1 : 2);
  return work.editions.filter((e) => e.format === format).sort((a, b) => rank(a) - rank(b));
}

/**
 * A work as one format of it alone, for what a page says and does of that
 * format.
 *
 * @param work - The work.
 * @param format - The format; `null` leaves the work as it is.
 * @returns The work with only the editions of {@link editionsIn}.
 */
export function workIn(work: WorkDetail, format: WorkFormat | null): WorkDetail {
  return format === null ? work : { ...work, editions: editionsIn(work, format) };
}

/**
 * Whether an edition is the one a store sells as a product. A product id
 * means something only at its store: another may use it for something else.
 *
 * @param edition - The edition.
 * @param product - The store and its product id.
 * @returns True when a listing of the edition is that product.
 */
function soldAs(edition: Edition, product: StoreEdition): boolean {
  return edition.listings.some(
    (l) =>
      (l.store ?? l.plugin_key) === product.source.trim() &&
      l.product_id.trim() === product.product_id.trim(),
  );
}

/**
 * The format a store's title of a work is in: that of the edition it names,
 * else what the stores mostly sell, an audiobook.
 *
 * @param work - The work.
 * @param title - The title, by its products and identifiers.
 * @returns The format, or `null` for a work without editions.
 */
export function formatOfTitle(
  work: WorkDetail,
  title: Pick<CatalogTitle, "asin" | "isbn" | "store_editions"> | null,
): WorkFormat | null {
  const products = title?.store_editions ?? [];
  const ids = [title?.asin?.trim(), title?.isbn?.trim()].filter(Boolean);
  const named =
    work.editions.find((e) => products.some((product) => soldAs(e, product))) ??
    work.editions.find((e) => e.identifiers?.some((id) => ids.includes(id.value)));
  if (named) return named.format;
  const formats = WORK_FORMATS.filter((f) => work.editions.some((e) => e.format === f));
  return formats[0] ?? null;
}

/** One format of a work. */
export interface BookFormat {
  /** The format. */
  format: WorkFormat;
  /** Whether the library has the work in it. */
  held: boolean;
  /** Whether a file of it is here. */
  acquired: boolean;
  /** How long it is in minutes, for what is listened to. */
  minutes: number | null;
  /** How many versions there are of it. */
  versions: number;
}

/**
 * The formats of a work, in the order of the tabs.
 *
 * @param work - The work.
 * @returns One entry per format it has an edition in.
 */
export function bookFormats(work: WorkDetail): BookFormat[] {
  return WORK_FORMATS.flatMap((format) => {
    const editions = editionsIn(work, format);
    if (editions.length === 0) return [];
    return [
      {
        format,
        held: editions.some(hasEdition),
        acquired: editions.some((e) => e.acquire_status === "acquired"),
        minutes: editions.find((e) => e.duration_minutes !== null)?.duration_minutes ?? null,
        versions: versionsOf(work, format).length,
      },
    ];
  });
}

/**
 * The format a book's page opens in: the one asked for, else the one of the
 * store's product the address names, else the first the library has, else
 * the first there is.
 *
 * @param work - The work.
 * @param asked - The format the address names, when it names one.
 * @param product - The store product the address names, when it names one.
 * @returns The format, or `null` for a work without editions.
 */
export function openingFormat(
  work: WorkDetail,
  asked: WorkFormat | null,
  product?: StoreEdition | null,
): WorkFormat | null {
  const formats = bookFormats(work);
  if (asked && formats.some((f) => f.format === asked)) return asked;
  const named = product ? work.editions.find((e) => soldAs(e, product)) : undefined;
  return named?.format ?? (formats.find((f) => f.held) ?? formats[0])?.format ?? null;
}

/** One version of a work in one format, and its editions. */
export interface BookVersion {
  /** What tells it from the others; stable while the page is open. */
  key: string;
  /** What it is, such as `Read by Simon Vance`. */
  name: string;
  /** What else tells it apart, such as `Abridged` and `German`. */
  about: string[];
  /** Its language's code, when known. */
  language: string | null;
  /** Whether the library has it. */
  held: boolean;
  /** How long it is in minutes, when known. */
  minutes: number | null;
  /** Its editions, those the library has first. */
  editions: Edition[];
}

/** Most readers a version's name lists. */
const NAMED_READERS = 3;

/**
 * Names as a sentence lists them, the long tail counted.
 *
 * @param names - The names.
 * @returns For example `Ann Lee, Bo Ray`.
 */
function listed(names: readonly string[]): string {
  if (names.length <= NAMED_READERS) return names.join(", ");
  return `${names.slice(0, NAMED_READERS).join(", ")} and ${names.length - NAMED_READERS} more`;
}

/**
 * What an edition's version is called.
 *
 * @param edition - The edition.
 * @param format - Its format.
 * @returns For example `Read by Ann Lee`.
 */
function versionName(edition: Edition, format: WorkFormat): string {
  const readers = edition.narrators ?? [];
  if (edition.expression_kind === "dramatisation") return "Full cast, dramatized";
  if (isAudioFormat(format)) {
    if (readers.length > 0) return `Read by ${listed(readers)}`;
    return edition.expression_kind === "original_audio" ? "Original recording" : "Audiobook";
  }
  return format === "comic" ? "Comic" : "Full text";
}

/**
 * What tells an edition's version from the others of its format.
 *
 * @param edition - The edition.
 * @returns The same text for two editions of one version.
 */
function versionKey(edition: Edition): string {
  const readers = (edition.narrators ?? []).map((name) => name.trim().toLowerCase()).sort();
  return JSON.stringify([
    edition.expression_kind,
    edition.language?.toLowerCase() ?? "",
    // Stores seldom say that a book is whole.
    edition.abridgement === "abridged",
    // Nobody named: only the catalog knows whether two are one recording.
    readers.length > 0 || edition.media_kind !== "audio" ? readers : edition.expression_id,
  ]);
}

/**
 * The versions of a work in one format, those the library has first.
 *
 * Two expressions the stores describe alike (one reader, one language, both
 * whole) are one version here: a patron could not tell them apart.
 *
 * @param work - The work.
 * @param format - The format.
 * @returns The versions; otherwise in the work's own order.
 */
export function versionsOf(work: WorkDetail, format: WorkFormat): BookVersion[] {
  const groups = new Map<string, Edition[]>();
  for (const edition of editionsIn(work, format)) {
    const key = versionKey(edition);
    groups.set(key, [...(groups.get(key) ?? []), edition]);
  }
  return [...groups].map(([key, editions]) => {
    const first = editions[0]!;
    return {
      key,
      name: versionName(first, format),
      about: [
        first.abridgement === "abridged"
          ? "Abridged"
          : isAudioFormat(format) && editions.some((e) => e.abridgement === "unabridged")
            ? "Unabridged"
            : null,
        first.language ? languageName(first.language) : null,
      ].filter((part) => part !== null),
      language: first.language,
      held: editions.some(hasEdition),
      minutes: editions.find((e) => e.duration_minutes !== null)?.duration_minutes ?? null,
      editions,
    };
  });
}

/**
 * Parts versions into those listed at once and those in other languages,
 * which a patron asks for. What the library has is always listed.
 *
 * @param versions - The versions, those the library has first.
 * @returns Both parts, in order.
 */
export function foldLanguages(versions: readonly BookVersion[]): {
  shown: BookVersion[];
  folded: BookVersion[];
} {
  const main = versions[0]?.language?.toLowerCase();
  const isShown = (v: BookVersion) =>
    v.held || !main || !v.language || v.language.toLowerCase() === main;
  return { shown: versions.filter(isShown), folded: versions.filter((v) => !isShown(v)) };
}

/**
 * The languages of versions in words, each once.
 *
 * @param versions - The versions.
 * @returns For example `German and Spanish`.
 */
export function languagesOf(versions: readonly BookVersion[]): string {
  const names = [
    ...new Set(versions.flatMap((v) => (v.language ? [languageName(v.language)] : []))),
  ];
  const last = names.pop();
  return names.length > 0 ? `${names.join(", ")} and ${last}` : (last ?? "");
}
