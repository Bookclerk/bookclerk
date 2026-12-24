import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AuthSession, ListedUser } from "./api";
import {
  assignableRoles,
  canManagePatron,
  filterPatrons,
  formatWhen,
  isLastOwner,
  presenceKind,
  presenceLabel,
  roleName,
} from "./patrons";

const NOW = Date.parse("2026-01-15T12:00:00Z");

/**
 * A listed patron.
 *
 * @param parts - What differs from an active Member.
 * @returns The patron.
 */
function patron(parts: Partial<ListedUser>): ListedUser {
  return { id: 1, role: "member", status: "active", ...parts } as ListedUser;
}

/**
 * A time before the tests' clock.
 *
 * @param minutes - How long before.
 * @returns The RFC 3339 time.
 */
function ago(minutes: number): string {
  return new Date(NOW - minutes * 60_000).toISOString();
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(NOW);
});
afterEach(() => vi.useRealTimers());

describe("presence", () => {
  it("puts disabled before playback, and playback before the session", () => {
    const listening = { title: "Dune", last_listened_at: ago(1) } as ListedUser["listening"];
    const live = { online: true, last_active_at: ago(1), listening };
    expect(presenceKind(patron({ ...live, status: "disabled" }))).toBe("disabled");
    expect(presenceKind(patron(live))).toBe("listening");
    expect(presenceLabel(patron(live))).toBe("Listening to Dune");
  });

  it("tells active, idle, offline and never signed in apart", () => {
    expect(presenceKind(patron({ online: true, last_active_at: ago(4) }))).toBe("active");
    expect(presenceKind(patron({ online: true, last_active_at: ago(6) }))).toBe("idle");
    expect(presenceKind(patron({ last_seen_at: ago(600) }))).toBe("offline");
    expect(presenceLabel(patron({}))).toBe("Never signed in");
  });
});

describe("who may change whom", () => {
  const as = (role: string, elevated = false) => ({ role, elevated }) as unknown as AuthSession;

  it("lets each role assign only the ones below it, until elevated", () => {
    expect(assignableRoles(null)).toEqual([]);
    expect(assignableRoles(as("member"))).toEqual([]);
    expect(assignableRoles(as("administrator"))).toEqual(["member"]);
    expect(assignableRoles(as("owner"))).toEqual(["member", "administrator"]);
    expect(assignableRoles(as("owner", true))).toContain("owner");
    expect(assignableRoles(as("operator"))).toContain("owner");
  });

  it("lets anyone change themselves", () => {
    const self = patron({ id: 7, role: "owner" });
    expect(canManagePatron(as("owner"), self, 7)).toBe(true);
    expect(canManagePatron(as("owner"), self, 8)).toBe(false);
  });

  it("knows the last active Owner", () => {
    const a = patron({ id: 1, role: "owner" });
    const b = patron({ id: 2, role: "owner", status: "disabled" });
    expect(isLastOwner([a, b], a)).toBe(true);
    expect(isLastOwner([a, b], b)).toBe(false);
    expect(isLastOwner([a, { ...b, status: "active" }], a)).toBe(false);
  });
});

describe("filterPatrons", () => {
  const kit = patron({ id: 3, display_name: "Kit", last_seen_at: ago(60) });
  const sam = patron({
    id: 4,
    email: "sam@example.com",
    status: "disabled",
    integrations: [
      { source: "libro", label: "Libro.fm", account_id: "s1" },
    ] as unknown as ListedUser["integrations"],
  });
  const new_ = patron({ id: 5, login_name: "newcomer" });
  const all = [kit, sam, new_];

  it("matches names, emails and stores", () => {
    expect(filterPatrons(all, " KIT ", "all")).toEqual([kit]);
    expect(filterPatrons(all, "libro.fm", "all")).toEqual([sam]);
    expect(filterPatrons(all, "", "all")).toEqual(all);
  });

  it("narrows by status", () => {
    expect(filterPatrons(all, "", "active")).toEqual([kit, new_]);
    expect(filterPatrons(all, "", "disabled")).toEqual([sam]);
    expect(filterPatrons(all, "", "invited")).toEqual([new_]);
  });
});

describe("words", () => {
  it("names the roles, and shows an unknown one as it is", () => {
    expect(roleName("owner")).toBe("Owner");
    expect(roleName("curator")).toBe("curator");
  });

  it("shows a dash for no time and the text of a bad one", () => {
    expect(formatWhen(null)).toBe("—");
    expect(formatWhen("soon")).toBe("soon");
  });
});
