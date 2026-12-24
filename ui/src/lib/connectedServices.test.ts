import { afterEach, describe, expect, it, vi } from "vitest";
import {
  changeLine,
  confirmLink,
  fetchConnectedServices,
  fetchPendingLink,
  linkToken,
  removeConnectedAccount,
  type PluginChange,
} from "@/lib/connectedServices";

/**
 * Answers every request the same way.
 *
 * @param body - The JSON body.
 * @param status - The status; `204` sends no body.
 * @returns The spy in place of `fetch`.
 */
function answer(body: unknown, status = 200) {
  const spy = vi.fn(
    async (_path: string, _init?: RequestInit) =>
      new Response(status === 204 ? null : JSON.stringify(body), {
        status,
        headers: { "Content-Type": "application/json" },
      }),
  );
  vi.stubGlobal("fetch", spy);
  return spy;
}

describe("connected services", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("reads the token after the hash", () => {
    expect(linkToken("#abc-_1")).toBe("abc-_1");
    expect(linkToken("#")).toBeNull();
    expect(linkToken("")).toBeNull();
  });

  it("sends the token in the body, never in the address", async () => {
    const pending = { plugin_key: "k", plugin_name: "Bot", label: "@riley", display_name: "Riley" };
    const read = answer(pending);
    await expect(fetchPendingLink("secret")).resolves.toEqual(pending);
    expect(read.mock.calls[0][0]).toBe("/api/me/connected-services/pending");
    expect(read.mock.calls[0][1]?.body).toBe('{"token":"secret"}');
    const confirm = answer(null, 204);
    await expect(confirmLink("secret")).resolves.toBeUndefined();
    expect(confirm.mock.calls[0][0]).toBe("/api/me/connected-services/confirm");
    expect(confirm.mock.calls[0][1]?.body).toBe('{"token":"secret"}');
  });

  it("removes a link by its plugin and outside id", async () => {
    const spy = answer(null, 204);
    await removeConnectedAccount({
      plugin_key: "k",
      plugin_name: "Bot",
      external_id: "42",
      label: "@riley",
      linked_at: "2026-12-23T18:04:05Z",
    });
    expect(spy.mock.calls[0][1]?.body).toBe('{"plugin_key":"k","external_id":"42"}');
  });

  it("reads both lists", async () => {
    answer({ accounts: [], changes: [] });
    await expect(fetchConnectedServices()).resolves.toEqual({ accounts: [], changes: [] });
  });

  it("puts a change in words, counting repeats", () => {
    const change: PluginChange = {
      plugin_key: "k",
      plugin_name: "Bot",
      kind: "add_wish",
      title: "Leviathan Wakes",
      changes: 1,
      changed_at: "2026-12-23T18:04:05Z",
    };
    expect(changeLine(change)).toBe("Added to your wishlist: Leviathan Wakes");
    expect(changeLine({ ...change, kind: "set_position", changes: 3 })).toBe(
      "Moved your place in: Leviathan Wakes (3 times)",
    );
  });
});
