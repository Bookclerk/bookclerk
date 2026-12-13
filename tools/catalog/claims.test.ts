// The claims object: the first writer of a key wins, and the holder's
// retry is accepted. Run on a stand-in for the object's storage.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { CatalogClaims } from "./claims.ts";

/**
 * Calls putIfAbsent on a stand-in object whose storage is a map.
 *
 * @returns The call.
 */
function claims(): (key: string, bytes: Uint8Array) => Promise<boolean> {
  const stored = new Map<string, unknown>();
  const self = {
    ctx: {
      storage: {
        get: async (key: string) => stored.get(key),
        put: async (key: string, value: unknown) => {
          stored.set(key, value);
        },
      },
    },
  };
  return (key, bytes) => CatalogClaims.prototype.putIfAbsent.call(self as never, key, bytes);
}

describe("CatalogClaims", () => {
  it("records the first claim and refuses a different one", async () => {
    const put = claims();
    assert.equal(await put("claims/g.json", Uint8Array.of(1, 2)), true);
    assert.equal(await put("claims/g.json", Uint8Array.of(1, 2)), true);
    assert.equal(await put("claims/g.json", Uint8Array.of(1, 3)), false);
    assert.equal(await put("claims/g.json", Uint8Array.of(1)), false);
    assert.equal(await put("claims/h.json", Uint8Array.of(9)), true);
  });
});
