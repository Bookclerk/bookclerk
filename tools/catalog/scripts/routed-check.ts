/** Reader-side consistency checks for each payload before a selection is eligible for release. */
import {
  SearchRows,
  TERM_PAGE,
  findTerm,
  readCenters,
  rowBytes,
  termPage,
} from "../search-files.ts";
import {
  leafLocations,
  LOCATION_BYTES,
  splitLists,
  type Block,
  type Layer,
  type Routing,
} from "../search-routing.ts";

/** Require a gap-free partition of every physical row file, including the final cluster. */
function coverage(bytes: Uint8Array, layer: Layer, dims: number) {
  const windows = layer.rows.map(() => new Map<number, number>());
  const stride = 4096 * (dims + LOCATION_BYTES);
  for (let i = 0; i < bytes.length; i += stride) {
    for (const { shard, first, end } of leafLocations(
      bytes.subarray(i, i + stride),
      layer.rows,
      dims,
    )) {
      const ranges = windows[shard]!;
      if (ranges.has(first)) throw new Error("duplicate cluster");
      ranges.set(first, end);
    }
  }
  windows.forEach((ranges, slot) => {
    let next = 0;
    for (const first of [...ranges.keys()].sort((a, b) => a - b)) {
      if (first !== next) throw new Error("non-contiguous work clusters");
      next = ranges.get(first)!;
    }
    if (next * rowBytes(dims) !== layer.rows[slot]!.bytes)
      throw new Error("incomplete work clusters");
  });
}

/** Exercise the production lookup and posting reader for the first term of each nonempty page. */
function pages(bytes: Uint8Array, layer: Layer, slot: number) {
  const file = layer.terms[slot]!;
  for (let i = 0; i < file.pages; i += TERM_PAGE) {
    const page = bytes.subarray(i, i + TERM_PAGE);
    const view = new DataView(page.buffer, page.byteOffset, page.byteLength);
    if (!view.getUint32(0, true)) continue;
    const key = [view.getUint32(4, true), view.getUint32(8, true)] as const;
    const entry = findTerm(page, key, file.bytes - file.pages);
    if (
      !entry ||
      key[1] % layer.terms.length !== slot ||
      termPage(key, file.pages / TERM_PAGE) !== i / TERM_PAGE
    )
      throw new Error("misrouted term");
    if (!entry.length) continue;
    const start = file.pages + entry.offset;
    splitLists(bytes.subarray(start, start + entry.length), layer.rows.length, () => undefined);
  }
}

/** One serving object and the readback check for its role. */
interface Check {
  /** Expected size and digest. */
  block: Block;
  /** Apply the same decoding rules as the Worker. */
  inspect: (bytes: Uint8Array) => void;
}

/** Enumerate the complete serving graph, omitting the private builder's checkpoints. */
export function releaseChecks({ layers, dims }: Routing) {
  const checks: Check[] = [];
  for (const layer of layers) {
    const { rows, terms, router } = layer;
    if (router) {
      checks.push({
        block: router.root,
        inspect: (bytes) => {
          if (!readCenters(bytes, { dims, ...router })) throw new Error("invalid root centers");
        },
      });
      checks.push({ block: router.leaves, inspect: (bytes) => coverage(bytes, layer, dims) });
    }
    for (const block of rows)
      checks.push({
        block,
        inspect: (bytes) => {
          const file = new SearchRows(0, bytes, dims);
          for (const i of [0, Math.floor(file.count / 2), file.count - 1])
            if (!file.work(i)?.title) throw new Error("invalid work row");
        },
      });
    for (const [slot, block] of terms.entries())
      checks.push({ block, inspect: (bytes) => pages(bytes, layer, slot) });
  }
  return checks;
}
