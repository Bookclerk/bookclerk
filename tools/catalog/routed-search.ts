/** Route words and meaning once per generation, then score the selected physical rows together. */
import {
  BOOK_READS,
  BOOK_WEIGHING,
  MAX_SEARCH,
  foundBooks,
  wantedOf,
  weighRows,
  wordLists,
  type Found,
  type RangeReader,
  type RowSet,
  type SearchVector,
  type WordDirectory,
  type WordLists,
} from "./search.ts";
import {
  TERM_PAGE,
  closenessTo,
  findTerm,
  readCenters,
  rowBytes,
  termPage,
  vectorUnit,
  type Centers,
  type TermEntry,
} from "./search-files.ts";
import { termHash } from "./search-terms.ts";
import {
  LOCATION_BYTES,
  leafLocations,
  parseRouting,
  routingKey,
  selection,
  splitLists,
  type Block,
  type Dictionary,
  type Layer,
  type Routing,
} from "./search-routing.ts";

/** One global cap on the size of the fine centers considered. */
const FINE_BYTES = 2 * 1024 * 1024;
/** Limit fanout even when few fine centers are populated. */
const PROBES = 16;
/** For short pages with strong name evidence, still score two semantic neighborhoods. */
const NAME_PROBES = 2;

/** Keep only completed routing data across calls. No query material or in-flight promises. */
export class RoutingCache {
  /** One selected generation per isolate. */
  private current?: { pin: string; manifest: Routing; roots: Map<string, Centers> };

  /** Verify the pinned manifest before constructing any path from it. */
  async get(pin: string, read: RangeReader) {
    if (this.current?.pin === pin) return this.current;
    const { id, bytes } = selection(pin);
    const data = await read(routingKey(id), 0, bytes, bytes);
    const digest = await crypto.subtle.digest("SHA-256", data);
    const actual = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join(
      "",
    );
    const manifest = parseRouting(data);
    if (!manifest || actual !== id) throw new Error("invalid search generation");
    this.current = { pin, manifest, roots: new Map() };
    return this.current;
  }
}

/** Stage immutable ranges through one shared per-request queue with a hard byte ceiling. */
function budgeted(fetch: RangeReader): RangeReader {
  let available = 6,
    remaining = 24 * 1024 * 1024,
    ranges = 900;
  const wait: (() => void)[] = [];
  return async (path, offset, length, size) => {
    if (
      --ranges < 0 ||
      !size ||
      offset < 0 ||
      length < 1 ||
      offset + length > size ||
      length > remaining
    )
      throw new Error("routed search read outside budget");
    remaining -= length;
    if (available) available--;
    else await new Promise<void>((resolve) => wait.push(resolve));
    try {
      const bytes = await fetch(path, offset, length, size);
      if (bytes.length !== length) throw new Error("short search read");
      return bytes;
    } finally {
      const next = wait.shift();
      if (next) next();
      else available++;
    }
  };
}

/** One page per term hash across all shards. Resolve each posting only after budget selection. */
function directory(layer: Layer, dims: number, read: RangeReader): WordDirectory {
  const owners = new Map<TermEntry, Dictionary>();
  const pages = new Map<string, Promise<Uint8Array>>();
  return {
    works: layer.rows.reduce((n, row) => n + row.bytes / rowBytes(dims), 0),
    titles: "ranked",
    lookup: (terms) =>
      Promise.all(
        terms.map(async (term) => {
          const hash = termHash(term);
          const block = layer.terms[hash[1] % layer.terms.length];
          if (!block) return { length: 0, offset: 0, works: 0 };
          const offset = termPage(hash, block.pages / TERM_PAGE) * TERM_PAGE;
          const key = block.id + "." + offset;
          let page = pages.get(key);
          if (!page) {
            page = read(routingKey(block.id), offset, TERM_PAGE, block.bytes);
            pages.set(key, page);
          }
          const entry = findTerm(await page, hash, block.bytes - block.pages);
          if (!entry) return { length: 0, offset: 0, works: 0 };
          owners.set(entry, block);
          return entry;
        }),
      ),
    posting: (entry) => {
      const block = owners.get(entry);
      if (!block) throw new Error("unmapped search posting");
      return read(routingKey(block.id), block.pages + entry.offset, entry.length, block.bytes);
    },
  };
}

/** Decode global posting groups into shard-local lists without more object reads. */
async function postings(
  text: string,
  { layers, dims }: Routing,
  read: RangeReader,
  selected: (hasTitle: boolean, matched: number, words: number) => void,
) {
  const global = await wordLists(
    text.slice(0, MAX_SEARCH),
    layers.map((l) => directory(l, dims, read)),
    BOOK_READS.postingBytes,
    BOOK_WEIGHING,
    { distinct: 5, coverage: 0.75, selected },
  );
  if (!global) return undefined;
  return layers.flatMap((layer, i) => {
    const out = layer.rows.map(() => [] as WordLists[number][]);
    for (const { list, ...score } of global[i] ?? [])
      splitLists(list, out.length, (slot, list) => out[slot]!.push({ list, ...score }));
    return out;
  });
}

