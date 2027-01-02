/** Offline build over the same 1,024 joined partitions as the public work fields. */
import { createHash } from "node:crypto";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { parseId } from "../ids.ts";
import { PRIORITY_PAGES, PRIORITY_PAGE, priorityPrefix } from "../work-editions.ts";
import { joinedPart } from "./field-input.ts";
import { priorityPage, priorities } from "./edition-order.ts";

const [source, output] = process.argv.slice(2);
if (!source || !output) throw Error("Usage: build-edition-order.ts <joined export> <output.bin>");
const pages = Array.from({ length: PRIORITY_PAGES }, () => new Map<string, string[]>());
let total = 0,
  indexed = 0,
  links = 0,
  peak = 0;
for (let i = 0; i < 1024; i++) {
  const path = join(source, i.toString(16).padStart(3, "0") + ".jsonl.gz");
  for await (const { work, editions } of joinedPart(path, i)) {
    total++;
    const ids = priorities(work, editions);
    if (!ids.length) continue;
    const page = pages[priorityPrefix(parseId(work.id)!.bytes)]!;
    if (page.has(work.id)) throw Error("Duplicate work");
    page.set(work.id, ids);
    indexed++;
    links += ids.length;
    peak = Math.max(peak, page.size);
  }
  if (i % 64 === 0) console.log({ i, total, indexed, links, peak });
}
if (!indexed) throw Error("No edition hints in export");
const bytes = Buffer.concat(
  pages.map((p, i) => priorityPage(i, p)),
  PRIORITY_PAGE * PRIORITY_PAGES,
);
await writeFile(output, bytes, { flag: "wx" });
console.log({
  total,
  indexed,
  links,
  peak,
  digest: createHash("sha256").update(bytes).digest("hex"),
});
