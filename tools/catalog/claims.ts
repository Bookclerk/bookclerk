// Claims that must be made once: an import's claim on a generation name
// (docs/adr/global-catalog.md#open-library-import).
//
// B2 does not accept conditional writes, so the bucket cannot refuse a
// second writer itself. This Durable Object, one instance named `claims`,
// serializes the check and the write instead.

import { DurableObject } from "cloudflare:workers";

/**
 * Whether two byte strings are equal.
 *
 * @param a - First.
 * @param b - Second.
 * @returns True when they hold the same bytes.
 */
function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((v, i) => v === b[i]);
}

/** Records claims; the first writer of a key wins. */
export class CatalogClaims extends DurableObject {
  /**
   * Records a claim unless another is held.
   *
   * @param key - What is claimed, such as `claims/ol-2026-12-01.json`.
   * @param bytes - The claim, naming its holder.
   * @returns True when this call recorded it, or the same bytes were
   *   already recorded (the holder retrying); false when another holds it.
   */
  async putIfAbsent(key: string, bytes: Uint8Array): Promise<boolean> {
    // The object's input gate keeps the read and the write together.
    const held = await this.ctx.storage.get<Uint8Array>(key);
    if (held === undefined) {
      await this.ctx.storage.put(key, bytes);
      return true;
    }
    return sameBytes(new Uint8Array(held), bytes);
  }
}
