/** Capacity affects admission only. Query planning and ranking never see a tier. */
import type { AccessToken, Tier } from "./access.ts";

/** Short, per-isolate bursts on an authenticated key, in addition to the minute quota. */
export const CONCURRENT: Readonly<Record<Tier, number>> = { basic: 3, contributor: 6, steward: 12 };

/** No network state or query text. Forget the key when its last request completes. */
export class SearchCapacity {
  private readonly counts = new Map<string, number>();
  private readonly active = new WeakMap<Request, string>();

  /** Admit a verified search if its caller has a slot in this isolate. */
  enter(request: Request, { key, tier }: AccessToken): boolean {
    const held = this.counts.get(key) ?? 0;
    if (held >= CONCURRENT[tier] || this.active.has(request)) return false;
    this.counts.set(key, held + 1);
    this.active.set(request, key);
    return true;
  }

  /** Release on success, refusal, disconnect or exception. */
  leave(request: Request): void {
    const key = this.active.get(request);
    if (key === undefined) return;
    this.active.delete(request);
    const held = this.counts.get(key) ?? 0;
    if (held <= 1) this.counts.delete(key);
    else this.counts.set(key, held - 1);
  }
}

/**
 * Resolve an operator-managed capacity grant after proving ownership of the key.
 * Ordinary ephemeral plugin sessions do not perform this read.
 *
 * @param db - Intake binding. Absent on the private search preview.
 * @param key - Verified digest of the API client's public key.
 * @param now - Current time in whole seconds.
 * @returns An unexpired elevation or undefined. Never trust a tier from a request.
 */
export async function capacityGrant(db: D1Database | undefined, key: string, now: number) {
  if (!db) return undefined;
  const row = await db
    .prepare("SELECT tier, expires FROM catalog_capacity WHERE key_id = ? AND expires > ?")
    .bind(key, now)
    .first<{ tier: Tier; expires: number }>();
  if (
    !row ||
    (row.tier !== "contributor" && row.tier !== "steward") ||
    !Number.isSafeInteger(row.expires)
  )
    return undefined;
  return row;
}
