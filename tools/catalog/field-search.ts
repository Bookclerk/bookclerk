/** Explicit metadata filters over immutable B2 posting blocks. Only the request handler sees raw terms. */
import { normalizeIsbn, normalizeOclc } from "./identifiers.ts";
import { changedHits, changedRows, itemKey, type FieldRelease } from "./field-updates.ts";
import { DISPLAY, COLLECTIONS, fieldRoot, displayRow, type Collection } from "./field-format.ts";
export { DISPLAY, COLLECTIONS, fieldRoot, displayRow, type Collection } from "./field-format.ts";
import { fieldLanguage, languageOfTag } from "./languages.ts";
import { foldedWords, omittedWord, scriptTerms } from "./search-terms.ts";
import type { RangeReader } from "./search.ts";

/** Public metadata only. Addresses, credentials, intake records and raw transcripts have no fields. */
export const PUBLIC_FIELDS = [
  "category",
  "editionTitle",
  "title",
  "subtitle",
  "author",
  "subject",
  "genre",
  "series",
  "position",
  "description",
  "plot",
  "chapter",
  "name",
  "alias",
  "born",
  "died",
  "bio",
  "publisher",
  "published",
  "year",
  "language",
  "media",
  "pages",
  "seconds",
  "narrator",
  "translator",
  "isbn",
  "asin",
  "olid",
  "oclc",
  "apple",
  "librivox",
  "identifier",
  "scheme",
  "award",
  "source",
  "abridged",
  "explicit",
  "serial",
  "host",
  "guest",
  "person",
  "role",
  "place",
  "country",
  "license",
  "season",
  "number",
  "kind",
  "notes",
  "show",
  "video",
  "captions",
  "transcript",
  "medium",
  "related",
  "translation",
  "dramatic",
  "generated",
  "trailer",
  "soundbite",
] as const;
/** An allowed posting family. */
export type PublicField = (typeof PUBLIC_FIELDS)[number];
/** Fields for which punctuation and numeric boundaries carry meaning. */
const exact = new Set<PublicField>([
  "isbn",
  "asin",
  "olid",
  "oclc",
  "apple",
  "librivox",
  "identifier",
  "related",
  "published",
  "position",
  "born",
  "died",
  "year",
  "number",
  "seconds",
  "pages",
  "season",
  "language",
  "scheme",
]);
/** Directory entries carry a 128-bit lookup key and six unsigned integers. */
export const ENTRY = 40;
/** Three integers per directory page, then the collection size. */
export const FIELD_MAP = 65536 * 12 + 4;
/** Number of display rows per B2 object. */
export const ROWS = 16384;
/** Sorted row numbers in one posting block. */
export const BLOCK = 4096;
/** Number of bytes per directory at most. */
export const MAX_DIRECTORY = 4 * 1024 * 1024;
/** Consistent lookup keys for indexing and querying. */
export function fieldTerms(field: PublicField, value: string): string[] {
  let text = value.normalize("NFKC").trim().toLowerCase();
  if (field === "isbn") text = normalizeIsbn(text) ?? text.replace(/[\s-]+/g, "");
  if (field === "oclc") text = normalizeOclc(text) ?? text;
  if (field === "language") {
    text =
      fieldLanguage(text) ??
      (/^[a-z]{2,3}(-[a-z0-9]+)*$/.test(text) ? languageOfTag(text) : undefined) ??
      text;
  }
  const words = exact.has(field)
    ? [field === "identifier" ? text.replace(/[\s-]+/g, "") : text]
    : scriptTerms(text, foldedWords);
  return words.filter(Boolean).map((word) => field + "\0" + word);
}
/** Refuse partial tokenization on input. Verbatim codes and dates have separate limits. */
export function filterTerms(field: PublicField, value: string) {
  return !exact.has(field) && omittedWord(value) ? [] : fieldTerms(field, value);
}

