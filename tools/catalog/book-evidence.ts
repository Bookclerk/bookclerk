/** Private evidence for checking ranked work candidates against their published metadata. */
import { DISPLAY, PUBLIC_FIELDS, type PublicField } from "./field-search.ts";

/** The effective values of one published work or one confirmed edition. */
export type Values = Partial<Record<PublicField, string[]>>;

/** The first entry is work-wide. Subsequent entries are independent editions. */
export interface Evidence {
  /** Never join facts from two different editions to satisfy one set of filters. */
  parts: Values[];
  /** When an exceptional work was capped, no negative assertion can be proven. */
  truncated: boolean;
}

/** Bytes reserved after the display row's NUL. A pointer never enters a response. */
export const REF_BYTES = 37;
/** Maximum transfer for one unusually large work. */
export const MAX_EVIDENCE = 256 * 1024;
/** Maximum size of one packed base object. */
export const EVIDENCE_PART = 16 * 1024 * 1024;

/** Check both the byte budget and the key before trusting a reference in a work label. */
export function evidenceRef(row: Uint8Array) {
  if (row.length !== DISPLAY || row.indexOf(0) < 0 || row.indexOf(0) >= DISPLAY - REF_BYTES)
    return undefined;
  const ref = row.subarray(DISPLAY - REF_BYTES);
  const view = new DataView(ref.buffer, ref.byteOffset, ref.length);
  const length = view.getUint32(1);
  if (!length || length > MAX_EVIDENCE) return undefined;
  if (ref[0] === 1) {
    const part = view.getUint32(5),
      offset = view.getUint32(9);
    if (offset < 1 || offset + length > EVIDENCE_PART) return undefined;
    return { path: "evidence-" + part + ".bin", offset, length };
  }
  if (ref[0] === 2) {
    const digest = Array.from(ref.subarray(5), (x) => x.toString(16).padStart(2, "0")).join("");
    return { path: "corrections/" + digest + ".bin", offset: 0, length };
  }
  return undefined;
}

/** Parse one identity-bound projection. Reject unknown fields and deeply nested data. */
export function parseEvidence(id: string, bytes: Uint8Array): Evidence | undefined {
  if (!bytes.length || bytes.length > MAX_EVIDENCE) return undefined;
  try {
    const data: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
    if (!Array.isArray(data) || data.length !== 3 || data[0] !== id || typeof data[1] !== "boolean")
      return undefined;
    const parts: unknown = data[2];
    if (!Array.isArray(parts) || !parts.length || parts.length > 4096) return undefined;
    for (const part of parts) {
      if (typeof part !== "object" || part === null || Array.isArray(part)) return undefined;
      for (const [field, values] of Object.entries(part))
        if (
          !PUBLIC_FIELDS.some((f) => f === field) ||
          !Array.isArray(values) ||
          values.some((v) => typeof v !== "string")
        )
          return undefined;
    }
    return { parts, truncated: data[1] };
  } catch {
    return undefined;
  }
}
