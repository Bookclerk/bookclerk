/**
 * Compares every recorded screenshot with its approved baseline.
 *
 * The recording run (stories.spec.ts, app.spec.ts, workers.spec.ts with
 * `--update-snapshots=all`) opens each page once, waits until two screenshots
 * in a row are the same and writes the picture into `VISUAL_RECORDED_DIR`.
 * This check compares those files with `VISUAL_BASELINES_DIR`, so the pages
 * need not be opened again. It has one test per file found there, not per
 * page listed somewhere, so no recorded picture can be left out.
 *
 * The baselines bot reads this run's `results.json` and the
 * `<name>-actual.png` of each failed test, in a folder that ends in
 * `--<viewport>` (scripts/visual_baselines.py, `COMPARE_ACTUAL`). The
 * closing bracket of the test titles gives that folder its double dash.
 */
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import config from "./compare.config.ts";

/**
 * The folder the recording run wrote its screenshots into.
 *
 * @returns Its absolute path.
 * @throws When `VISUAL_RECORDED_DIR` is not set.
 */
function recordedDir(): string {
  const dir = process.env.VISUAL_RECORDED_DIR;
  if (!dir) throw new Error("VISUAL_RECORDED_DIR must name the recorded screenshots' folder");
  return path.resolve(dir);
}

/**
 * Lists the screenshots recorded at one viewport.
 *
 * @param viewport - The viewport project's name, which names its folder.
 * @returns The file names.
 * @throws When there are none: a comparison of nothing must not pass.
 */
function recordedAt(viewport: string): Set<string> {
  const names = readdirSync(path.join(recordedDir(), viewport));
  if (names.length === 0) throw new Error(`no screenshot was recorded at ${viewport}`);
  return new Set(names);
}

/** The recorded file names of each viewport. */
const recorded = new Map(
  (config.projects ?? []).map((p) => [p.name ?? "", recordedAt(p.name ?? "")]),
);

/** Every recorded file name, once even when both viewports have it. */
const names = [...new Set([...recorded.values()].flatMap((files) => [...files]))].sort();

for (const name of names) {
  test(`same as approved (${name})`, () => {
    const viewport = test.info().project.name;
    test.skip(!recorded.get(viewport)?.has(name), `not recorded at ${viewport}`);
    expect(readFileSync(path.join(recordedDir(), viewport, name))).toMatchSnapshot(name);
  });
}
