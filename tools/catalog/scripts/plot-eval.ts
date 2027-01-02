/** Pair two catalog runs on identical local data and packed-model query vectors. */
import { createHash, hash } from "node:crypto";
import { createReadStream, openSync, closeSync, readFileSync, readSync } from "node:fs";
import { join } from "node:path";
import { Engine, ROWS_START_BYTES } from "../../search-words/engine.ts";
import { FieldMaps } from "../field-search.ts";
import { searchPlots, PLOT_ROUTING } from "../plot-search.ts";
import { routedSearch } from "../routed-search.ts";
import { type RangeReader, type SearchVector } from "../search.ts";
import { unifiedSearch } from "../unified-search.ts";
import { plotScore } from "./plot-score.ts";
import { routedFolder } from "./routed-folder.ts";

const [bucketPath, plotPath, modelPath, wasm, set = "low", ...rest] = process.argv.slice(2);
if (
  !bucketPath ||
  !plotPath ||
  !modelPath ||
  !wasm ||
  !["low", "familiar", "memory"].includes(set) ||
  rest.length
)
  throw Error(
    "Usage: plot-eval.ts <bucket-folder> <synopsis.bin> <model-folder> <wasm> [low|familiar|memory]",
  );
const samples = JSON.parse(
  readFileSync(
    join(
      import.meta.dirname,
      set === "familiar" ? "book-plots.json" : "book-plots-" + set + ".json",
    ),
    "utf8",
  ),
) as [string, string | string[]][];
const bucket = routedFolder(bucketPath);
const digest = createHash("sha256");
for await (const chunk of createReadStream(plotPath)) digest.update(chunk);
const key = "search/plots/v1/" + digest.digest("hex") + ".bin";

/** Run the same query role as the online Worker using local model files. */
async function encoder(directory: string, binary: string) {
  // Only the offline Node runner can compile the staged module. Workers
  // receive an already compiled module from their bindings.
  const wasm = WebAssembly as typeof WebAssembly & {
    compile(bytes: Uint8Array): Promise<WebAssembly.Module>;
  };
  const engine = new Engine(await wasm.compile(readFileSync(binary)));
  const manifest = readFileSync(join(directory, "model.json"));
  const config = readFileSync(
    join(import.meta.dirname, "../../search-words/wrangler.toml"),
    "utf8",
  );
  if (hash("sha256", manifest) !== /^MODEL_SHA256 = "([a-f0-9]+)"/m.exec(config)?.[1])
    throw Error("Wrong packed model");
  const files = engine.manifest(manifest);
  const rows = readFileSync(join(directory, files.rows));
  engine.rowsHead(rows.subarray(0, engine.rowsHeadBytes(rows.subarray(0, ROWS_START_BYTES))));
  engine.tokenizer(readFileSync(join(directory, files.tokenizer)));
  engine.graph(readFileSync(join(directory, files.graph)));
  engine.finish();
  return (text: string): SearchVector => {
    const blocks = engine
      .plan(text, "query")
      .map(({ offset, bytes }) => rows.subarray(offset, offset + bytes));
    return { revision: files.revision, vector: engine.vector(text, "query", blocks) };
  };
}

const encode = await encoder(modelPath, wasm);
const fd = openSync(plotPath, "r");
const read: RangeReader = async (path, offset, length) => {
  if (path === key) {
    const data = Buffer.alloc(length);
    if (readSync(fd, data, 0, length, offset) !== length) throw Error("Short synopsis read");
    return data;
  }
  const data = await bucket.get(path, { offset, length });
  if (!data) throw Error("Missing staged range");
  return data;
};
const before: number[] = [],
  after: number[] = [];
let probes = 0;
try {
  for (const [i, [text, expected]] of samples.entries()) {
    const vectors = new Map<string, SearchVector>();
    for (const enabled of [false, true]) {
      let started = false,
        completed = false;
      const found = await unifiedSearch(
        text,
        25,
        [],
        {
          fields: undefined,
          maps: new FieldMaps(),
          read,
          vector: async (query) => {
            const vector = vectors.get(query) ?? encode(query);
            vectors.set(query, vector);
            return vector;
          },
          retrieve: (query, n, v, reader) => routedSearch(query, n, v, PLOT_ROUTING, reader),
          ...(enabled
            ? {
                plot: async (query: SearchVector, reader: RangeReader) => {
                  started = true;
                  const plots = await searchPlots(query, reader);
                  completed = true;
                  if (plots.length) probes++;
                  return plots;
                },
              }
            : {}),
        },
        { recommend: true },
      );
      if (!found?.meaning || (started && !completed))
        throw Error("Incomplete lookup for query " + i);
      const targets = typeof expected === "string" ? [expected] : expected;
      (enabled ? after : before).push(
        found.books.findIndex((book) => targets.includes(book.id)) + 1,
      );
    }
  }
} finally {
  closeSync(fd);
}
if (!probes) throw Error("No synopsis candidates. Check the pinned index and revision.");
console.log(
  JSON.stringify(
    {
      set,
      pin: PLOT_ROUTING,
      key,
      probes,
      baseline: plotScore(before),
      supplemented: plotScore(after),
      before,
      after,
    },
    null,
    2,
  ),
);
