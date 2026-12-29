import { describe, expect, it } from "vitest";
import type { StoredCopy } from "@/lib/api";
import { copyOrigin, storedCopyName } from "@/lib/storedCopies";

/**
 * A stored M4B the library downloaded, with `over` on top.
 *
 * @param over - The fields that differ.
 * @returns The copy.
 */
function copy(over: Partial<StoredCopy>): StoredCopy {
  return {
    edition_id: "e",
    destination: "local",
    format: "m4b",
    quality: "original",
    language: null,
    storage_key: "Dune/Dune.m4b",
    source_store: "audible",
    bitrate_kbps: 125,
    written_at: null,
    supplied_by: null,
    ...over,
  };
}

describe("storedCopyName", () => {
  it("uses the convert menu's names, and spells out any other copy", () => {
    expect(storedCopyName(copy({}))).toBe("M4B");
    expect(storedCopyName(copy({ format: "mp3", quality: "64k", language: "de" }))).toBe(
      "MP3, 64 kbit/s (de)",
    );
    expect(storedCopyName(copy({ format: "mp3_chapters", quality: "v4" }))).toBe(
      "MP3 CHAPTERS, v4",
    );
    expect(storedCopyName(copy({ format: null, quality: null }))).toBe("Audio as delivered");
  });
});

describe("copyOrigin", () => {
  it("names the branch and the person, as far as they are known", () => {
    const supplier = { node_id: "n", branch_name: "Den PC", user_id: 4, person_name: "Riley" };
    expect(copyOrigin(copy({}))).toBe("Downloaded by this library");
    expect(copyOrigin(copy({ supplied_by: supplier }))).toBe("Sent by Riley's branch, Den PC");
    expect(copyOrigin(copy({ supplied_by: { ...supplier, person_name: null } }))).toBe(
      "Sent by Den PC",
    );
    const unknown = { ...supplier, branch_name: null, person_name: null };
    expect(copyOrigin(copy({ supplied_by: unknown }))).toBe("Sent by a branch");
    expect(copyOrigin(copy({ supplied_by: { ...supplier, branch_name: null } }))).toBe(
      "Sent by Riley's branch",
    );
  });
});
