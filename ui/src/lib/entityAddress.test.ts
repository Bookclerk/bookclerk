import { describe, expect, it } from "vitest";
import { labelValue, readEntityAddress, writeEntityAddress } from "@/lib/entityAddress";

describe("the address of a series or person page", () => {
  it("holds the recording and a genre or theme, and keeps other parameters", () => {
    const state = {
      recording: "narration:full:en",
      format: "ebook",
      label: { kind: "theme", value: "found family" },
    } as const;
    const search = writeEntityAddress("?from=library&genre=old", state);
    expect(new URLSearchParams(search).get("from")).toBe("library");
    expect(new URLSearchParams(search).get("genre")).toBeNull();
    expect(readEntityAddress(search)).toEqual(state);
  });

  it("is empty for a page as it opens", () => {
    expect(writeEntityAddress("?theme=x", {})).toBe("");
    expect(readEntityAddress("?genre=&recording=&format=scroll")).toEqual({
      recording: undefined,
      format: undefined,
      label: undefined,
    });
  });

  it("names a genre by its id and a theme by its words", () => {
    expect(labelValue({ id: "epic-fantasy", label: "Epic Fantasy", work_ids: [] })).toBe(
      "epic-fantasy",
    );
    expect(labelValue({ label: "found family", work_ids: [] })).toBe("found family");
  });
});
