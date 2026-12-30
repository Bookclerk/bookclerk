// The route list against the API description: every operation in
// crates/bookclerkd/openapi.json must be classified, the table must not name
// operations the API lacks, and the routes that would let a visitor acquire,
// download, link nodes, install plugins or change sign-in stay refused.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
// Read by Vite when it transforms this test, so the test runs inside the
// Workers runtime without a view of the repository.
import OPENAPI from "../../../crates/bookclerkd/openapi.json?raw";
import { classify, OPERATIONS } from "../src/routes.ts";

/** Every (method, path) in the API description. */
function apiOperations() {
  const spec = JSON.parse(OPENAPI) as {
    paths: Record<string, Record<string, unknown>>;
  };
  const out: string[] = [];
  for (const [path, item] of Object.entries(spec.paths)) {
    for (const method of ["get", "put", "post", "delete", "patch", "head", "options", "trace"]) {
      if (item[method]) out.push(`${method.toUpperCase()} ${path}`);
    }
  }
  return out.sort();
}

/**
 * Every operation that changes something and that a visitor may send, with
 * its verdict. Kept apart from the table in src/routes.ts on purpose: an
 * operation opened there by mistake fails the test until it is added here.
 */
const VISITOR_WRITES = [
  "allow DELETE /api/auth/elevate",
  "allow DELETE /api/auth/impersonate",
  "allow DELETE /api/contributors/{id}/biography",
  "allow DELETE /api/discover/taste/choices",
  "allow DELETE /api/discover/taste/exclusions/{work_id}",
  "allow DELETE /api/follows/{kind}/{id}",
  "allow DELETE /api/library/editions/{id}/chapters",
  "allow DELETE /api/library/editions/{id}/chapters/pin",
  "allow DELETE /api/library/listings/{id}/pin",
  "allow DELETE /api/me/notifications/choices/{type}",
  "allow DELETE /api/playback/bookmarks/{id}",
  "allow DELETE /api/playback/progress/{edition_id}",
  "allow DELETE /api/wishlist/{uuid}",
  "allow PATCH /api/discover/taste",
  "allow PATCH /api/discover/taste/axes/{axis_id}",
  "allow PATCH /api/preferences",
  "allow PATCH /api/sharing/me",
  "allow PATCH /api/stats/settings",
  "allow POST /api/auth/elevate",
  "allow POST /api/auth/impersonate",
  "allow POST /api/discover/price-history",
  "allow POST /api/discover/purchase-hints",
  "allow POST /api/discover/purchase-hints/batch",
  "allow POST /api/discover/refresh",
  "allow POST /api/discover/sync-listening",
  "allow POST /api/discover/taste/matches",
  "allow POST /api/discover/taste/radar",
  "allow POST /api/discover/title-meta",
  "allow POST /api/discover/title-meta/batch",
  "allow POST /api/discover/title-ratings",
  "allow POST /api/discover/title-reviews",
  "allow POST /api/discover/title-sample",
  "allow POST /api/jobs/{id}/cancel",
  "allow POST /api/library/editions/{id}/bookmarks",
  "allow POST /api/library/editions/{id}/chapters/realign",
  "allow POST /api/library/editions/{id}/evidence/reviewed",
  "allow POST /api/library/scan",
  "allow POST /api/library/works/{id}/split",
  "allow POST /api/me/engagement/shelf-visits",
  "allow POST /api/me/engagement/visits",
  "allow POST /api/me/notifications/inbox/read",
  "allow POST /api/observability/query",
  "allow POST /api/playback/sessions",
  "allow POST /api/playback/sessions/{id}/close",
  "allow POST /api/playback/sessions/{id}/sync",
  "allow POST /api/portal/sign-in/{token}",
  "allow POST /api/portal/sign-in/{token}/{rest}",
  "allow POST /api/portal/sources/{source}/connections/{account_id}/pace",
  "allow POST /api/portal/sources/{source}/connections/{account_id}/personal-sync",
  "allow POST /api/portal/sources/{source}/connections/{account_id}/revoke",
  "allow POST /api/portal/sources/{source}/connections/{account_id}/scan",
  "allow POST /api/portal/sources/{source}/connections/{account_id}/permissions/{permission}",
  "allow POST /api/series/{id}/wish",
  "allow POST /api/wishlist",
  "allow PUT /api/contributors/{id}/biography",
  "allow PUT /api/discover/taste/exclusions/{work_id}",
  "allow PUT /api/engagement/settings",
  "allow PUT /api/follows/{kind}/{id}",
  "allow PUT /api/library/editions/{id}/chapters",
  "allow PUT /api/library/editions/{id}/chapters/pin",
  "allow PUT /api/library/listings/{id}/pin",
  "allow PUT /api/library/works/{id}/state",
  "allow PUT /api/me/engagement",
  "allow PUT /api/me/notifications/choices/{type}",
  "allow PUT /api/notifications/offers/{type}",
  "allow PUT /api/notifications/routes/{type}",
  "allow PUT /api/playback/bookmarks/{id}",
  "allow PUT /api/playback/progress/{edition_id}",
  "allow PUT /api/playback/queue",
  "signin POST /api/portal/audible/start",
  "signin POST /api/portal/libro/login",
  "signin POST /api/portal/sources/{id}/login",
  "signin POST /api/portal/sources/{id}/oauth/start",
];

