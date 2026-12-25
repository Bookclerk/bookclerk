import { describe, expect, it } from "vitest";
import { viewerOf } from "@/lib/viewer";

/**
 * A sign-in with no user behind it.
 *
 * @param id - Its identity.
 * @returns The session.
 */
const unlinked = (id: number) => ({
  role: "member" as const,
  portal: { identity_id: id, provider: "test", external_user_id: `ext-${id}`, label: null },
});

/**
 * A linked person.
 *
 * @param id - Their user id.
 * @returns The session.
 */
const linked = (id: number) => ({
  role: "member" as const,
  user: { id, role: "member", display_name: null },
});

describe("viewerOf", () => {
  it("tells people apart, with a user or without one", () => {
    const all = [linked(1), linked(2), unlinked(1), unlinked(2)].map(viewerOf);
    expect(new Set(all).size).toBe(4);
  });

  it("is the same for the same person", () => {
    expect(viewerOf(unlinked(7))).toBe(viewerOf(unlinked(7)));
    expect(viewerOf(linked(7))).toBe(viewerOf(linked(7)));
  });
});
