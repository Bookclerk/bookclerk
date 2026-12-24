import { describe, expect, it } from "vitest";

import {
  PRIMARY_LINKS,
  accountLinksForRole,
  primaryViewFor,
  showObservabilityNav,
  showActivityNav,
  showStatusNav,
} from "./nav";

describe("showActivityNav", () => {
  it("is for the people who run the library", () => {
    expect(showActivityNav("operator")).toBe(true);
    expect(showActivityNav("owner")).toBe(true);
    expect(showActivityNav("administrator")).toBe(true);
    expect(showActivityNav("member")).toBe(false);
    expect(showActivityNav(undefined)).toBe(false);
  });
});

describe("showStatusNav", () => {
  it("follows the session's administers_nodes when the server sends it", () => {
    expect(showStatusNav("member", true)).toBe(true);
    expect(showStatusNav("administrator", false)).toBe(false);
  });

  it("falls back to the role when the server sends none", () => {
    expect(showStatusNav("operator")).toBe(true);
    expect(showStatusNav("owner")).toBe(true);
    expect(showStatusNav("administrator")).toBe(true);
    expect(showStatusNav("member")).toBe(false);
    expect(showStatusNav(undefined)).toBe(false);
  });
});

describe("primaryViewFor", () => {
  it("marks each primary page's own link", () => {
    for (const { id } of PRIMARY_LINKS) expect(primaryViewFor(id)).toBe(id);
  });

  it("keeps My taste under Discover and marks nothing for menu pages", () => {
    expect(primaryViewFor("taste")).toBe("discover");
    for (const view of ["accounts", "settings", "status", "observability"] as const) {
      expect(primaryViewFor(view)).toBeNull();
    }
  });
});

describe("accountLinksForRole", () => {
  it("adds Status for a member who owns a node", () => {
    const ids = accountLinksForRole("member", true).map((link) => link.id);
    expect(ids).toEqual(["taste", "accounts", "settings", "status"]);
  });

  it("repeats no primary page, so every page has one place", () => {
    const primary = PRIMARY_LINKS.map((link) => link.id);
    for (const { id } of accountLinksForRole("owner", true)) expect(primary).not.toContain(id);
  });

  it("leaves Status out for a member who owns none", () => {
    expect(accountLinksForRole("member", false).map((link) => link.id)).not.toContain("status");
  });

  it("adds Observability for the operator, Owners and Administrators only", () => {
    for (const role of ["operator", "owner", "administrator"] as const) {
      expect(accountLinksForRole(role).map((link) => link.id)).toContain("observability");
      expect(showObservabilityNav(role)).toBe(true);
    }
    expect(accountLinksForRole("member", true).map((link) => link.id)).not.toContain(
      "observability",
    );
    expect(showObservabilityNav(undefined)).toBe(false);
  });
});
