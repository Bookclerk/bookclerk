import { describe, expect, it, vi } from "vitest";
import { playFirst, type GoOnDeps } from "@/lib/goOn";

// A list of books, of which some play here.
function books(list: string[], playable: string[]) {
  const left = [...list];
  return {
    left,
    wanted: vi.fn(() => true),
    list: vi.fn(async () => [...left]),
    play: vi.fn<GoOnDeps["play"]>(async (id) =>
      playable.includes(id)
        ? { outcome: "started" }
        : { outcome: "refused", words: "No audio here." },
    ),
    remove: vi.fn(async (id: string) => {
      left.splice(left.indexOf(id), 1);
    }),
  };
}

describe("playFirst", () => {
  it("plays the first book, takes it out and leaves the rest", async () => {
    const deps = books(["a", "b"], ["a", "b"]);
    expect(await playFirst(deps)).toBe("a");
    expect(deps.left).toEqual(["b"]);
  });

  it("passes over a book without audio here and keeps it", async () => {
    const deps = books(["a", "b"], ["b"]);
    expect(await playFirst(deps)).toBe("b");
    expect(deps.left).toEqual(["a"]);
  });

  it("gives up after a few, with the list as it was", async () => {
    const deps = books(["a", "b", "c", "d", "e", "f"], ["f"]);
    expect(await playFirst(deps)).toBeNull();
    expect(deps.left).toHaveLength(6);
  });

  it("stops at the end of the list", async () => {
    expect(await playFirst(books([], []))).toBeNull();
  });

  it("reads nothing when the listener does not want to go on", async () => {
    const deps = books(["a"], ["a"]);
    deps.wanted.mockReturnValue(false);
    expect(await playFirst(deps)).toBeNull();
    expect(deps.list).not.toHaveBeenCalled();
  });

  it("starts nothing when the listener chose something while the list was read", async () => {
    const deps = books(["a"], ["a"]);
    deps.wanted.mockReturnValueOnce(true).mockReturnValue(false);
    expect(await playFirst(deps)).toBeNull();
    expect(deps.play).not.toHaveBeenCalled();
    expect(deps.left).toEqual(["a"]);
  });

  it("keeps a book that something else overtook or that could not be read", async () => {
    const deps = books(["a", "b"], ["a", "b"]);
    deps.play.mockResolvedValueOnce({ outcome: "overtaken" });
    expect(await playFirst(deps)).toBeNull();
    deps.play.mockRejectedValueOnce(new Error("offline"));
    await expect(playFirst(deps)).rejects.toThrow("offline");
    expect(deps.left).toEqual(["a", "b"]);
  });
});
