/**
 * The modules the S3 guest shares with the R2 guest stay byte-identical
 * copies: each guest compiles only its own `src/`, so the copies are how
 * the two share the signer, the store and their readers. The R2 guest's
 * tests and fuzz targets cover them; this test keeps the S3 copies from
 * drifting.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

/** The shared modules, by file name under each guest's `src/`. */
const SHARED = ["body.ts", "hash.ts", "s3-xml.ts", "sigv4.ts", "store.ts"];

test("the modules shared with the R2 guest are identical copies", () => {
  for (const name of SHARED) {
    const ours = readFileSync(new URL(`../src/${name}`, import.meta.url), "utf8");
    const theirs = readFileSync(
      new URL(`../../destination-r2/src/${name}`, import.meta.url),
      "utf8",
    );
    assert.equal(ours, theirs, `src/${name} differs from the R2 guest's copy; copy it over`);
  }
});
