import { describe, expect, it } from "vitest";
import { canListenAs, isDesktopWindow } from "@/lib/desktop";

describe("isDesktopWindow", () => {
  it("recognizes the custom scheme and its WebView2 form", () => {
    expect(isDesktopWindow({ protocol: "bookclerk:", host: "localhost" })).toBe(true);
    expect(isDesktopWindow({ protocol: "http:", host: "bookclerk.localhost" })).toBe(true);
  });

  it("is false for the daemon's own pages and anything else", () => {
    expect(isDesktopWindow({ protocol: "http:", host: "127.0.0.1:8787" })).toBe(false);
    expect(isDesktopWindow({ protocol: "http:", host: "localhost:5173" })).toBe(false);
    expect(isDesktopWindow({ protocol: "https:", host: "bookclerk.localhost" })).toBe(false);
    expect(isDesktopWindow({ protocol: "bookclerk:", host: "evil.example" })).toBe(false);
  });
});

describe("canListenAs", () => {
  it("lets a library user listen, and the operator only as an elevated window patron", () => {
    expect(canListenAs("member", false, false)).toBe(true);
    expect(canListenAs("owner", undefined, false)).toBe(true);
    expect(canListenAs("operator", true, false)).toBe(false);
    expect(canListenAs("operator", true, true)).toBe(true);
    expect(canListenAs("operator", false, true)).toBe(false);
    expect(canListenAs(undefined, false, false)).toBe(false);
  });
});
