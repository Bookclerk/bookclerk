import { describe, expect, it, vi } from "vitest";
import type { AuthSession } from "./api";
import { announceServerChange, onServerChange, withServerCan } from "./serverCan";

/**
 * A session.
 *
 * @param role - Who is signed in.
 * @param can - What its server says of acquiring and of playing.
 * @returns The session.
 */
function session(role: string, can?: boolean): AuthSession {
  return {
    authenticated: true,
    role,
    default_view: "library",
    can_acquire: true,
    acquires_books: can,
    plays_books: can,
  } as AuthSession;
}

describe("withServerCan", () => {
  it("takes over what the server can do and nothing about the person", () => {
    const shown = session("owner", false);
    expect(withServerCan(shown, session("member", true))).toEqual(session("owner", true));
  });

  it("keeps the same session when nothing changed, or nobody is signed in", () => {
    const shown = session("owner", false);
    expect(withServerCan(shown, session("owner", false))).toBe(shown);
    const out = { ...session("owner", true), authenticated: false };
    expect(withServerCan(shown, out)).toBe(shown);
  });
});

describe("announceServerChange", () => {
  it("reaches whoever listens, until they stop", () => {
    const heard = vi.fn();
    const stop = onServerChange(heard);
    announceServerChange();
    stop();
    announceServerChange();
    expect(heard).toHaveBeenCalledTimes(1);
  });
});
