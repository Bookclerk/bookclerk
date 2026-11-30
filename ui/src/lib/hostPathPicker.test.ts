import { describe, expect, it, vi } from "vitest";

import type { TauriBridge } from "@/lib/desktopLive";
import { PICK_HOST_PATH_COMMAND, pickHostPath } from "@/lib/hostPathPicker";

function bridge(answer: unknown): TauriBridge & { invoke: ReturnType<typeof vi.fn> } {
  return {
    invoke: vi.fn().mockResolvedValue(answer),
    transformCallback: vi.fn(),
    unregisterCallback: vi.fn(),
  };
}

describe("pickHostPath", () => {
  it("asks the shell for a file or folder and answers its path", async () => {
    const shell = bridge("/mnt/secrets/aws");
    await expect(pickHostPath(shell, "folder")).resolves.toBe("/mnt/secrets/aws");
    expect(shell.invoke).toHaveBeenCalledWith(PICK_HOST_PATH_COMMAND, { kind: "folder" });
  });

  it("answers null when the dialog was closed", async () => {
    await expect(pickHostPath(bridge(null), "file")).resolves.toBeNull();
    await expect(pickHostPath(bridge(""), "file")).resolves.toBeNull();
  });
});
