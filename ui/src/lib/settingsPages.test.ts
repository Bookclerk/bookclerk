import { describe, expect, it } from "vitest";
import type { AuthSession } from "./api";
import {
  FINDABLE_SETTINGS,
  SETTINGS_GROUPS,
  canSeeSettingsPage,
  findSettings,
  minutesUntil,
  pathForSettings,
  settingsAccess,
  settingsFromPath,
  visibleSettingsGroups,
} from "./settingsPages";

/**
 * A patron's session.
 *
 * @param role - The session's role.
 * @param extra - Other parts of it.
 * @returns The session.
 */
function session(role: AuthSession["role"], extra: Partial<AuthSession> = {}): AuthSession {
  return {
    authenticated: true,
    role,
    user: { id: 1, role, status: "active" },
    ...extra,
  } as AuthSession;
}

/**
 * The pages a session's navigation lists.
 *
 * @param role - The session's role.
 * @param extra - Other parts of the session.
 * @returns The page ids, in order.
 */
function pages(role: AuthSession["role"], extra: Partial<AuthSession> = {}): string[] {
  return visibleSettingsGroups(settingsAccess(role, session(role, extra))).flatMap((group) =>
    group.pages.map((page) => page.id),
  );
}

describe("Settings addresses", () => {
  it("round-trips every page", () => {
    for (const { id } of SETTINGS_GROUPS.flatMap((group) => group.pages)) {
      expect(settingsFromPath(pathForSettings({ page: id }))).toEqual({ page: id });
    }
    expect(settingsFromPath(pathForSettings({ page: null }))).toEqual({ page: null });
    const patron = { page: "patrons" as const, patronId: 42 };
    expect(settingsFromPath(pathForSettings(patron))).toEqual(patron);
    const plugin = { page: "plugins" as const, plugin: "s3" };
    expect(pathForSettings(plugin)).toBe("/settings/plugins/s3");
    expect(settingsFromPath(pathForSettings(plugin))).toEqual(plugin);
  });

  it("ignores a trailing slash", () => {
    expect(settingsFromPath("/settings/")).toEqual({ page: null });
    expect(settingsFromPath("/settings/signin/")).toEqual({ page: "signin" });
  });

  it("refuses what is not a page", () => {
    for (const path of [
      "/settingsx",
      "/settings/nope",
      "/settings/patrons/0",
      "/settings/patrons/x",
      "/settings/rules/3",
      "/settings/patrons/3/more",
    ]) {
      expect(settingsFromPath(path), path).toBeNull();
    }
  });
});

describe("what a session sees", () => {
  it("gives a Member their own pages only", () => {
    expect(pages("member")).toEqual(["account", "devices", "notifications", "linked"]);
  });

  it("adds Branches for a Member who looks after one", () => {
    expect(pages("member", { administers_nodes: true })).toContain("branches");
  });

  it("gives an Administrator the patrons but no server page", () => {
    const seen = pages("administrator");
    expect(seen).toEqual(expect.arrayContaining(["patrons", "rules", "signin", "channels"]));
    expect(seen).not.toContain("plugins");
  });

  it("keeps the operator's pages from an Owner until operator access is on", () => {
    expect(pages("owner")).not.toContain("server");
    expect(pages("operator", { elevated: true })).toEqual(
      SETTINGS_GROUPS.flatMap((group) => group.pages.map((page) => page.id)),
    );
  });

  it("hides one's own settings and the operator's while acting as someone", () => {
    const access = settingsAccess(
      "operator",
      session("operator", { impersonating: true } as never),
    );
    expect(access.operator).toBe(false);
    expect(access.ownAccount).toBe(false);
    expect(canSeeSettingsPage("notifications", access)).toBe(false);
    expect(canSeeSettingsPage("plugins", access)).toBe(false);
  });
});

describe("findSettings", () => {
  const owner = settingsAccess("owner", session("owner"));
  const operator = settingsAccess("operator", session("operator"));
  const member = settingsAccess("member", session("member"));

  it("finds a setting by another word for it", () => {
    expect(findSettings("2fa", owner).map((s) => s.label)).toEqual([
      "Authenticator app",
      "Ask for a passkey or authenticator",
    ]);
  });

  it("puts a setting of that name first", () => {
    expect(findSettings("plugin", operator)[0]?.label).toBe("Plugins");
  });

  it("needs every word", () => {
    expect(findSettings("passkey zebra", owner)).toEqual([]);
    expect(findSettings("  ", owner)).toEqual([]);
  });

  it("leaves out what the session can't reach", () => {
    expect(findSettings("format", owner)).toEqual([]);
    expect(findSettings("operator access", member)).toEqual([]);
  });

  it("can find every page", () => {
    const covered = new Set(FINDABLE_SETTINGS.map((setting) => setting.page));
    for (const { id } of SETTINGS_GROUPS.flatMap((group) => group.pages)) {
      expect(covered.has(id), id).toBe(true);
    }
  });
});

describe("minutesUntil", () => {
  const now = Date.parse("2026-01-15T12:00:00Z");
  it("rounds up and stops at the end", () => {
    expect(minutesUntil("2026-01-15T12:14:01Z", now)).toBe(15);
    expect(minutesUntil("2026-01-15T12:00:01Z", now)).toBe(1);
    expect(minutesUntil("2026-01-15T12:00:00Z", now)).toBeNull();
    expect(minutesUntil("soon", now)).toBeNull();
    expect(minutesUntil(null, now)).toBeNull();
  });
});
