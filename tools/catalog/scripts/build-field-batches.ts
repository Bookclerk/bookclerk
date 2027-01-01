/** Entrypoint for parallel local or container builds using completed public join files. */
import { hash } from "node:crypto";
import { existsSync, readFileSync, statfsSync } from "node:fs";
import { join } from "node:path";
import { argv } from "node:process";
import { setTimeout as delay } from "node:timers/promises";
import { FieldBatches, GROUPS } from "./field-batches.ts";
import { joinedPart } from "./field-input.ts";
import { workDocument } from "./field-documents.ts";

/** Project one immutable partition.
 * @yields A complete public work document.
 */
async function* docs(file: string, slot: number) {
  for await (const book of joinedPart(file, slot)) yield workDocument(book);
}

const [action, generation, input, out, start = "0", stride = "1", reserve = "0", ...extra] =
  argv.slice(2);
const first = Number(start),
  step = Number(stride),
  minimum = Number(reserve);
if (
  !generation ||
  !input ||
  !out ||
  extra.length ||
  !["prepare", "reduce", "seal"].includes(action ?? "") ||
  !Number.isSafeInteger(first) ||
  first < 0 ||
  !Number.isSafeInteger(step) ||
  step < 1 ||
  first >= step ||
  step > 1024 ||
  !Number.isSafeInteger(minimum) ||
  minimum < 0
)
  throw new Error(
    "usage: build-field-batches.ts prepare|reduce|seal <generation> <joined> <output> [worker-index worker-count reserve-GiB]",
  );

/** Respect an operator's free-space floor between batches. */
function available() {
  if (!minimum) return;
  const stat = statfsSync(out!);
  if (stat.bavail * stat.bsize < minimum * 1024 ** 3)
    throw new Error("insufficient scratch reserve");
}
const build = new FieldBatches(out, generation, 1024);
if (action === "prepare") {
  for (let slot = first; slot < 1024; slot += step) {
    const file = join(input, slot.toString(16).padStart(3, "0") + ".jsonl.gz");
    for (let attempt = 0; !existsSync(file) && attempt < 360; attempt++) await delay(5000);
    available();
    const source = hash("sha256", readFileSync(file), "buffer");
    const result = await build.prepare(slot, source, docs(file, slot));
    console.log(JSON.stringify({ slot, ...result }));
  }
} else if (action === "reduce") {
  for (let group = first; group < GROUPS; group += step) {
    available();
    await build.reduce([group]);
    console.log(JSON.stringify({ group }));
  }
} else {
  available();
  console.log(JSON.stringify(build.seal(available)));
}
