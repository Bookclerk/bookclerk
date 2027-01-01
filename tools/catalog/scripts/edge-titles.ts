/** Compare complete public plugin answers through the real Cloudflare HTTP endpoints. */
import assert from "node:assert/strict";
import { timingsOf } from "./edge-connection.ts";
import {
  CatalogClient,
  sessionBody,
} from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/client.ts";
import { SESSION_WORK_BITS } from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";

const built = "../../../crates/bookclerk-plugins/optional/metadata-catalog/modules/books.js";
const { search } = (await import(built)) as {
  search: (client: CatalogClient, params: { title: string; author: string }) => Promise<unknown[]>;
};
const origin = process.env["STAGE_ORIGIN"];
const secret = process.env["STAGE_KEY"];
const staging = !!origin;
if (staging) {
  assert.equal(origin, "http://127.0.0.1:8787");
  assert.ok(secret);
}
let operation = "start";
/** Exclude one-time sign-in and client pacing. Include full response transfer. */
function reader(indexed: boolean) {
  const stats = { calls: 0, bytes: 0, ms: 0, hits: 0 };
  let times: Record<string, number> = {};
  const client = new CatalogClient({
    ...(indexed && staging ? { workBits: 0 } : {}),
    fetch: async (url, init) => {
      const path = new URL(url).pathname;
      const session = path.endsWith("/session");
      const headers = new Headers(init.headers);
      let body = init.body ?? null;
      if (!indexed) headers.delete("x-catalog-view");
      if (indexed && origin && secret) {
        url = origin + path;
        headers.set("x-stage-key", secret);
        if (session)
          body = await sessionBody(
            "https://stage.invalid" + path,
            Math.floor(Date.now() / 1000),
            SESSION_WORK_BITS,
          );
      }
      operation = (indexed ? "indexed" : "baseline") + path;
      if (indexed && !session) {
        assert.ok(path.endsWith("/lookup"));
        assert.equal(headers.get("x-catalog-view"), "titles");
        assert.match(String(body), /^\{"prefixes":\["[0-9a-f]{5}"\]\}$/);
      }
      const start = performance.now();
      const response = await fetch(url, {
        ...init,
        headers,
        body,
        redirect: "error",
      });
      operation += " " + response.status;
      assert.equal(response.status, 200);
      if (session) return response;
      const data = await response.arrayBuffer();
      stats.ms += Math.round(performance.now() - start);
      stats.calls++;
      for (const [metric, n] of Object.entries(timingsOf(response))) {
        times[metric] =
          metric === "slowestMs" ? Math.max(times[metric] ?? 0, n) : (times[metric] ?? 0) + n;
      }
      stats.bytes += data.byteLength;
      assert.match(response.headers.get("cache-control") ?? "", /no-store/);
      if (indexed) {
        const page = JSON.parse(new TextDecoder().decode(data));
        assert.ok(Array.isArray(page.titles));
        stats.hits++;
      }
      return new Response(data);
    },
  });
  return async (title: string, author: string) => {
    times = {};
    Object.assign(stats, { calls: 0, bytes: 0, ms: 0, hits: 0 });
    const results = await search(client, { title, author });
    return { results, metrics: { ...stats, ...times } };
  };
}
try {
  if (origin && secret) {
    operation = "staging access";
    const url = origin + "/catalog/v1/lookup";
    for (let i = 0; i < 12; i++) {
      const r = await fetch(url, {
        method: "POST",
        headers: { "x-stage-key": secret },
        redirect: "error",
        signal: AbortSignal.timeout(10000),
      }).catch(() => undefined);
      await r?.body?.cancel();
      if (r?.status === 401) break;
      if (i === 11) throw new Error("not ready");
      await new Promise((resolve) => setTimeout(resolve, 5000));
    }
    const blocked = await fetch(url, { method: "POST", redirect: "error" });
    assert.equal(blocked.status, 404);
  }
  const ordinary = reader(false),
    fast = reader(true);
  let normal = 0,
    first = 0,
    warm = 0;
  for (const [title, author] of [
    ["Dune", "Frank Herbert"],
    ["Pride and Prejudice", "Jane Austen"],
    ["The Left Hand of Darkness", "Ursula K. Le Guin"],
    ["Bookclerk No Such Title 46291", "Nobody"],
  ] as const) {
    const base = await ordinary(title, author);
    if (title === "Dune" || title === "Pride and Prejudice") assert.ok(base.results.length);
    const times = [];
    for (let trial = 0; trial < 3; trial++) {
      const result = await fast(title, author);
      operation = "parity " + title;
      assert.equal(result.metrics.hits, 1);
      assert.deepEqual(result.results, base.results);
      times.push(result.metrics);
      if (!trial) first += result.metrics.ms;
      else warm += result.metrics.ms;
    }
    normal += base.metrics.ms;
    console.log(
      JSON.stringify({
        title,
        results: base.results.length,
        baseline: base.metrics,
        indexed: times,
      }),
    );
  }
  operation = "latency";
  assert.ok(first < normal && warm / 2 < normal);
  console.log(JSON.stringify({ normal, first, warm: warm / 2, staging }));
} catch {
  console.error({ operation });
  throw new Error("Cloudflare title benchmark failed");
}
