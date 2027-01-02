/** Pipe to the same offline encoder as export-texts.ts with the same model revision. */
import { createReadStream } from "node:fs";
import { once } from "node:events";
import { linesOf } from "./lines.ts";
import { plotDocument } from "./plot-pack.ts";

const [source] = process.argv.slice(2);
if (!source) throw Error("Usage: export-plots.ts <search.jsonl>");
for await (const line of linesOf(createReadStream(source))) {
  const doc = plotDocument(line);
  if (doc && !process.stdout.write(JSON.stringify({ id: doc.id, text: doc.text }) + "\n"))
    await once(process.stdout, "drain");
}
