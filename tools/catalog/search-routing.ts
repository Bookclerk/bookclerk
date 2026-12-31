/** Sans-IO format shared by the offline book router and the Worker. */
import { centersBytes, rowBytes, TERM_PAGE } from "./search-files.ts";
import { MODEL_PATTERN, REVISION_PATTERN } from "./vector-files.ts";

/** Each row object fits a whole-object read and each work ordinal fits a u16. */
export const SHARD_ROWS = 65536;
/** Upper bound on reranking work even with the maximum number of layers. */
export const MAX_LAYERS = 3;
/** Replace overlays with a compact snapshot beyond this many changed works. */
export const MAX_CHANGES = 16384;
/** Immutable directory size limit, including the tombstones of all layers. */
export const ROUTING_BYTES = 2 * 1024 * 1024;
/** Bytes per posting group before the shard-local delta-encoded list. */
export const LIST_HEADER = 6;
/** Leaf record before a signed center vector: shard number, first row, end row. */
export const LOCATION_BYTES = 10;
/** SHA-256 ids never contain any part of a user query or source path. */
export const OBJECT_ID = /^[0-9a-f]{64}$/;

/** One immutable payload. */
export interface Block {
  /** SHA-256 of the entire object. */
  readonly id: string;
  /** Byte count, for bounds and whole-object reads. */
  readonly bytes: number;
}

/** Hash table at the start of the object, lists after it. */
export interface Dictionary extends Block {
  /** Length in bytes of all term pages. */
  readonly pages: number;
}

/** Directory of fine clusters, grouped by their coarse centers. */
export interface Router {
  /** Coarse centers, offsets into leaves and a global work sample. */
  readonly root: Block;
  /** Fine centers with physical addresses of their work ranges. */
  readonly leaves: Block;
  /** Number of fine centers. */
  readonly works: number;
  /** Number of coarse centers. */
  readonly clusters: number;
  /** Training-independent sample of real works. */
  readonly sample: number;
}

/** Ordered physical shards with a single inverted index over all of them. */
export interface Layer {
  /** Digest of the private, offline dependency directory for future builds. */
  readonly dependencies?: string;
  /** Shard addresses in the order used by both directories. */
  readonly rows: readonly Block[];
  /** Partitioned by the low half of the term hash. */
  readonly terms: readonly Dictionary[];
  /** Null only for a deletion-only layer. */
  readonly router: Router | null;
  /** Updated and deleted work ids hidden in every older layer. */
  readonly replaces: readonly string[];
}

/** One immutable selection. Layers are oldest first and share a single vector space. */
export interface Routing {
  /** Version of the routing files, independent of single-set generation names. */
  readonly version: 1;
  /** Embedding model name. */
  readonly model: string;
  /** Revision accepted for comparing a query by meaning. */
  readonly revision: string;
  /** Vector width in bytes. */
  readonly dims: number;
  /** One base and bounded immutable additions. */
  readonly layers: readonly Layer[];
}

/** Relative key of either a staged manifest or an immutable content block. */
export function routingKey(id: string) {
  if (!OBJECT_ID.test(id)) throw new Error("invalid search object");
  return "search/routed/v1/" + id;
}

