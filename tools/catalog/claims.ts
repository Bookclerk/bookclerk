// Claims that must be made once: an import's claim on a generation name
// (docs/adr/global-catalog.md#open-library-import), and leases on work
// only one run may do at a time (#fingerprint-files).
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

  /**
   * Takes a lease, or renews one this holder has. A lease is for work only
   * one run may do at a time, such as the fingerprint fold's rewrite of
   * its manifest; unlike a claim it ends, so a run that died does not
   * block the next for good.
   *
   * @param key - What is leased, such as `leases/fingerprint-fold`.
   * @param holder - Who asks, a name no other run uses.
   * @param now - Current time, whole seconds since the Unix epoch.
   * @param seconds - How long the lease lasts from now.
   * @returns True when the holder has the lease until `now + seconds`;
   *   false when another holder's lease has not ended.
   */
  async lease(key: string, holder: string, now: number, seconds: number): Promise<boolean> {
    const held = await this.ctx.storage.get<{ holder: string; until: number }>(key);
    if (held !== undefined && held.holder !== holder && held.until > now) return false;
    await this.ctx.storage.put(key, { holder, until: now + seconds });
    return true;
  }

  /**
   * Renews a lease only if no other holder has had it since this holder
   * took it. A run asks this before it rewrites what the lease guards: its
   * own lease may have ended while it worked, and another run may have
   * come and gone in that time, which taking the lease again would not
   * show.
   *
   * @param key - What is leased.
   * @param holder - Who asks.
   * @param now - Current time, whole seconds since the Unix epoch.
   * @param seconds - How long the lease lasts from now; 0 gives it up.
   * @returns True when the holder was the last to take the lease and has
   *   it until `now + seconds`; false when another holder took it since.
   */
  async renew(key: string, holder: string, now: number, seconds: number): Promise<boolean> {
    const held = await this.ctx.storage.get<{ holder: string; until: number }>(key);
    if (held?.holder !== holder) return false;
    await this.ctx.storage.put(key, { holder, until: now + seconds });
    return true;
  }
}
