/** Keep installation calls inclusive of searches and apply each account allowance once. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { forecast } from "./scripts/forecast.ts";

it("prices monthly background, public and Discord calls without double counting", () => {
  const rows = forecast(1, 3, 100);
  const first = rows[0]!;
  assert.equal(rows.length, 5);
  assert.equal(first.requests, 19_915_000);
  assert.equal(first.searches, 1_540_000);
  assert.equal(first.allTitlesUSD, 10.82);
  assert.equal(first.equalMixUSD, 11.19);
  assert.equal(first.allRecordsUSD, 11.56);
  assert.equal(rows[1]!.requests, rows[2]!.requests);
  assert.ok(rows[1]!.equalMixUSD < rows[2]!.equalMixUSD);
  assert.equal(forecast(0, 0, 0)[0]!.equalMixUSD, 7.97);
});
