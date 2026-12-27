import { afterEach, describe, expect, it, vi } from "vitest";
import { askForFill, FILL_QUESTION } from "./fill";

// Answers every request with one body, recording what was asked.
function stubFill(status: number, body: object) {
  const asked = vi.fn(async (_url: string, _init?: RequestInit) => Response.json(body, { status }));
  vi.stubGlobal("fetch", asked);
  return asked;
}

const yes = () => true;

describe("askForFill", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("asks the server for nothing until the reader says yes", async () => {
    const asked = stubFill(200, { ok: true, message: "", job_id: "job-1" });
    const confirm = vi.fn(() => false);
    expect(await askForFill(confirm)).toBeNull();
    expect(confirm).toHaveBeenCalledWith(FILL_QUESTION);
    expect(asked).not.toHaveBeenCalled();
  });

  it("fills the whole library", async () => {
    const asked = stubFill(200, { ok: true, message: "", job_id: "job-1" });
    expect(await askForFill(yes)).toBe("Copying stored books to the destinations missing them.");
    expect(asked).toHaveBeenCalledTimes(1);
    expect(asked.mock.calls[0]?.[0]).toBe("/api/library/fill");
    expect(asked.mock.calls[0]?.[1]).toMatchObject({ method: "POST", body: "{}" });
  });

  it("says when one is already under way", async () => {
    stubFill(409, { ok: false, message: "pending", job_id: "job-1", error: "conflict" });
    expect(await askForFill(yes)).toMatch(/already being copied/);
  });

  it("tells an Administrator kept to their own accounts that they have none", async () => {
    stubFill(422, { ok: false, message: "to acquire from", job_id: "", error: "nothing_to_fill" });
    await expect(askForFill(yes)).rejects.toMatchObject({
      status: 422,
      message: "You can copy only the books of your own store accounts, and none is linked to you.",
    });
  });

  it("passes on any other refusal", async () => {
    stubFill(429, { ok: false, message: "job queue is full", job_id: "", error: "queue_full" });
    await expect(askForFill(yes)).rejects.toMatchObject({
      status: 429,
      message: "job queue is full",
    });
  });
});
