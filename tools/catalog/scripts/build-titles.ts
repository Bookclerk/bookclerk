/** Build only local side files. Publishing to B2 is a separate step. */
import { buildTitles } from "./title-pack.ts";
const [snapshot, out] = process.argv.slice(2);
if (!snapshot || !out)
  throw new Error("usage: node scripts/build-titles.ts <snapshot> <persistent-output-folder>");
console.log(JSON.stringify(await buildTitles(snapshot, out)));