/**
 * Every read the demo refuses a visitor, although a `GET` changes nothing:
 * operator and node routes, downloads, and sign-in callbacks. Kept apart
 * from src/routes.ts for the same reason as {@link VISITOR_WRITES}.
 */
const REFUSED_READS = [
  "deny GET /.well-known/openid-configuration",
  "deny GET /api/auth/branch-consent",
  "deny GET /api/auth/clerk-consent",
  "deny GET /api/auth/oidc/callback",
  "deny GET /api/auth/oidc/clients",
  "deny GET /api/auth/oidc/config",
  "deny GET /api/auth/oidc/elevate",
  "deny GET /api/auth/oidc/login",
  "deny GET /api/auth/player-consent",
  "deny GET /api/auth/tray-handoff",
  "deny GET /api/clerk/v1/connect",
  "deny GET /api/clerk/v1/stores",
  "deny GET /api/config/clerk/stores",
  "deny GET /api/copies/v1/{copy_id}/files/{index}",
  "deny GET /api/library/editions/{id}/ebook",
  "deny GET /api/node/v1/artifacts/{sha256}",
  "deny GET /api/node/v1/connect",
  "deny GET /api/node/v1/info",
  "deny GET /jobs",
  "deny GET /oidc/authorize",
  "deny GET /oidc/jwks",
  "deny GET /oidc/userinfo",
  "deny GET /player/api/authors/{id}",
  "deny GET /player/api/items/{id}",
  "deny GET /player/api/items/{id}/cover",
  "deny GET /player/api/items/{id}/file/{ino}",
  "deny GET /player/api/items/{id}/file/{ino}/download",
  "deny GET /player/api/items/{id}/file/{ino}/{language}",
  "deny GET /player/api/libraries",
  "deny GET /player/api/libraries/{id}",
  "deny GET /player/api/libraries/{id}/authors",
  "deny GET /player/api/libraries/{id}/collections",
  "deny GET /player/api/libraries/{id}/filterdata",
  "deny GET /player/api/libraries/{id}/items",
  "deny GET /player/api/libraries/{id}/narrators",
  "deny GET /player/api/libraries/{id}/personalized",
  "deny GET /player/api/libraries/{id}/playlists",
  "deny GET /player/api/libraries/{id}/search",
  "deny GET /player/api/libraries/{id}/series",
  "deny GET /player/api/libraries/{id}/stats",
  "deny GET /player/api/me",
  "deny GET /player/api/me/items-in-progress",
  "deny GET /player/api/me/listening-sessions",
  "deny GET /player/api/me/listening-stats",
  "deny GET /player/api/me/progress/{id}",
  "deny GET /player/api/series/{id}",
  "deny GET /player/auth/openid",
  "deny GET /player/auth/openid/callback",
  "deny GET /player/auth/openid/mobile-redirect",
  "deny GET /player/healthcheck",
  "deny GET /player/ping",
  "deny GET /player/socket.io",
  "deny GET /player/socket.io/",
  "deny GET /player/status",
  "deny GET /status",
  "deny GET /unsubscribe/{token}",
  "deny GET /m/{token}",
];

