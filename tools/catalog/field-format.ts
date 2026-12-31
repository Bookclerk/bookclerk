/** Shared public row format for base indexes and cumulative changes. */
import { formatId, parseId } from "./ids.ts";
/** Public collections. Each can advance independently. */
export const COLLECTIONS = ["work", "edition", "person", "series", "show", "episode"] as const;
/** An independently built metadata index. */
export type Collection = (typeof COLLECTIONS)[number];
/** Bytes in the fixed-width UTF-8 display row. */
export const DISPLAY = 256;
/** Root of a single immutable release. */
export function fieldRoot(collection: Collection, generation: string) {
  if (!/^[a-z0-9-]{1,64}$/.test(generation)) throw new Error("invalid field generation");
  return "fields/v1/" + collection + "/" + generation + "/";
}
/** Parse one length-bounded result. Reconstruct a public shape, discarding extra properties. */
export function displayRow(bytes: Uint8Array, collection: Collection) {
  if (bytes.length !== DISPLAY) return undefined;
  try {
    const end = bytes.indexOf(0);
    const input: unknown = JSON.parse(
      new TextDecoder("utf-8", { fatal: true }).decode(end === -1 ? bytes : bytes.subarray(0, end)),
    );
    if (!Array.isArray(input) || input.length !== 2) return undefined;
    const [id, title] = input;
    if (typeof title !== "string" || typeof id !== "string") return undefined;
    if (collection === "episode") {
      if (!/^[0-9a-f]{32}$/.test(id)) return undefined;
      const show = Number.parseInt(id.slice(0, 16), 16);
      if (!Number.isSafeInteger(show) || show <= 0) return undefined;
      return { id: id.slice(16), title, show };
    }
    if (collection === "show") {
      if (!/^[1-9][0-9]{0,15}$/.test(id) || !Number.isSafeInteger(Number(id))) return undefined;
    } else {
      const parsed = parseId(id);
      if (parsed?.kind !== collection || formatId(parsed) !== id) return undefined;
    }
    return { id, title };
  } catch {
    return undefined;
  }
}