/** Validate the only inputs used to plan a search. */
export function parseFields(body: string) {
  let input: unknown;
  try {
    input = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (!input || typeof input !== "object" || Array.isArray(input)) return undefined;
  const { collection, fields, limit = 10, cursor, ...rest } = input as Record<string, unknown>;
  if (
    Object.keys(rest).length ||
    !COLLECTIONS.some((v) => v === collection) ||
    !fields ||
    typeof fields !== "object" ||
    Array.isArray(fields) ||
    typeof limit !== "number" ||
    !Number.isInteger(limit) ||
    limit < 1 ||
    limit > 20
  )
    return undefined;
  if (
    cursor !== undefined &&
    (typeof cursor !== "string" ||
      !/^[a-z0-9-]{1,64}(?:~[a-z0-9-]{1,64})?:[0-9]{1,10}$/.test(cursor))
  )
    return undefined;
  const terms = new Set<string>();
  const names = Object.keys(fields);
  if (!names.length || names.length > 6) return undefined;
  for (const [name, raw] of Object.entries(fields)) {
    const flag = [
      "video",
      "explicit",
      "serial",
      "abridged",
      "dramatic",
      "transcript",
      "captions",
      "generated",
    ].includes(name);
    const numeric = [
      "year",
      "pages",
      "season",
      "number",
      "seconds",
      "position",
      "show",
      "apple",
      "librivox",
    ].includes(name);
    const text =
      (flag && typeof raw === "boolean") || (numeric && Number.isSafeInteger(raw))
        ? String(raw)
        : raw;
    if (flag && text !== "true" && text !== "false") return undefined;
    const field = PUBLIC_FIELDS.find((f) => f === name);
    if (!field || typeof text !== "string" || text.length > 256 || /[\u0000-\u001f]/u.test(text))
      return undefined;
    const keys = filterTerms(field, text);
    if (!keys.length) return undefined;
    for (const key of keys) terms.add(key);
  }
  if (terms.size > 12) return undefined;
  return { collection: collection as Collection, terms: [...terms], names, limit, cursor };
}

/** Check a block before constructing a storage key or allocating a read. */
export function fieldBlock(bytes: Uint8Array, at: number, count: number) {
  if (!Number.isInteger(at) || at < 0 || at % ENTRY !== 0 || at + ENTRY > bytes.length)
    return undefined;
  const view = new DataView(bytes.buffer, bytes.byteOffset + at, ENTRY);
  const first = view.getUint32(16),
    last = view.getUint32(20),
    part = view.getUint32(24),
    offset = view.getUint32(28),
    cardinality = view.getUint16(32),
    length = view.getUint16(34),
    size = view.getUint32(36);
  if (
    first > last ||
    last >= count ||
    part > 65535 ||
    offset % 4 ||
    length % 4 ||
    length < 4 ||
    length > BLOCK * 4 ||
    size > 16 * 1024 * 1024 ||
    (cardinality !== 0 &&
      (size === 0 ||
        cardinality > BLOCK ||
        cardinality >= last - first + 1 ||
        length !== 4 * Math.ceil((last - first + 1) / 32) ||
        length >= 4 * cardinality)) ||
    (size === 0 ? offset !== 0 || length / 4 !== last - first + 1 : offset + length > size) ||
    length / 4 > last - first + 1
  )
    return undefined;
  return { first, last, part, offset, length, size, cardinality };
}

/** Compare one complete posting digest with a query key. */
function order(bytes: Uint8Array, at: number, key: Uint8Array) {
  for (let j = 0; j < 16; j++) {
    const diff = bytes[at + j]! - key[j]!;
    if (diff) return diff;
  }
  return 0;
}

/** Fetch 20 KiB around the estimated position in a large, hash-sorted directory.
 * Common terms can span many blocks. Use the estimate only when both ends
 * prove that no block belonging to this key can be outside the slice.
 */
async function directory(
  key: Uint8Array,
  length: number,
  read: (offset: number, size: number) => Promise<Uint8Array>,
) {
  const entries = length / ENTRY;
  const width = 512;
  if (entries > 2 * width) {
    // Bytes 0 and 1 select the directory. The next two estimate the key's rank within it.
    const rank = Math.floor((entries * (key[2]! * 256 + key[3]!)) / 65536);
    const first = Math.min(Math.max(0, rank - width / 2), entries - width);
    const page = await read(first * ENTRY, width * ENTRY);
    if (page.length !== width * ENTRY) throw new Error("short field directory");
    if (
      (first === 0 || order(page, 0, key) < 0) &&
      (first + width === entries || order(page, page.length - ENTRY, key) > 0)
    )
      return page;
  }
  const page = await read(0, length);
  if (page.length !== length) throw new Error("short field directory");
  return page;
}

/** Find the first posting block whose last row has not been passed. */
function seek(bytes: Uint8Array, key: Uint8Array, start: number, count: number) {
  if (bytes.length % ENTRY || bytes.length > MAX_DIRECTORY) throw new Error("bad field directory");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let lo = 0,
    hi = bytes.length / ENTRY;
  while (lo < hi) {
    const i = Math.floor((lo + hi) / 2),
      comparison = order(bytes, i * ENTRY, key);
    if (comparison < 0 || (comparison === 0 && view.getUint32(i * ENTRY + 20) < start)) lo = i + 1;
    else hi = i;
  }
  if (lo * ENTRY === bytes.length || order(bytes, lo * ENTRY, key) !== 0) return undefined;
  const block = fieldBlock(bytes, lo * ENTRY, count);
  if (!block) throw new Error("bad posting range");
  return block;
}

/** Validate a bitmap once. Only enumerate set bits if it is the shortest candidate list. */
export function bitmapPosting(bytes: Uint8Array, first: number, last: number, cardinality: number) {
  if (
    !Number.isInteger(cardinality) ||
    cardinality < 1 ||
    cardinality > BLOCK ||
    bytes.length !== 4 * Math.ceil((last - first + 1) / 32) ||
    bytes.length >= 4 * cardinality
  )
    throw new Error("bad bitmap size");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  let count = 0;
  for (let pos = 0; pos < bytes.length; pos += 4) {
    let word = view.getUint32(pos, true);
    // Reject set bits beyond the final row, including alignment padding.
    const width = last - first + 1 - pos * 8;
    if (width < 32 && word >>> width) throw new Error("bitmap padding");
    word -= (word >>> 1) & 0x55555555;
    word = (word & 0x33333333) + ((word >>> 2) & 0x33333333);
    count += Math.imul((word + (word >>> 4)) & 0x0f0f0f0f, 0x01010101) >>> 24;
  }
  const has = (id: number) =>
    id >= first && id <= last && (bytes[(id - first) >>> 3]! & (1 << ((id - first) & 7))) !== 0;
  if (count !== cardinality || !has(first) || !has(last)) throw new Error("bad bitmap contents");
  return {
    length: count,
    has,
    /** Iterate matches in ascending order.
     * @yields One absolute row ID.
     */
    *rows() {
      for (let pos = 0; pos < bytes.length; pos += 4) {
        let word = view.getUint32(pos, true);
        while (word) {
          yield first + 8 * pos + 31 - Math.clz32(word & -word);
          word &= word - 1;
        }
      }
    },
  };
}

/** Unpack one sorted list with a strict bound on the number of rows. */
function posting(bytes: Uint8Array, block: NonNullable<ReturnType<typeof fieldBlock>>) {
  if (bytes.length !== block.length) throw new Error("short posting list");
  if (block.cardinality) return bitmapPosting(bytes, block.first, block.last, block.cardinality);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const ids = new Set<number>();
  let previous = -1;
  for (let i = 0; i < bytes.length; i += 4) {
    const id = view.getUint32(i);
    if (previous >= id) throw new Error("unordered posting");
    previous = id;
    ids.add(id);
  }
  if (view.getUint32(0) !== block.first || previous !== block.last)
    throw new Error("wrong posting bounds");
  return { length: ids.size, has: (id: number) => ids.has(id), rows: () => ids.values() };
}

/** One request may reuse a block in a later round, page or lookup. */
export type PostingPages = Map<string, { offset: number; bytes: Promise<Uint8Array> }>;

type PostingRange = NonNullable<ReturnType<typeof fieldBlock>> & { path: string; tag: string };
type LoadedPosting = ReturnType<typeof posting> & { tag: string };

/** Combine only required, contiguous bytes of one key in one object. Tag each member
 * in the request cache before awaiting the read, including for other lookups in flight. */
async function readPosting(
  rounds: PostingRange[][],
  index: number,
  loaded: PostingPages,
  read: RangeReader,
) {
  const block = rounds[0]![index]!;
  let batch = loaded.get(block.tag);
  if (!batch) {
    const members = [block];
    let length = block.length;
    for (const round of rounds.slice(1)) {
      const next = round[index]!;
      if (next.tag === members.at(-1)!.tag) continue;
      if (
        next.path !== block.path ||
        next.size !== block.size ||
        next.offset !== block.offset + length ||
        loaded.has(next.tag)
      )
        break;
      members.push(next);
      length += next.length;
    }
    const bytes = read(block.path, block.offset, length, block.size).then((data) => {
      if (data.length !== length) throw new Error("short posting list");
      return data;
    });
    batch = { offset: block.offset, bytes };
    for (const member of members) loaded.set(member.tag, batch);
  }
  const offset = block.offset - batch.offset;
  const part = (await batch.bytes).subarray(offset, offset + block.length);
  return { ...posting(part, block), tag: block.tag };
}

/** The shortest posting from an earlier round can prove later reads are inevitable.
 * Only plan ahead if it still drives the cursor and the page cannot fill by then,
 * even if every candidate matches. Recheck membership and bounds in the normal loop. */
function planRounds(
  blocks: (start: number) => PostingRange[],
  ranges: PostingRange[],
  shortest: LoadedPosting | undefined,
  start: number,
  left: number,
  remaining: number,
) {
  const rounds = [ranges];
  // Cap repeated enumeration of a sparse posting, even on long runs of misses.
  if (!shortest || shortest.length > 64) return rounds;
  const length = (block: PostingRange) => block.cardinality || block.length / 4;
  while (rounds.length < remaining) {
    const current = rounds.at(-1)!;
    const first = current.filter((b) => b.size).sort((a, b) => length(a) - length(b))[0];
    if (first?.tag !== shortest.tag) break;
    const low = Math.max(start, ...current.map((b) => b.first));
    const high = Math.min(...current.map((b) => b.last));
    let next: number | undefined;
    for (const id of shortest.rows()) {
      if (id > high) {
        next = id;
        break;
      }
      if (id >= low && --left === 0) return rounds;
    }
    if (next === undefined) break;
    const future = blocks(next);
    if (
      future.length !== ranges.length ||
      Math.max(next, ...future.map((b) => b.first)) > Math.min(...future.map((b) => b.last))
    )
      break;
    rounds.push(future);
    start = next;
  }
  return rounds;
}

/** At most six finished maps per isolate, without sharing request-scoped promises. */
export class FieldMaps {
  /** One active generation per collection. */
  private readonly maps = new Map<Collection, { root: string; bytes: Uint8Array }>();
  /** Fetch the small directory once per release. */
  async load(collection: Collection, root: string, read: RangeReader) {
    const existing = this.maps.get(collection);
    if (existing?.root === root) return existing.bytes;
    const bytes = await read(root + "sizes.bin", 0, FIELD_MAP, FIELD_MAP);
    if (bytes.length !== FIELD_MAP) throw new Error("bad field sizes");
    this.maps.set(collection, { root, bytes });
    return bytes;
  }
}

/** Compute exactly the same directory keys for lookup and the optional absence check. */
async function postingKeys(terms: readonly string[]) {
  return Promise.all(
    terms.map(async (term) =>
      new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(term))).slice(
        0,
        16,
      ),
    ),
  );
}

