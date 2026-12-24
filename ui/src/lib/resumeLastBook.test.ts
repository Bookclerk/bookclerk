import { beforeEach, describe, expect, it, vi } from "vitest";
import { resumeLastBook } from "@/lib/goOn";
import { fetchPlaybackProgress } from "@/lib/playback";
import { startWork } from "@/lib/webPlayer";

const player = vi.hoisted(() => ({
  claim: vi.fn(() => () => true),
  drop: vi.fn(),
  pause: vi.fn(),
  state: { target: null as unknown },
}));
vi.mock("@/lib/webPlayer", () => ({
  webPlayer: () => player,
  startWork: vi.fn(),
  whenBookEnds: vi.fn(),
}));
vi.mock("@/lib/playback", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/playback")>()),
  fetchPlaybackProgress: vi.fn(),
}));

describe("resumeLastBook", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    player.state.target = null;
    vi.mocked(fetchPlaybackProgress).mockResolvedValue({
      items: [{ work_id: "w" }],
    } as Awaited<ReturnType<typeof fetchPlaybackProgress>>);
    // As the real one: it asks once the book was read.
    vi.mocked(startWork).mockImplementation(async (_id, latest) => {
      await Promise.resolve();
      if (!latest()) return { outcome: "overtaken" };
      player.state.target = {};
      return { outcome: "started" };
    });
  });

  it("loads the last book paused", async () => {
    expect(await resumeLastBook(() => true)).toBe(true);
    expect(player.pause).toHaveBeenCalledTimes(1);
    expect(player.drop).toHaveBeenCalledTimes(1);
  });

  it("asks for unfinished books only, since opening a finished one starts it over", async () => {
    await resumeLastBook(() => true);
    expect(fetchPlaybackProgress).toHaveBeenCalledWith({ limit: 1 });
  });

  it("loads nothing once the player was closed while the book was read", async () => {
    const wanted = vi
      .fn(() => true)
      .mockReturnValueOnce(true)
      .mockReturnValue(false);
    expect(await resumeLastBook(wanted)).toBe(false);
    expect(startWork).toHaveBeenCalledTimes(1);
    expect(player.pause).not.toHaveBeenCalled();
  });

  it("asks for no book when the player was closed before the answer", async () => {
    expect(await resumeLastBook(() => false)).toBe(false);
    expect(startWork).not.toHaveBeenCalled();
  });
});
