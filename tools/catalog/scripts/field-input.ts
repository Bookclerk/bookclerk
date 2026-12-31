/** One immutable public work partition shared by the field builders. */
import { createReadStream } from "node:fs";
import { createGunzip } from "node:zlib";
import { bucketOf, parseId } from "../ids.ts";
import type { RecordAnswer } from "../records.ts";
import { linesOf } from "./lines.ts";

/** Accept a trusted export with ordered work keys in one high-ten-bit partition.
 * @yields The requested published works, their linked editions and resolved names.
 */
export async function* joinedPart(
  file: string,
  i: number,
  keep: (key: string) => boolean = () => true,
) {
  let previous = "";
  const input = createReadStream(file);
  const unzip = createGunzip();
  input.on("error", (e) => unzip.destroy(e));
  for await (const line of linesOf(input.pipe(unzip))) {
    // The normal export puts the work key first. Skip decoding unrelated edition records.
    const first = /^\{"work":\{"id":"(W[0-7][0-9A-HJKMNP-TV-Z]{25})"/.exec(line)?.[1];
    if (first && !keep(first)) continue;
    const { work, editions, names } = JSON.parse(line) as {
      work: RecordAnswer;
      editions: RecordAnswer[];
      names: Record<string, string>;
    };
    const id = parseId(work.id);
    if (id?.kind !== "work" || bucketOf(id.bytes) >>> 2 !== i || work.id <= previous)
      throw new Error("unordered work export");
    previous = work.id;
    if (keep(work.id)) yield { work, editions, names: new Map(Object.entries(names)) };
  }
}
