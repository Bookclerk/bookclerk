// A generation of changes over the base
// (docs/adr/global-catalog.md#open-library-updates).
//
// Between two full imports of Open Library, one generation of changes holds
// every record that changed since the base's dump, in the same layout as the
// base. Each new dump replaces it whole, so a reader joins at most two sets
// of files. Sans-IO.

import type { NameEntry } from "./name-runs.ts";
import { RECORD_KINDS } from "./records.ts";

/** Kinds that are a record's own statement, replaced when the record changed. */
const OWN_KINDS: ReadonlySet<number> = new Set([
  RECORD_KINDS.edition,
  RECORD_KINDS.work,
  RECORD_KINDS.person,
  RECORD_KINDS.workDescription,
  RECORD_KINDS.editionDescription,
]);

/** Kinds that say what a changed record now is. */
const STATE_KINDS: ReadonlySet<number> = new Set([
  RECORD_KINDS.edition,
  RECORD_KINDS.work,
  RECORD_KINDS.person,
  RECORD_KINDS.removed,
]);

/**
 * Tells which keys a read of the changes settled when it stopped early. The
 * last key read may miss some of its entries. They come in a fixed order, a
 * description, the record, then its links, so the record itself tells that
 * no statement of its own is missing, and a description alone does not.
 *
 * @param changes - The entries read, in key order.
 * @returns A test of a key: true when every change of its own record was
 *   read, so the base's record may answer or was replaced.
 */
export function settledKeys(changes: readonly NameEntry[]): (key: string) => boolean {
  const last = changes[changes.length - 1]?.key ?? "";
  const stated = changes.some((e) => e.key === last && STATE_KINDS.has(e.kind));
  return (key) => key < last || (key === last && stated);
}

/**
 * Joins record entries of the base with those of the changes, read under
 * the same keys.
 *
 * - A record the changes hold replaces the base's, its description
 *   included: a description the record lost is gone.
 * - A work keeps the base's links to its editions and to look-alike works,
 *   and gains the changes'. An edition moved to another work stays listed
 *   under its old one until the next full import, since a dump does not say
 *   where it was; the edition's own record names the right work.
 * - A removed record takes everything under its key with it, other sources'
 *   statements included, as the next full import would.
 *
 * @param base - The base's entries and other sources'.
 * @param changes - The changes' entries.
 * @returns The entries a reader answers from.
 */
export function overlayRecords(
  base: readonly NameEntry[],
  changes: readonly NameEntry[],
): NameEntry[] {
  if (changes.length === 0) return [...base];
  const own = new Set<string>();
  const removed = new Set<string>();
  const links = new Set<string>();
  const link = (e: NameEntry, kind: number): string => `${kind} ${e.key} ${e.cid.join()}`;
  for (const e of changes) {
    if (e.kind === RECORD_KINDS.removed) removed.add(e.key);
    else if (STATE_KINDS.has(e.kind)) own.add(e.key);
    else if (!OWN_KINDS.has(e.kind)) links.add(link(e, e.kind));
  }
  const kept = base.filter((e) => {
    if (OWN_KINDS.has(e.kind)) return !own.has(e.key);
    // A changed edition is linked anew, and says anew whether it is audio.
    if (e.kind === RECORD_KINDS.audioEdition) return !links.has(link(e, RECORD_KINDS.editionOf));
    return !links.has(link(e, e.kind));
  });
  return [...kept, ...changes].filter((e) => !removed.has(e.key));
}
