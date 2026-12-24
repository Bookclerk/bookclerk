import { beforeEach, describe, expect, it, vi } from "vitest";
import { fetchWork, type WorkDetail } from "@/lib/api";
import { resumeLastBook } from "@/lib/goOn";
import { fetchPlaybackProgress } from "@/lib/playback";

const player = vi.hoisted(() => ({
  claim: vi.fn(() => () => true),
  drop: vi.fn(),
  pause: vi.fn(),
  play: vi.fn(),
  state: { target: null as unknown },
}));
vi.mock("@/lib/webPlayer", () => ({
  webPlayer: () => player,
  startWork: vi.fn(),
  whenBookEnds: vi.fn(),
}));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  fetchWork: vi.fn(),
}));
vi.mock("@/lib/playback", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/playback")>()),
  fetchPlaybackProgress: vi.fn(),
}));

/**
 * An audio edition on this server.
 *
 * @param id - Its id.
 * @returns The edition.
 */
const audio = (id: string) => ({ id, media_kind: "audio", acquire_status: "acquired" });

describe("resumeLastBook", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    player.state.target = null;
    player.play.mockImplementation(async (target: unknown) => {
      player.state.target = target;
    });
    vi.mocked(fetchPlaybackProgress).mockResolvedValue({
      items: [{ work_id: "w", edition_id: "e2" }],
    } as Awaited<ReturnType<typeof fetchPlaybackProgress>>);
    vi.mocked(fetchWork).mockResolvedValue({
      id: "w",
      title: "Dracula",
      authors: [],
      editions: [audio("e1"), audio("e2")],
    } as unknown as WorkDetail);
  });

  it("loads the last book paused", async () => {
    expect(await resumeLastBook(() => true)).toBe(true);
    expect(player.play).toHaveBeenCalledTimes(1);
    expect(player.pause).toHaveBeenCalledTimes(1);
    expect(player.drop).toHaveBeenCalledTimes(1);
  });

  it("asks for unfinished books only, since opening a finished one starts it over", async () => {
    await resumeLastBook(() => true);
    expect(fetchPlaybackProgress).toHaveBeenCalledWith({ limit: 1 });
  });

  it("loads the unfinished edition itself, not another of the same book", async () => {
    await resumeLastBook(() => true);
    expect(player.play).toHaveBeenCalledWith(expect.objectContaining({ editionId: "e2" }));
  });

  it("loads nothing when that edition is no longer on this server", async () => {
    vi.mocked(fetchWork).mockResolvedValue({
      id: "w",
      title: "Dracula",
      authors: [],
      editions: [audio("e1")],
    } as unknown as WorkDetail);
    expect(await resumeLastBook(() => true)).toBe(false);
    expect(player.play).not.toHaveBeenCalled();
  });

  it("loads nothing once the player was closed while the book was read", async () => {
    const wanted = vi
      .fn(() => true)
      .mockReturnValueOnce(true)
      .mockReturnValue(false);
    expect(await resumeLastBook(wanted)).toBe(false);
    expect(fetchWork).toHaveBeenCalledTimes(1);
    expect(player.play).not.toHaveBeenCalled();
    expect(player.pause).not.toHaveBeenCalled();
  });

  it("asks for no book when the player was closed before the answer", async () => {
    expect(await resumeLastBook(() => false)).toBe(false);
    expect(fetchWork).not.toHaveBeenCalled();
  });
});