/** Only object-shaped JSON has these named fields. */
function object(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

/** A positive safe integer within a fixed limit. */
function count(n: unknown, max: number): n is number {
  return typeof n === "number" && Number.isInteger(n) && n > 0 && n <= max;
}

/** An authenticated object reference with no caller-selected path. */
function block(value: unknown): value is Block {
  return (
    object(value) &&
    typeof value.id === "string" &&
    OBJECT_ID.test(value.id) &&
    count(value.bytes, 64 * 1024 * 1024)
  );
}

/** Validate memory bounds and all positional assumptions before issuing any reads. */
function layer(value: unknown, dims: number, base: boolean): value is Layer {
  if (!object(value)) return false;
  const { rows, terms, router, replaces, dependencies } = value;
  if (
    dependencies !== undefined &&
    (typeof dependencies !== "string" || !OBJECT_ID.test(dependencies))
  )
    return false;
  const stride = rowBytes(dims);
  if (
    !Array.isArray(rows) ||
    rows.length > 2048 ||
    !rows.every(
      (r: unknown) => block(r) && r.bytes % stride === 0 && r.bytes / stride <= SHARD_ROWS,
    ) ||
    !Array.isArray(terms) ||
    terms.length > 2048 ||
    !Array.isArray(replaces) ||
    replaces.length > MAX_CHANGES ||
    !replaces.every((s: unknown) => typeof s === "string" && /^[0-9a-f]{32}$/.test(s))
  )
    return false;
  if (
    base
      ? replaces.length || !rows.length
      : !replaces.length ||
        rows.reduce((n: number, b: Block) => n + b.bytes / stride, 0) > replaces.length
  )
    return false;
  if (!rows.length) return !terms.length && router === null;
  if (
    !terms.length ||
    !terms.every(
      (t: unknown) => object(t) && block(t) && count(t.pages, t.bytes) && t.pages % TERM_PAGE === 0,
    )
  )
    return false;
  if (!object(router)) return false;
  const { root, leaves, clusters, sample, works } = router;
  return (
    block(root) &&
    block(leaves) &&
    count(works, 160000) &&
    count(clusters, 2048) &&
    count(sample, 1024) &&
    leaves.bytes === works * (LOCATION_BYTES + dims) &&
    root.bytes === centersBytes({ clusters, sample, dims })
  );
}

/** Validate the selection from bounded UTF-8 bytes. No paths are accepted from the file. */
export function parseRouting(bytes: Uint8Array): Routing | undefined {
  if (bytes.length > ROUTING_BYTES) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    return undefined;
  }
  if (!object(value)) return undefined;
  const { version, model, revision, dims, layers } = value;
  if (
    version !== 1 ||
    typeof model !== "string" ||
    !MODEL_PATTERN.test(model) ||
    typeof revision !== "string" ||
    !REVISION_PATTERN.test(revision) ||
    !count(dims, 512) ||
    dims < 16 ||
    !Array.isArray(layers) ||
    !count(layers.length, MAX_LAYERS)
  )
    return undefined;
  const valid: Layer[] = [];
  for (const item of layers) {
    if (!layer(item, dims, !valid.length)) return undefined;
    valid.push(item);
  }
  return { version, model, revision, dims, layers: valid };
}

/** Parse the pinned manifest digest and exact byte count from the Worker configuration. */
export function selection(value: string): Block {
  const [id, size, ...rest] = value.split(".");
  if (
    !id ||
    !OBJECT_ID.test(id) ||
    !size ||
    !/^[1-9]\d{0,6}$/.test(size) ||
    !count(Number(size), ROUTING_BYTES) ||
    rest.length
  )
    throw new Error("invalid routed search selection");
  return { id, bytes: Number(size) };
}

/** Split one term's global posting into sorted nonempty shard-local lists without copying. */
export function splitLists(
  bytes: Uint8Array,
  shards: number,
  add: (index: number, list: Uint8Array) => void,
) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  let last = -1;
  for (let at = 0; at < bytes.length;) {
    if (bytes.length - at < LIST_HEADER) throw new Error("short global posting header");
    const slot = view.getUint16(at, true);
    const size = view.getUint32(at + 2, true);
    at += LIST_HEADER;
    if (slot <= last || slot >= shards || size < 2 || size > bytes.length - at)
      throw new Error("invalid global posting address");
    add(slot, bytes.subarray(at, at + size));
    last = slot;
    at += size;
  }
}

/** Read selected coarse buckets and check each interval against its own physical file. */
export function leafLocations(bytes: Uint8Array, rows: readonly Block[], dims: number) {
  const stride = LOCATION_BYTES + dims;
  if (bytes.length % stride || bytes.length > 4 * 1024 * 1024)
    throw new Error("invalid search centers");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  const locations = [];
  for (let at = 0; at < bytes.length; at += stride) {
    const shard = view.getUint16(at, true);
    const first = view.getUint32(at + 2, true);
    const end = view.getUint32(at + 6, true);
    const file = rows[shard];
    if (!file || first >= end || end * rowBytes(dims) > file.bytes)
      throw new Error("invalid search cluster range");
    locations.push({
      shard,
      first,
      end,
      vector: new Int8Array(bytes.buffer, bytes.byteOffset + at + LOCATION_BYTES, dims),
    });
  }
  return locations;
}
