import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import { VERSION } from "../src/version.ts";

const MANIFEST = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");

test("the version sent to sites is the manifest's", () => {
  assert.equal(/^version = "([^"]+)"$/m.exec(MANIFEST)?.[1], VERSION);
});

test("every built module is listed", () => {
  const listed = [...MANIFEST.matchAll(/^path = "([^"]+)"$/gm)].map((match) => match[1]);
  assert.deepEqual(listed.sort(), readdirSync(new URL("../modules/", import.meta.url)).sort());
});
