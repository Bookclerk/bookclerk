import { describe, expect, it } from "vitest";
import type { ConsentScope } from "@/lib/api";
import {
  consentScopesSummary,
  missingRequired,
  scopeLocked,
  seedScopes,
  toggleScope,
} from "@/lib/consentScopes";

const row = (scope: string, more: Partial<ConsentScope> = {}): ConsentScope => ({
  scope,
  sentence: scope,
  sensitive: false,
  required: false,
  reasons: [],
  events: [],
  ...more,
});

const DOWNLOADS = row("library.downloads:read", { required: true });
const PROGRESS = row("activity.progress:read");
const WHO = row("activity.progress.identity:read", { extends: PROGRESS.scope });
const SENDS = row("plugins.price_dropped:write");
const ROWS = [PROGRESS, WHO, DOWNLOADS, SENDS];

describe("consent scopes", () => {
  it("ticks everything on a first approval", () => {
    expect(seedScopes(ROWS)).toEqual(ROWS.map((r) => r.scope));
  });

  it("keeps what was turned down unticked, with what extends it", () => {
    expect(seedScopes(ROWS, { refusedScopes: [PROGRESS.scope] })).toEqual([
      DOWNLOADS.scope,
      SENDS.scope,
    ]);
    expect(seedScopes(ROWS, { refusedScopes: [DOWNLOADS.scope] })).toContain(DOWNLOADS.scope);
  });

  it("locks a needed scope only until it has been approved", () => {
    expect(scopeLocked(DOWNLOADS)).toBe(true);
    expect(scopeLocked(DOWNLOADS, { scopes: [] })).toBe(true);
    expect(scopeLocked(DOWNLOADS, { scopes: [DOWNLOADS.scope] })).toBe(false);
    expect(scopeLocked(PROGRESS)).toBe(false);
  });

  it("moves a scope and what extends it together", () => {
    const all = ROWS.map((r) => r.scope);
    expect(toggleScope(ROWS, all, PROGRESS.scope, false)).toEqual([DOWNLOADS.scope, SENDS.scope]);
    expect(toggleScope(ROWS, all, WHO.scope, false)).toEqual([
      PROGRESS.scope,
      DOWNLOADS.scope,
      SENDS.scope,
    ]);
    expect(toggleScope(ROWS, [], WHO.scope, true)).toEqual([PROGRESS.scope, WHO.scope]);
    expect(toggleScope(ROWS, [], PROGRESS.scope, true)).toEqual([PROGRESS.scope]);
  });

  it("names the needed scopes that are missing", () => {
    expect(missingRequired(ROWS, [PROGRESS.scope])).toEqual([DOWNLOADS]);
    expect(missingRequired(ROWS, [DOWNLOADS.scope])).toEqual([]);
  });

  it("sums up the choice in one line", () => {
    expect(consentScopesSummary(ROWS, seedScopes(ROWS))).toBe(
      "Learns about reading progress and downloads, and who it was. Sends price_dropped to other plugins",
    );
    expect(consentScopesSummary(ROWS, [DOWNLOADS.scope])).toBe("Learns about downloads");
    expect(consentScopesSummary(ROWS, [])).toBe("Learns and sends nothing");
    const chirp = row("plugins.price_dropped@platform:bookclerk/source-chirp:read");
    expect(consentScopesSummary([chirp], [chirp.scope])).toBe("Learns about price_dropped");
  });
});
