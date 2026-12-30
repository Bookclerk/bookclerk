import { afterEach, describe, expect, it, vi } from "vitest";
import {
  addAddress,
  addressesFor,
  addressesInUse,
  channelKinds,
  namesInShort,
  patronKinds,
  readDeliveries,
  sendOutcome,
  testResult,
  type Delivery,
  readLibraryNotifications,
  removeChannel,
  rolesFor,
  saveChoice,
  type Destination,
  type NotificationKind,
  type PatronKind,
} from "./notificationSettings";

/**
 * Answers every request with `respond`, and records the calls.
 *
 * @param respond - Makes the answer to one address.
 * @returns The recording.
 */
function stubFetch(respond: (url: string) => Response) {
  const fetchMock = vi.fn((url: string, _init?: RequestInit) => Promise.resolve(respond(url)));
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

/**
 * A kind of notification.
 *
 * @param part - The parts that matter to the test.
 * @returns The kind.
 */
function kind(part: Partial<NotificationKind>): NotificationKind {
  return { id: "x", audience: "patron", title: "X", source: "", lowest_role: "member", ...part };
}

/**
 * An address on one notifier.
 *
 * @param id - Its id and name.
 * @param instance - The notifier instance.
 * @returns The address.
 */
function address(id: string, instance: string): Destination {
  return { id, plugin_instance_id: instance, label: id, paused_at: null, paused_reason: null };
}

/**
 * A patron's kind offered through `discord` (on from the start) and `email`.
 *
 * @param part - What the patron chose.
 * @returns The kind.
 */
function offered(part: Partial<PatronKind> = {}): PatronKind {
  return {
    id: "new_books",
    title: "New books",
    offers: [
      { plugin_instance_id: "discord", name: "Discord", default_on: true },
      { plugin_instance_id: "email", name: "Email", default_on: false },
    ],
    on_request: false,
    chosen: false,
    enabled: true,
    destination_ids: [],
    ...part,
  };
}

afterEach(() => vi.unstubAllGlobals());

describe("kinds of notification", () => {
  const all = [
    kind({ id: "test", audience: "operational" }),
    kind({ id: "job_failed", audience: "operational" }),
    kind({ id: "new_books" }),
    kind({ id: "invite", audience: "account" }),
  ];

  it("keeps channels', patrons' and account ones apart, and never routes the test", () => {
    expect(channelKinds(all).map((k) => k.id)).toEqual(["job_failed"]);
    expect(patronKinds(all).map((k) => k.id)).toEqual(["new_books"]);
  });

  it("offers a kind from its lowest role up", () => {
    const roles = (lowest: unknown) =>
      rolesFor(kind({ lowest_role: lowest as never })).map(({ role }) => role);
    expect(roles("member")).toEqual(["member", "administrator", "owner"]);
    expect(roles("administrator")).toEqual(["administrator", "owner"]);
    expect(roles(null)).toEqual(["member", "administrator", "owner"]);
    expect(roles("something new")).toEqual(["owner"]);
  });
});

describe("where a patron's kind goes", () => {
  const places = [address("a", "discord"), address("b", "email"), address("c", "gone")];

  it("follows the defaults until the patron chooses", () => {
    expect(addressesInUse(offered(), places)).toEqual(["a"]);
  });

  it("follows the patron's choice", () => {
    const chosen = offered({ chosen: true, destination_ids: ["b"] });
    expect(addressesInUse(chosen, places)).toEqual(["b"]);
    expect(addressesInUse({ ...chosen, enabled: false }, places)).toEqual([]);
  });

  it("leaves out an address on a notifier that is not offered", () => {
    expect(addressesFor(offered(), places).map((d) => d.id)).toEqual(["a", "b"]);
    expect(addressesInUse(offered({ chosen: true, destination_ids: ["c"] }), places)).toEqual([]);
  });
});

describe("namesInShort", () => {
  it("names up to two places and counts more", () => {
    expect(namesInShort([], "Nowhere")).toBe("Nowhere");
    expect(namesInShort(["Ops"], "")).toBe("Ops");
    expect(namesInShort(["Ops", "Books"], "")).toBe("Ops and Books");
    expect(namesInShort(["Ops", "Books", "Staff"], "")).toBe("3 places");
  });
});

describe("requests", () => {
  it("adds an address without the fields left empty", async () => {
    const fetchMock = stubFetch(() => Response.json({}, { status: 201 }));
    await addAddress("discord", { webhook_url: " https://example.test/w ", note: "  " }, " ");
    expect(fetchMock.mock.calls[0]?.[0]).toBe("/api/me/notifications/destinations");
    expect(JSON.parse(String(fetchMock.mock.calls[0]?.[1]?.body))).toEqual({
      plugin_instance_id: "discord",
      address: { webhook_url: "https://example.test/w" },
    });
  });

  it("turns a kind off when no address is left", async () => {
    const fetchMock = stubFetch(() => new Response(null, { status: 204 }));
    await saveChoice("relay:new_book", []);
    expect(fetchMock.mock.calls[0]?.[0]).toBe("/api/me/notifications/choices/relay%3Anew_book");
    expect(JSON.parse(String(fetchMock.mock.calls[0]?.[1]?.body))).toEqual({
      enabled: false,
      destination_ids: [],
    });
  });

  it("asks for a kind the bell shows without an address", async () => {
    const fetchMock = stubFetch(() => new Response(null, { status: 204 }));
    await saveChoice("recommended_price_drop", [], true);
    await saveChoice("recommended_price_drop", ["own"], false);
    const sent = fetchMock.mock.calls.map(([, init]) => JSON.parse(String(init?.body)));
    expect(sent).toEqual([
      { enabled: true, destination_ids: [] },
      { enabled: false, destination_ids: [] },
    ]);
  });

  it("reads the administrators' page from its four parts", async () => {
    stubFetch((url) =>
      Response.json(
        {
          "/api/notifications/catalog": { types: [kind({})], notifiers: [] },
          "/api/notifications/channels": { channels: [address("a", "discord")] },
          "/api/notifications/routes": { routes: { job_failed: [] } },
          "/api/notifications/offers": { offers: {} },
        }[url],
      ),
    );
    const read = await readLibraryNotifications();
    expect(read.types).toHaveLength(1);
    expect(read.channels[0]?.id).toBe("a");
    expect(read.routes).toEqual({ job_failed: [] });
  });

  it("asks for one channel's sends, and passes a refusal on", async () => {
    const fetchMock = stubFetch(() => Response.json({ deliveries: [] }));
    await readDeliveries(5, "a b");
    expect(fetchMock.mock.calls[0]?.[0]).toBe(
      "/api/notifications/deliveries?kind=channel&limit=5&destination_id=a+b",
    );
    stubFetch(() => Response.json({ error: "no such destination" }, { status: 404 }));
    await expect(removeChannel("x")).rejects.toThrow("no such destination");
  });
});

describe("how a send fared", () => {
  /**
   * A send in the log.
   *
   * @param over - What sets it apart from one that was delivered.
   * @returns The send.
   */
  const sent = (over: Partial<Delivery>): Delivery => ({
    id: "d1",
    title: "Test",
    destination_id: "c1",
    state: "delivered",
    attempts: 1,
    reason: null,
    report: null,
    created_at: "2026-01-01T00:00:00Z",
    ...over,
  });

  it("names the end, and a later report over it", () => {
    expect(sendOutcome(sent({}))).toEqual({ label: "Sent", detail: "" });
    expect(sendOutcome(sent({ state: "accepted" }))).toEqual({ label: "Handed over", detail: "" });
    expect(sendOutcome(sent({ state: "failed", reason: "the link is gone" }))).toEqual({
      label: "Failed",
      detail: ". The link is gone.",
    });
    const report = { kind: "bounced", code: "5.1.1", at: "2026-01-01T00:00:00Z" } as const;
    expect(sendOutcome(sent({ state: "accepted", report }))).toEqual({
      label: "Returned",
      detail: ". The address does not take mail (5.1.1).",
    });
  });

  it("claims a test arrived only when the service said so", () => {
    expect(testResult(sent({}), "Ops")).toEqual({ notice: "The test reached Ops." });
    expect(testResult(sent({ state: "accepted" }), "Ops").notice).toMatch(/took the test/);
    expect(testResult(sent({ state: "ambiguous" }), "Ops").notice).toMatch(/may or may not/);
    expect(testResult(sent({ state: "failed", reason: "no such channel" }), "Ops")).toEqual({
      error: "The test did not reach Ops. No such channel.",
    });
  });
});
