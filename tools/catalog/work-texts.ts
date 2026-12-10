// The text each work is embedded from (docs/adr/global-catalog.md#vectors).
//
// scripts/export-texts.ts reads the record files and writes one line per
// work, in id order, for an embedding job outside Cloudflare; that job
// writes vectors in the same order, which scripts/pack-vectors.ts packs
// into vector files (vector-pack.ts). A work's text is its title, its
// authors' names and its subjects: what a person would type to find it.
// Works with no title (known only from their editions' links) have no
// text. Sans-IO.

import type { PersonData, WorkData } from "./records.ts";

/** Most authors named in a work's text. */
export const TEXT_AUTHORS = 4;

/** Most subjects in a work's text. */
export const TEXT_SUBJECTS = 8;

/**
 * A work's embedding text.
 *
 * @param work - The work's record.
 * @param names - Person names by catalog id; authors missing from it are left out.
 * @returns "Title by A, B. Subject; Subject", or undefined when the work has no title.
 */
export function workText(work: WorkData, names: ReadonlyMap<string, string>): string | undefined {
  const title = work.title.trim();
  if (title === "") return undefined;
  const authors = work.authors
    .map((id) => names.get(id)?.trim() ?? "")
    .filter((name) => name !== "")
    .slice(0, TEXT_AUTHORS);
  const subjects = work.subjects
    .map((s) => s.trim())
    .filter((s) => s !== "")
    .slice(0, TEXT_SUBJECTS);
  let text = authors.length === 0 ? title : `${title} by ${authors.join(", ")}`;
  if (subjects.length > 0) text += `. ${subjects.join("; ")}`;
  return text;
}

/**
 * A person's name as texts use it.
 *
 * @param person - The person's record.
 * @returns The name, or undefined when empty.
 */
export function personName(person: PersonData): string | undefined {
  const name = person.name.trim();
  return name === "" ? undefined : name;
}
