// The switch that keeps scheduled imports off until they are turned on.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { IMPORT_SOURCES, importEnabled } from "./import-switch.ts";

describe("importEnabled", () => {
  it("turns on only the sources named", () => {
    for (const off of [undefined, "", " ", ",", " , "])
      for (const source of IMPORT_SOURCES) assert.equal(importEnabled(off, source), false);
    assert.equal(importEnabled("wikidata", "wikidata"), true);
    assert.equal(importEnabled(" wikidata ,", "wikidata"), true);
    assert.equal(importEnabled("wikidata", "podcast-feeds"), false);
    assert.equal(importEnabled("wikidata,podcast-feeds", "podcast-feeds"), true);
  });

  it("refuses a name that is no import", () => {
    for (const wrong of ["wikidat", "all", "true", "Wikidata", "wikidata,librivx"])
      assert.throws(() => importEnabled(wrong, "wikidata"), /SCHEDULED_IMPORTS/);
  });
});