describe("route list", () => {
  it("opens to a visitor only the writes listed here", () => {
    const open = OPERATIONS.filter(([m, , verdict]) => m !== "GET" && verdict !== "deny")
      .map(([m, p, verdict]) => `${verdict} ${m} ${p}`)
      .sort();
    assert.deepEqual(open, [...VISITOR_WRITES].sort());
  });

  it("refuses a visitor every read listed here, and no other", () => {
    const refused = OPERATIONS.filter(([m, , verdict]) => m === "GET" && verdict !== "allow")
      .map(([m, p, verdict]) => `${verdict} ${m} ${p}`)
      .sort();
    assert.deepEqual(refused, [...REFUSED_READS].sort());
  });

  it("classifies exactly the API's operations", () => {
    const listed = OPERATIONS.map(([m, p]) => `${m} ${p}`).sort();
    const api = apiOperations();
    const missing = api.filter((op) => !listed.includes(op));
    const extra = listed.filter((op) => !api.includes(op));
    assert.deepEqual(
      missing,
      [],
      `classify these new operations in src/routes.ts: ${missing.join(", ")}`,
    );
    assert.deepEqual(extra, [], `these operations are no longer in the API: ${extra.join(", ")}`);
    assert.equal(new Set(listed).size, listed.length, "an operation is listed twice");
  });

  it("matches each listed operation to itself", () => {
    for (const [method, template, verdict] of OPERATIONS) {
      const path = template.replace(/\{[^}]+\}/g, "x1");
      const got = classify(method, path);
      assert.equal(got.verdict, verdict, `${method} ${template}`);
    }
  });

  it("keeps acquire, downloads, nodes, installs and sign-in changes refused", () => {
    const refused: Array<[string, string]> = [
      ["POST", "/api/library/acquire"],
      ["POST", "/acquire"],
      ["POST", "/scan"],
      ["POST", "/api/config/plugins"],
      ["POST", "/api/config/plugins/k/versions/1/approve"],
      ["PATCH", "/api/settings"],
      ["POST", "/api/config/master-key/recovery-copy"],
      ["PUT", "/api/config/domains/core.output"],
      ["POST", "/api/config/plugin-instances"],
      ["POST", "/api/config/ingress"],
      ["PUT", "/api/config/plugin-instances/1/config"],
      ["PUT", "/api/config/plugin-instances/1/filter"],
      ["POST", "/api/node/v1/enroll"],
      ["GET", "/api/node/v1/connect"],
      ["POST", "/api/config/join/start"],
      ["POST", "/api/config/join/inspect"],
      ["POST", "/api/auth/tray-handoff/prepare"],
      ["POST", "/api/auth/bootstrap"],
      ["POST", "/api/auth/login"],
      ["POST", "/api/auth/logout"],
      ["POST", "/api/portal/logout"],
      ["POST", "/api/portal/redeem"],
      ["POST", "/api/users"],
      ["POST", "/api/users/1/claim-ticket"],
      ["PUT", "/api/auth/oidc/config"],
      ["POST", "/api/events/deliveries/1/retry"],
      ["POST", "/oidc/token"],
    ];
    for (const [m, p] of refused) assert.equal(classify(m, p).verdict, "deny", `${m} ${p}`);
  });

  it("lets a visitor view the demo's own diagnostics reports but not delete them", () => {
    const id = "/api/diagnostics/reports/7c1e4a90-2b6f-4d0e-9a51-3f8e2d61b0c4";
    assert.equal(classify("GET", id).verdict, "allow");
    assert.equal(classify("DELETE", id).verdict, "deny");
  });

  it("counts every store sign-in start", () => {
    for (const p of ["/api/portal/libro/login", "/api/portal/sources/chirp/login"]) {
      assert.equal(classify("POST", p).verdict, "signin", p);
    }
  });

  it("counts browser sign-in starts and serves their pages", () => {
    for (const p of ["/api/portal/audible/start", "/api/portal/sources/audible/oauth/start"]) {
      assert.equal(classify("POST", p).verdict, "signin", p);
    }
    const page = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";
    for (const p of [page, `${page}/`, `${page}/ap/signin`, `${page}/ap/mfa/new-otp/`]) {
      assert.equal(classify("GET", p).verdict, "allow", p);
      assert.equal(classify("POST", p).verdict, "allow", p);
    }
    assert.equal(classify("PUT", `${page}/ap/signin`).verdict, "deny");
    for (const p of [
      "/api/portal/sign-in",
      "/api/portal/sign-in/",
      `${page}//ap`,
      `${page}/../../library/acquire`,
      `${page}/%2e%2e/x`,
    ]) {
      assert.equal(classify("GET", p).verdict, "deny", p);
    }
  });

  it("refuses encoded and dotted spellings of refused routes", () => {
    for (const p of [
      "/api/library/%61cquire",
      "/api/library/acquire%2F",
      "/api/library/works/../acquire",
      "/api/library/works/%2e%2e/acquire",
      "/api//library/acquire",
      "/api/library/acquire/",
      "/API/library/acquire",
      "/api/library/works/a%2Fb",
      "/api/library/works/%",
      "/api/library/works/%00",
    ]) {
      assert.equal(classify("POST", p).verdict, "deny", p);
      assert.equal(classify("GET", p).verdict, "deny", p);
    }
  });

  it("serves the web app's pages and files, read-only", () => {
    for (const p of [
      "/",
      "/library",
      "/accounts",
      "/assets/index-abc.js",
      "/favicon.ico",
      "/join/approve",
    ]) {
      assert.equal(classify("GET", p).verdict, "allow", p);
      assert.equal(classify("HEAD", p).verdict, "allow", p);
      assert.equal(classify("POST", p).verdict, "deny", p);
    }
  });

  it("refuses API paths the description does not list", () => {
    for (const p of [
      "/api/unknown",
      "/api/library",
      "/oidc/other",
      "/.well-known/x",
      "/integrations/a/b",
    ]) {
      assert.equal(classify("GET", p).verdict, "deny", p);
    }
    assert.equal(classify("OPTIONS", "/api/status").verdict, "deny");
    assert.equal(classify("GET", "relative").verdict, "deny");
  });
});