/** Resolve key locations with the ordinary bounds checks, sharing identical directory reads. */
async function postingLists(root: string, view: DataView, keys: Uint8Array[], read: RangeReader) {
  const dirs = new Map<string, Promise<Uint8Array>>();
  return Promise.all(
    keys.map(async (key) => {
      const index = new DataView(key.buffer).getUint16(0);
      const prefix = (index >>> 4).toString(16).padStart(3, "0");
      const offset = view.getUint32(index * 12),
        length = view.getUint32(index * 12 + 4),
        size = view.getUint32(index * 12 + 8);
      if (
        offset % ENTRY ||
        size > MAX_DIRECTORY * 16 ||
        offset + length > size ||
        length % ENTRY ||
        length > MAX_DIRECTORY
      )
        throw new Error("unsafe field directory");
      if (!length) return undefined;
      const data = await directory(key, length, (start, n) => {
        const tag = index + "@" + start + "+" + n;
        let dir = dirs.get(tag);
        if (!dir) {
          dir = read(root + prefix + ".idx", offset + start, n, size);
          dirs.set(tag, dir);
        }
        return dir;
      });
      return { prefix, key, data };
    }),
  );
}

/** An absent mandatory field key excludes every base row. A page with zero matches cannot prove that. */
export async function absentFilter(
  term: string,
  generation: string,
  read: RangeReader,
  maps: FieldMaps,
) {
  const root = fieldRoot("work", generation);
  const [sizes, keys] = await Promise.all([maps.load("work", root, read), postingKeys([term])]);
  const view = new DataView(sizes.buffer, sizes.byteOffset, sizes.byteLength);
  const [list] = await postingLists(root, view, keys, read);
  return !list || !seek(list.data, list.key, 0, view.getUint32(FIELD_MAP - 4));
}

