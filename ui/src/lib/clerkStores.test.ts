import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import {
  asSignInRead,
  clerkStoresFailure,
  connectClerkStorePassword,
  fetchClerkStores,
  startClerkStoreSignIn,
  type ClerkStores,
} from "./clerkStores";
import { activeConnections, signInEnded } from "./storeSignIn";

const stores = (signing_in: boolean, accounts: ClerkStores["accounts"]): ClerkStores => ({
  may_connect: true,
  stores: [{ id: "audible", name: "Audible", auth: "browser", signing_in }],
  accounts,
});
const account = { store: "audible", account_id: "a1", label: null, active: true };

afterEach(() => vi.unstubAllGlobals());

/**
 * Answers every request with `body` and records what was asked.
 *
 * @param status - The status to answer.
 * @param body - The JSON body, or `undefined` for none.
 * @returns The stand-in for `fetch`.
 */
function answer(status: number, body: unknown) {
  const fetch = vi.fn((_url: string, _init?: RequestInit) =>
    Promise.resolve(
      new Response(body === undefined ? null : JSON.stringify(body), {
        status,
        headers: { "content-type": "application/json" },
      }),
    ),
  );
  vi.stubGlobal("fetch", fetch);
  vi.stubGlobal("window", { location: { protocol: "http:", host: "127.0.0.1:8787" } });
  return fetch;
}

describe("clerk stores", () => {
  it("asks about one library", async () => {
    const fetch = answer(200, stores(false, []));
    await expect(fetchClerkStores("lib 1")).resolves.toEqual(stores(false, []));
    expect(fetch.mock.calls[0][0]).toContain("/api/config/clerk/stores?library_id=lib%201");
  });

  it("starts a sign-in and says whether this is the app", async () => {
    const fetch = answer(200, { url: "https://l/api/portal/sign-in/x" });
    await expect(startClerkStoreSignIn("lib", "audible")).resolves.toBe(
      "https://l/api/portal/sign-in/x",
    );
    expect(JSON.parse(String(fetch.mock.calls[0][1]?.body))).toEqual({
      library_id: "lib",
      store: "audible",
      app: false,
    });
  });

  it("passes a password on and expects no body back", async () => {
    answer(204, undefined);
    const credentials = { email: "a@example.com", password: "p" };
    await expect(connectClerkStorePassword("lib", "libro", credentials)).resolves.toBeUndefined();
  });

  it("tells when a sign-in ended", () => {
    const before = asSignInRead(stores(false, []));
    const signIn = {
      sourceId: "audible",
      name: "Audible",
      before: activeConnections(before.connections, "audible"),
      startedAt: 1,
    };
    expect(signInEnded(signIn, asSignInRead(stores(true, [])), 2)).toBeNull();
    expect(signInEnded(signIn, asSignInRead(stores(true, [account])), 2)).toContain("connected");
    expect(signInEnded(signIn, asSignInRead(stores(false, [])), 2)).toContain("without");
    const revoked = asSignInRead(stores(false, [{ ...account, active: false }]));
    expect(signInEnded(signIn, revoked, 2)).toContain("without");
  });

  it("has words for every refusal", () => {
    const codes = [
      "store_refused",
      "not_allowed",
      "card_refused",
      "disconnected",
      "library_busy",
      "library_error",
      "not_found",
      "unreachable",
    ];
    const lines = codes.map((code) => clerkStoresFailure(new ApiError(502, "raw", { code })));
    expect(new Set(lines).size).toBe(codes.length);
    expect(lines).not.toContain("raw");
    expect(clerkStoresFailure(new Error("offline"))).toBe("offline");
    expect(clerkStoresFailure(null)).toBe("The library couldn't do that.");
  });
});