/** A candidate range of leaf centers in a single layer. */
interface Probe {
  /** Immutable leaf payload. */
  file: Block;
  /** Base physical shard index. */
  base: number;
  /** Files this layer may reference. */
  rows: readonly Block[];
  /** Byte interval within file. */
  offset: number;
  /** Whole center records to read, in bytes. */
  length: number;
  /** Cosine against the query. */
  score: number;
}

/** Select the best coarse groups globally. No per-shard directory requests. */
async function semantic(
  { layers, dims, revision }: Routing,
  read: RangeReader,
  roots: Map<string, Centers>,
  vector: Promise<SearchVector | undefined>,
  probes: Promise<number>,
) {
  const made = await vector;
  if (!made || made.revision !== revision || made.vector.length !== dims) return [];
  const stride = dims + LOCATION_BYTES;
  const choices: Probe[] = [];
  const projected: ReturnType<typeof leafLocations>[] = layers.flatMap((l) => l.rows.map(() => []));
  let start = 0,
    sample: Centers | undefined;
  for (const { rows, router } of layers) {
    if (!router) continue;
    const { root, leaves } = router;
    let centers = roots.get(root.id);
    if (!centers) {
      const data = await read(routingKey(root.id), 0, root.bytes, root.bytes);
      centers = readCenters(data, { ...router, dims });
      if (!centers) throw new Error("invalid search root");
      roots.set(root.id, centers);
    }
    sample ??= centers;
    const { starts } = centers;
    const scores = closenessTo(made.vector, centers.centers, centers.centerUnits);
    scores.forEach((score, i) => {
      const offset = starts[i]! * stride;
      const length = starts[i + 1]! * stride - offset;
      if (length) choices.push({ file: leaves, base: start, rows, offset, length, score });
    });
    start += rows.length;
  }
  let left = Math.floor(FINE_BYTES / stride) * stride;
  const groups = choices.sort((a, b) => b.score - a.score).slice(0, await probes);
  await Promise.all(
    groups.map(async ({ file, base, rows, offset, length }) => {
      const size = Math.min(left, length);
      left -= size;
      if (!size) return;
      const bytes = await read(routingKey(file.id), offset, size, file.bytes);
      for (const item of leafLocations(bytes, rows, dims)) projected[base + item.shard]!.push(item);
    }),
  );
  return projected.map((items, slot): Centers => {
    items.sort((a, b) => a.first - b.first);
    const bytes = new Int8Array(items.length * dims);
    items.forEach(({ vector }, i) => bytes.set(vector, i * dims));
    return {
      starts: Uint32Array.from(items, (x) => x.first),
      ends: Uint32Array.from(items, (x) => x.end),
      centers: bytes,
      centerUnits: Float32Array.from(items, (x) => vectorUnit(x.vector)),
      sample: slot === 0 ? sample!.sample : new Int8Array(),
      sampleUnits: slot === 0 ? sample!.sampleUnits : new Float32Array(),
    };
  });
}

/** Shared completed data only. Tests can supply their own isolate. */
const cache = new RoutingCache();

/** Serve a single ranked list across the base, additions and tombstones. */
export async function routedSearch(
  text: string,
  limit: number,
  vector: Promise<SearchVector | undefined>,
  pin: string,
  readRange: RangeReader,
  isolated: RoutingCache = cache,
  alignClusters = false,
): Promise<Found> {
  const read = budgeted(readRange);
  const { manifest, roots } = await isolated.get(pin, read);
  const { layers, dims, revision } = manifest;
  const wanted = wantedOf(limit);
  const reads = { ...BOOK_READS };
  // Embedding, root centers and term pages run together. Only the fine centers
  // wait for term selection, never for the postings themselves. A title in an
  // older layer could have been removed, so leave those searches at full width.
  let select!: (count: number) => void;
  const probes = new Promise<number>((resolve) => {
    select = resolve;
  });
  const adaptive = wanted <= 10 && !layers.some((layer) => layer.replaces.length);
  if (!adaptive) select(PROBES);
  const lists = postings(text, manifest, read, (hasTitle, matched, words) => {
    const narrow = adaptive && hasTitle && matched > 0 && matched * 2 >= words;
    if (narrow) reads.nearClusters = NAME_PROBES;
    select(narrow ? NAME_PROBES : PROBES);
  }).finally(() => select(0)); // Unblock a waiting root on directory failure.
  let centers: ReturnType<typeof semantic> | undefined;
  let ordinal = 0;
  const sets = layers.flatMap(({ rows }, i) => {
    const hidden = new Set(layers.slice(i + 1).flatMap((layer) => layer.replaces));
    return rows.map((block): RowSet => {
      const slot = ordinal++;
      return {
        manifest: { works: block.bytes / rowBytes(dims), dims, revision },
        read: (file, offset, length) => {
          if (file !== "works") throw new Error("unrouted search read");
          return read(routingKey(block.id), offset, length, block.bytes);
        },
        centers: async () =>
          (await (centers ??= semantic(manifest, read, roots, vector, probes)))[slot],
        ...(hidden.size ? { gone: async () => (id: string) => hidden.has(id) } : {}),
        titles: "ranked",
        alignClusters,
        routed: true,
      };
    });
  });
  const { candidates, meaning } = await weighRows(
    text,
    wanted,
    vector,
    sets,
    reads,
    BOOK_WEIGHING,
    lists,
  );
  return foundBooks(candidates, wanted, meaning);
}
