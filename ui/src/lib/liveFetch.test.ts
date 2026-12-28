import { afterEach, describe, expect, it, vi } from "vitest";
import { noteReadFailed } from "@/lib/live";
import { liveFetch } from "@/lib/liveFetch";

vi.mock("@/lib/live", () => ({ noteReadFailed: vi.fn() }));

afterEach(() => {
  vi.unstubAllGlobals();
});

// Answers the next requests with `answer` and watches for reports.
function stub(answer: () => Promise<Response>) {
  vi.stubGlobal("fetch", vi.fn(answer));
  return vi.mocked(noteReadFailed).mockClear();
}

describe("liveFetch", () => {
  it("reports a read the server could not answer", async () => {
    const failed = stub(async () => new Response("", { status: 503 }));
    expect((await liveFetch("/api/library/works")).status).toBe(503);
    expect(failed).toHaveBeenCalledTimes(1);
  });

  it("reports a read that got no answer", async () => {
    const failed = stub(async () => {
      throw new TypeError("Failed to fetch");
    });
    await expect(liveFetch("/api/library/works")).rejects.toThrow("Failed to fetch");
    expect(failed).toHaveBeenCalledTimes(1);
  });

  it("reports an answer that breaks off after its headers", async () => {
    const cut = (reason: unknown) => async () =>
      new Response(new ReadableStream({ start: (stream) => stream.error(reason) }));
    const failed = stub(cut(new TypeError("network error")));
    const res = await liveFetch("/api/library/works");
    expect(failed).not.toHaveBeenCalled();
    await expect(res.json()).rejects.toThrow("network error");
    expect(failed).toHaveBeenCalledTimes(1);

    await expect((await liveFetch("/api/library/works")).text()).rejects.toThrow();
    expect(failed).toHaveBeenCalledTimes(2);

    const gaveUp = stub(cut(new DOMException("aborted", "AbortError")));
    await expect((await liveFetch("/api/library/works")).json()).rejects.toThrow("aborted");
    expect(gaveUp).not.toHaveBeenCalled();
  });

  it("reports no answered, refused, written or given-up request", async () => {
    const ok = stub(async () => new Response("{}"));
    expect(await (await liveFetch("/api/library/works")).json()).toEqual({});
    expect(ok).not.toHaveBeenCalled();

    const refused = stub(async () => new Response("", { status: 404 }));
    await liveFetch("/api/library/works/none");
    expect(refused).not.toHaveBeenCalled();

    const written = stub(async () => new Response("", { status: 500 }));
    await liveFetch("/api/jobs", { method: "POST" });
    expect(written).not.toHaveBeenCalled();

    const gaveUp = stub(async () => {
      throw new DOMException("aborted", "AbortError");
    });
    await expect(liveFetch("/api/library/works")).rejects.toThrow("aborted");
    expect(gaveUp).not.toHaveBeenCalled();
  });
});
