import { COPY_PROFILES, copyKey } from "@/lib/copyProfiles";
import type { OutputCopy, StoredCopy } from "@/lib/api";

/**
 * What a stored copy is called: its format and quality as the convert menu
 * writes them, with its language when it was made once per language.
 *
 * @param copy - The stored copy.
 * @returns Its name, such as "MP3, 64 kbit/s".
 */
export function storedCopyName(copy: StoredCopy): string {
  const { format, quality, language } = copy;
  if (format === null || quality === null) return "Audio as delivered";
  const key = copyKey({ format, quality } as OutputCopy);
  const known = COPY_PROFILES.find((profile) => copyKey(profile.copy) === key);
  const name =
    known?.label ?? `${format.replaceAll("_", " ").toUpperCase()}, ${quality.replaceAll("-", " ")}`;
  return language ? `${name} (${language})` : name;
}

/**
 * Where a stored copy came from, in words.
 *
 * @param copy - The stored copy.
 * @returns A sentence without its full stop.
 */
export function copyOrigin(copy: StoredCopy): string {
  const from = copy.supplied_by;
  if (from === null) return "Downloaded by this library";
  const { branch_name: branch, person_name: person } = from;
  if (person === null) return `Sent by ${branch ?? "a branch"}`;
  return branch === null ? `Sent by ${person}'s branch` : `Sent by ${person}'s branch, ${branch}`;
}
