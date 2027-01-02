/** Synopsis-only nearest neighbors for plain descriptions of a book. */
import {
  SearchRows,
  ROW_TITLE,
  centersBytes,
  readCenters,
  closenessTo,
  copyKey,
  rowBytes,
} from "./search-files.ts";
import {
  bookKey,
  keyedBook,
  roundScore,
  type FoundBook,
  type RangeReader,
  type SearchVector,
} from "./search.ts";

/** Header and size from one verified, immutable offline build. */
export interface PlotLayout {
  /** Relative object key, never supplied by callers. */
  path: string;
  /** Number of credited works with a synopsis. */
  works: number;
  /** Number of semantic partitions. */
  clusters: number;
  /** A small second scan of well-known works, independent of the nearest clusters. */
  head: number;
  /** Pinned embedding model revision. */
  revision: string;
  /** Dimensions of each embedding. */
  dims: number;
}

/** Rotate only with the corresponding public work fields and routed release. */
export const PLOT_ROUTING =
  "6243c5023578fa9d84da3e28e57f9db86d48b238fa618df59f62d2b07d1ac42b.193404";
const INDEX: PlotLayout = {
  path: "search/plots/v1/2383815514a2ea6fa6bf5eaad8e903a96b688398dc9bee9e442fbce4031ed8b2.bin",
  works: 1711150,
  clusters: 3364,
  head: 4096,
  dims: 384,
  revision: "656703fd5d0233fd20b19f2375fb2a9e",
};

/** The activity byte is logarithmic, with saturation. Never apply a rating multiplier. */
function nearest(groups: readonly SearchRows[], query: Float32Array, limit: number) {
  const top: { rows: SearchRows; at: number; score: number }[] = [];
  for (const rows of groups) {
    const similarity = rows.closeness(query);
    for (const [at, cosine] of similarity.entries()) {
      if (!Number.isFinite(cosine) || cosine < 0.25 || cosine > 1.001) continue;
      const reach = rows.marks(at).recommended / 255;
      const score = cosine + 0.24 * reach;
      if (top.length === limit && score <= top[limit - 1]!.score) continue;
      top.push({ rows, at, score });
      top.sort((a, b) => b.score - a.score);
      if (top.length > limit) top.pop();
    }
  }
  return top.flatMap(({ rows, at, score }) => {
    const work = rows.work(at);
    if (!work?.title.trim() || !work.authors[0]?.trim()) return [];
    const { id, title, authors } = work;
    // A final four-byte code point may not fit. Only complete titles
    // can be checked against the stored hash of the full title.
    const bytes = new TextEncoder().encode(title).length;
    if (
      bytes > ROW_TITLE ||
      (bytes <= ROW_TITLE - 4 && work.copyKey !== copyKey(title, authors[0]!))
    )
      return [];
    return [
      keyedBook({ id, title, authors, score: roundScore(Math.min(0.93, score)) }, work.copyKey),
    ];
  });
}

/**
 * Share the query vector with ordinary retrieval. Search the full catalog's
 * closest partitions alongside a small, contiguous sample of widely read works.
 * Reserve independent places so either channel can supply an unexpected book.
 */
export async function searchPlots(
  query: SearchVector,
  read: RangeReader,
  layout: PlotLayout = INDEX,
): Promise<FoundBook[]> {
  const { path, works, head, dims } = layout;
  if (
    query.revision !== layout.revision ||
    query.vector.length !== dims ||
    !query.vector.every(Number.isFinite)
  )
    return [];
  const meta = { ...layout, sample: 0 };
  const start = centersBytes(meta);
  const width = rowBytes(dims);
  const size = start + (head + works) * width;
  const rows = async (first: number, count: number) => {
    const bytes = await read(path, start + first * width, count * width, size);
    if (bytes.length !== count * width) throw Error("Incomplete synopsis rows");
    return new SearchRows(first, bytes, dims);
  };
  const partitions = async () => {
    const header = await read(path, 0, start, size);
    if (header.length !== start) throw Error("Incomplete synopsis directory");
    const directory = readCenters(header, meta);
    if (!directory) return undefined;
    const { starts, centers, centerUnits } = directory;
    const scores = closenessTo(query.vector, centers, centerUnits);
    const best = Array.from(scores.keys())
      .filter((i) => starts[i + 1]! > starts[i]!)
      .sort((a, b) => scores[b]! - scores[a]!);
    // Never fetch an unbounded range, even for skewed or corrupt clusters.
    const pages: Promise<SearchRows>[] = [];
    let left = 2400;
    for (const i of best) {
      const first = starts[i]!;
      // Within a cluster rows retain their hashed work-ID order. Sample a
      // prefix of a large cluster instead of skipping the closest one.
      const count = Math.min(starts[i + 1]! - first, left, 1200);
      pages.push(rows(head + first, count));
      left -= count;
      if (pages.length === 5 || !left) break;
    }
    // Preserve cluster order for equal scores, regardless of read order.
    return (await Promise.allSettled(pages)).flatMap((page) =>
      page.status === "fulfilled" ? [page.value] : [],
    );
  };
  const [sample, clusters] = await Promise.all([
    rows(0, head).catch(() => undefined),
    partitions(),
  ]);
  // A valid directory is mandatory even for the independent sample.
  if (!clusters) return [];
  const result = new Map<string, FoundBook>();
  for (const book of [
    ...nearest(clusters, query.vector, 6),
    ...nearest(sample ? [sample] : [], query.vector, 5),
  ])
    result.set(book.id, book);
  return [...result.values()];
}

/** Preserve exact titles, reward agreement and keep a single copy per author/title. */
export function combinePlots(
  books: readonly FoundBook[],
  plots: readonly FoundBook[],
  limit: number,
) {
  if (!plots.length || books[0]?.score === 1) return books;
  const combined = new Map(books.map((b) => [b.id, b]));
  for (const plot of plots) {
    const prior = combined.get(plot.id);
    combined.set(
      plot.id,
      prior
        ? keyedBook(
            {
              ...prior,
              score: Math.max(
                prior.score,
                roundScore(Math.min(0.959, Math.max(prior.score, plot.score) + 0.07)),
              ),
            },
            bookKey(plot),
          )
        : plot,
    );
  }
  const copies = new Set<bigint>();
  return [...combined.values()]
    .sort((a, b) => b.score - a.score)
    .filter((b) => {
      const key = bookKey(b);
      if (copies.has(key)) return false;
      copies.add(key);
      return true;
    })
    .slice(0, limit);
}
