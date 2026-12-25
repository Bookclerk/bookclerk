import { describe, expect, it, vi } from "vitest";
import type { WorkSummary } from "@/lib/api";
import { MAX_UP_NEXT, placed, UpNext } from "@/lib/upNext";

// A server holding a list.
function server(...ids: string[]) {
  const works = (list: readonly string[]) => list.map((id) => ({ id }) as WorkSummary);
  const held = { ids };
  const read = vi.fn(async () => works(held.ids));
  const write = vi.fn(async (next: readonly string[]) => {
    held.ids = [...next];
    return works(held.ids);
  });
  return { held, read, write, list: new UpNext({ read, write }) };
}

// The ids a list shows.
const shown = (list: UpNext) => list.works?.map((work) => work.id);

describe("placed", () => {
  it("adds, moves and keeps the place in range", () => {
    expect(placed(["a", "b"], "c", 0)).toEqual(["c", "a", "b"]);
    expect(placed(["a", "b", "c"], "a", 1)).toEqual(["b", "a", "c"]);
    expect(placed(["a", "b", "c"], "a", 9)).toEqual(["b", "c", "a"]);
    expect(placed(["a", "b"], "b", -1)).toEqual(["b", "a"]);
  });

  it("drops the last one of a full list", () => {
    const full = Array.from({ length: MAX_UP_NEXT }, (_, index) => `w${index}`);
    const next = placed(full, "new", 0);
    expect(next).toHaveLength(MAX_UP_NEXT);
    expect(next).not.toContain(`w${MAX_UP_NEXT - 1}`);
  });
});

describe("UpNext", () => {
  it("shows what is stored and tells who listens", async () => {
    const { list } = server("a");
    const heard = vi.fn();
    const stop = list.subscribe(heard);
    await list.refresh();
    expect(shown(list)).toEqual(["a"]);
    expect(heard).toHaveBeenCalledOnce();
    stop();
    list.forget();
    expect(list.works).toBeNull();
    expect(heard).toHaveBeenCalledOnce();
  });

  it("keeps what is shown when a read fails", async () => {
    const { list, read } = server("a");
    await list.refresh();
    read.mockRejectedValueOnce(new Error("offline"));
    await list.refresh();
    expect(shown(list)).toEqual(["a"]);
  });

  it("makes quick changes one after another", async () => {
    const { list, held } = server("a", "b");
    await Promise.all([list.playNext("c"), list.remove("a"), list.move("b", 0)]);
    expect(held.ids).toEqual(["b", "c"]);
    expect(shown(list)).toEqual(["b", "c"]);
  });

  it("builds on what another device stored", async () => {
    const { list, held } = server("a");
    await list.refresh();
    held.ids = ["x", "a"];
    await list.playNext("b");
    expect(held.ids).toEqual(["b", "x", "a"]);
  });

  it("does not add a book by moving it", async () => {
    const { list, held } = server("a");
    await list.move("gone", 0);
    expect(held.ids).toEqual(["a"]);
  });

  it("goes on after a change that failed", async () => {
    const { list, held, write } = server("a");
    write.mockRejectedValueOnce(new Error("offline"));
    await expect(list.playNext("b")).rejects.toThrow("offline");
    await list.playNext("c");
    expect(held.ids).toEqual(["c", "a"]);
  });

  it("never stores a change after a sign-out it was asked for before", async () => {
    const { list, read, write } = server("a", "b");
    let answer: (works: WorkSummary[]) => void = () => {};
    read.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    const sent = list.playNext("c");
    const waiting = list.remove("a");
    await vi.waitFor(() => expect(read).toHaveBeenCalledOnce());
    list.forget();
    answer([{ id: "a" } as WorkSummary]);
    await Promise.all([sent, waiting]);
    expect(write).not.toHaveBeenCalled();
    expect(list.works).toBeNull();
    await list.playNext("d");
    expect(write).toHaveBeenCalledWith(["d", "a", "b"]);
  });

  it("stores nothing for a change that leaves the list as it is", async () => {
    const { list, write } = server("a", "b");
    await list.remove("c");
    expect(write).not.toHaveBeenCalled();
    expect(shown(list)).toEqual(["a", "b"]);
  });

  it("keeps a change on show when a read overlaps it", async () => {
    const { list, read } = server("a", "b");
    await list.refresh();
    const change = list.move("b", 0);
    await list.refresh();
    await change;
    expect(shown(list)).toEqual(["b", "a"]);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("reads the list as the changes asked for leave it", async () => {
    const { list } = server("a", "b");
    const change = list.remove("a");
    expect((await list.read()).map((work) => work.id)).toEqual(["b"]);
    await change;
  });
});
