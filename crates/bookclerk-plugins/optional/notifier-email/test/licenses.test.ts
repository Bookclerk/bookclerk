/** Tests for the list of npm packages in the bundle and their licences. */

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import type { Metafile } from "esbuild";

import { bundledPackages, packageFolder } from "../scripts/licenses.ts";

/** Writes a package's `package.json` and other files under `root`. */
function put(root: string, folder: string, manifest: object, files: Record<string, string>): void {
  const path = join(root, folder);
  mkdirSync(path, { recursive: true });
  writeFileSync(join(path, "package.json"), JSON.stringify(manifest));
  for (const [name, text] of Object.entries(files)) writeFileSync(join(path, name), text);
}

test("an input belongs to the innermost package around it", () => {
  assert.equal(packageFolder("src/index.ts"), null);
  assert.equal(packageFolder("node_modules/react/index.js"), "node_modules/react");
  assert.equal(
    packageFolder("node_modules/@a/b/node_modules/@c/d/lib/x.js"),
    "node_modules/@a/b/node_modules/@c/d",
  );
});

test("lists each third-party package with code in the bundle once", (t) => {
  const root = mkdtempSync(join(tmpdir(), "licenses-"));
  t.after(() => rmSync(root, { recursive: true }));
  put(
    root,
    "node_modules/b",
    { name: "b", version: "1.0.0", license: "MIT" },
    {
      LICENSE: "B terms\r\nline two\n",
      "NOTICE.md": "B notice\n",
      "index.js": "",
    },
  );
  put(root, "node_modules/a", { name: "a", version: "2.0.0" }, {});
  put(root, "node_modules/unused", { name: "unused", version: "1.0.0" }, {});
  put(root, "node_modules/@bookclerk/email", { name: "@bookclerk/email", version: "0.1.0" }, {});
  const input = (bytesInOutput: number) => ({ bytesInOutput });
  const metafile: Metafile = {
    inputs: {},
    outputs: {
      "modules/index.js": {
        bytes: 1,
        imports: [],
        exports: [],
        inputs: {
          "src/index.ts": input(1),
          "node_modules/b/index.js": input(1),
          "node_modules/b/other.js": input(1),
          "node_modules/a/index.js": input(1),
          "node_modules/unused/index.js": input(0),
          "node_modules/@bookclerk/email/src/mime.ts": input(1),
        },
      },
    },
  };
  assert.deepEqual(bundledPackages(metafile, root), [
    { name: "a", version: "2.0.0", identifier: null, text: "" },
    { name: "b", version: "1.0.0", identifier: "MIT", text: "B terms\nline two\n\nB notice" },
  ]);
});

test("the committed list names what the notifier bundles", () => {
  const list = JSON.parse(
    readFileSync(new URL("../third-party-licenses.json", import.meta.url), "utf8"),
  ) as { name: string; text: string }[];
  assert.ok(list.some(({ name }) => name === "react"));
  assert.ok(list.every(({ text }) => text.length > 500));
});