/** Search one immutable collection with bounded work even on very broad intersections. */
export async function searchFields(
  query: NonNullable<ReturnType<typeof parseFields>>,
  release: string | FieldRelease,
  read: RangeReader,
  maps = new FieldMaps(),
  capture?: (id: string, row: Uint8Array) => void,
  loaded: PostingPages = new Map(),
) {
  const { terms, collection, cursor } = query;
  const generation = typeof release === "string" ? release : release.base + "~" + release.update;
  const root = fieldRoot(collection, typeof release === "string" ? release : release.base);
  if (cursor && !cursor.startsWith(generation + ":")) return undefined;
  const [sizes, changed, keys] = await Promise.all([
    maps.load(collection, root, read),
    typeof release === "string" ? undefined : changedRows(collection, release, read),
    postingKeys(terms),
  ]);
  const view = new DataView(sizes.buffer, sizes.byteOffset, sizes.byteLength);
  const count = view.getUint32(FIELD_MAP - 4);
  const offsetRows = changed?.size ?? 0;
  const position = cursor ? Number(cursor.split(":")[1]) : 0;
  if (cursor && position >= count + offsetRows) return undefined;
  const added =
    changed && position < offsetRows
      ? changedHits(changed, keys, position, query.limit)
      : undefined;
  const limit = query.limit - (added?.results.length ?? 0);
  if (capture && changed && added)
    for (const item of added.results) {
      const id = itemKey(item);
      capture(id, changed.get(id)!.bytes.subarray(0, DISPLAY));
    }
  if (added && !limit)
    return {
      generation,
      collection,
      matchedFields: query.names,
      results: added.results,
      next: added.at < count + offsetRows ? generation + ":" + added.at : null,
    };
  let start = Math.max(0, position - offsetRows);
  const lists = await postingLists(root, view, keys, read);
  const blocks = (start: number) =>
    lists.flatMap((list) => {
      if (!list) return [];
      const block = seek(list.data, list.key, start, count);
      if (!block) return [];
      const path = root + list.prefix + "-" + block.part + ".bin";
      const tag = path + "@" + block.offset + "+" + block.length;
      return [{ ...block, path, tag }];
    });
  const hits: number[] = [];
  let shortest: LoadedPosting | undefined;
  const maxRounds = 4;
  for (let round = 0; round < maxRounds && start < count && hits.length < limit; round++) {
    const valid = blocks(start);
    if (valid.length !== terms.length) {
      start = count;
      break;
    }
    const low = Math.max(start, ...valid.map((b) => b.first));
    const high = Math.min(...valid.map((b) => b.last));
    if (high < low) {
      start = low;
      continue;
    }
    const rounds = planRounds(
      blocks,
      valid,
      shortest,
      start,
      limit - hits.length,
      maxRounds - round,
    );
    const pages = await Promise.all(
      // Contiguous spans already constrain low and high.
      valid.flatMap((block, i) => (block.size ? [readPosting(rounds, i, loaded, read)] : [])),
    );
    pages.sort((a, b) => a.length - b.length);
    shortest = pages[0];
    const other = pages.slice(1);
    start = high + 1;
    const candidates =
      pages[0]?.rows() ??
      Array.from({ length: Math.min(limit - hits.length, high - low + 1) }, (_, i) => low + i);
    for (const id of candidates) {
      // The next sparse row can be millions of records away. No earlier
      // row beyond this intersection is in the shortest sorted list.
      if (id > high) {
        start = id;
        break;
      }
      if (id >= low && other.every((page) => page.has(id))) hits.push(id);
      if (hits.length === limit) {
        start = id + 1;
        break;
      }
    }
  }
  // Bridge the smallest gaps first. Cap extra transfer per response, and
  // never cross a display object boundary or return an unrequested row.
  const gaps = hits
    .flatMap((id, i) => {
      const prior = hits[i - 1];
      if (prior === undefined || Math.floor(prior / ROWS) !== Math.floor(id / ROWS)) return [];
      return [{ id, gap: id - prior - 1 }];
    })
    .sort((a, b) => a.gap - b.gap);
  const join = new Set<number>();
  let spare = 4;
  for (const { id, gap } of gaps) {
    if (gap > spare) break;
    join.add(id);
    spare -= gap;
  }
  const groups: { first: number; length: number; offsets: number[] }[] = [];
  for (const id of hits) {
    const last = groups.at(-1);
    if (last && join.has(id)) {
      last.length = id - last.first + 1;
      last.offsets.push(id - last.first);
    } else groups.push({ first: id, length: 1, offsets: [0] });
  }
  const results = (
    await Promise.all(
      groups.map(async ({ first, length, offsets }) => {
        const part = Math.floor(first / ROWS);
        const bytes = await read(
          root + "rows-" + part + ".bin",
          (first % ROWS) * DISPLAY,
          length * DISPLAY,
          Math.min(ROWS, count - part * ROWS) * DISPLAY,
        );
        if (bytes.length !== length * DISPLAY) throw new Error("short field result");
        return offsets.map((i) => {
          const row = displayRow(bytes.subarray(i * DISPLAY, (i + 1) * DISPLAY), collection);
          if (!row) throw new Error("invalid field display");
          if (capture && !changed?.has(itemKey(row)))
            capture(itemKey(row), bytes.subarray(i * DISPLAY, (i + 1) * DISPLAY));
          return row;
        });
      }),
    )
  ).flat();
  return {
    generation,
    collection,
    matchedFields: query.names,
    results: changed
      ? [...(added?.results ?? []), ...results.filter((row) => !changed.has(itemKey(row)))]
      : results,
    next: start < count ? generation + ":" + (start + offsetRows) : null,
  };
}
