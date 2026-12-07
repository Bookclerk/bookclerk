import { describe, expect, it } from "vitest";
import type { GlobalQueueEntry, TitleRequest } from "@/lib/api";
import { myWishFor } from "@/lib/myWish";

function wish(uuid: string, work_key: string, work_id: string | null): TitleRequest {
  return { uuid, work_key, work_id } as TitleRequest;
}

function entry(work_key: string, work_id?: string | null): GlobalQueueEntry {
  return { work_key, work_id } as GlobalQueueEntry;
}

describe("myWishFor", () => {
  it("finds a wish grouped under another wisher's key by its work", () => {
    const mine = [wish("w1", "isbn:9781427201447", "work-dune")];
    expect(myWishFor(mine, entry("asin:B002V1OF70", "work-dune"))?.uuid).toBe("w1");
  });

  it("falls back to the key when the entry has no work", () => {
    const mine = [wish("w2", "asin:B0SEQUEL", null)];
    expect(myWishFor(mine, entry("asin:B0SEQUEL", null))?.uuid).toBe("w2");
    expect(myWishFor(mine, entry("asin:B0SEQUEL"))?.uuid).toBe("w2");
  });

  it("keeps wishes for two recordings of one work apart", () => {
    const narrated = { kind: "narration", abridged: false, language: "en" } as const;
    const dramatised = { kind: "dramatisation", abridged: false, language: "en" } as const;
    const mine = [{ ...wish("w4", "", "work-mb"), recording: dramatised }];
    const narratedEntry = { ...entry("", "work-mb"), recording: narrated };
    const dramatisedEntry = { ...entry("", "work-mb"), recording: dramatised };
    expect(myWishFor(mine, narratedEntry)).toBeUndefined();
    expect(myWishFor(mine, dramatisedEntry)?.uuid).toBe("w4");
  });

  it("keeps two recordings apart when they share a key", () => {
    const narrated = { kind: "narration", abridged: false, language: "en" } as const;
    const dramatised = { kind: "dramatisation", abridged: false, language: "en" } as const;
    const mine = [{ ...wish("w5", "asin:B0MB", "work-mb"), recording: dramatised }];
    expect(myWishFor(mine, { ...entry("asin:B0MB", "work-mb"), recording: narrated })).toBe(
      undefined,
    );
    expect(myWishFor(mine, { ...entry("asin:B0MB", null), recording: narrated })).toBe(undefined);
  });

  it("finds a wish for any recording in the one entry it joined", () => {
    const dramatised = { kind: "dramatisation", abridged: false, language: "en" } as const;
    const narrated = { kind: "narration", abridged: false, language: "en" } as const;
    const mine = [wish("w6", "title:mb", "work-mb")];
    const joined = { ...entry("asin:B0MB", "work-mb"), recording: dramatised };
    expect(myWishFor(mine, joined, [joined])?.uuid).toBe("w6");
    // With two kinds of recording queued, the wish is an entry of its own.
    const other = { ...entry("asin:B0MBN", "work-mb"), recording: narrated };
    const own = entry("title:mb", "work-mb");
    expect(myWishFor(mine, joined, [joined, other, own])).toBeUndefined();
    expect(myWishFor(mine, own, [joined, other, own])?.uuid).toBe("w6");
  });

  it("finds nothing for another work or an empty key", () => {
    const mine = [wish("w3", "", "work-a")];
    expect(myWishFor(mine, entry("", "work-b"))).toBeUndefined();
    expect(myWishFor([], entry("asin:X", "work-a"))).toBeUndefined();
  });
});
