/** Replay and mutate the staging authorization boundary under workerd. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { stageAllowed } from "./title-stage.ts";

it("allows only the read-only preview routes with a matching live credential", () => {
  const now = 1800000000000;
  const corpus = seeds("title_stage");
  const paths = [
    "/catalog/v1/session",
    "/catalog/v1/lookup",
    "/catalog/v1/records",
    "/catalog/v1/search",
    "/catalog/v1/fields",
    "/catalog/v1/names",
    "/catalog/v1/podcasts/search",
    "/catalog/v1/podcasts/episodes/search",
  ];
  const key = "a".repeat(64);
  for (const path of paths) {
    assert.ok(stageAllowed("POST", path, key, key, String(now + 1), now));
    assert.ok(!stageAllowed("POST", path, key, key, String(now), now));
    assert.ok(!stageAllowed("POST", path, key, key, String(now - 1), now));
  }
  for (let i = 0; i < 3000 + corpus.length; i++) {
    const random = rng(i);
    const [name, raw] = corpus[i] ?? choose(random, corpus);
    const input = JSON.parse(raw) as {
      method: string;
      path: string;
      key: string;
      value: string | null;
      until: string;
    };
    if (i >= corpus.length) {
      const prop = choose(random, ["method", "path", "key", "value", "until"] as const);
      input[prop] = mutate(random, input[prop] ?? "", [
        "POST",
        "GET",
        ...paths,
        "/",
        "%2f",
        "0",
        "1",
        "Infinity",
        "a",
        ", ",
        key,
      ]);
      if (i % 5 === 0) input.value = input.key;
    }
    const { method, path, key: secret, value, until } = input;
    const deadline = Number(until);
    const allowed = stageAllowed(method, path, value, secret, until, now);
    const expected =
      paths.includes(path) &&
      method === "POST" &&
      secret.length === 64 &&
      value === secret &&
      Array.from(secret).every((c) => "0123456789abcdef".includes(c)) &&
      Number.isSafeInteger(deadline) &&
      String(deadline) === until &&
      until.length === 13 &&
      deadline > now;
    assert.equal(allowed, expected);
    if (i < corpus.length)
      assert.equal(
        allowed,
        ["valid.json", "search.json", "fields.json", "names.json"].includes(name),
      );
  }
});
