# Search words

The `bookclerk-search-words` Worker turns the words someone searches for into
the vector the global catalog's own vectors are compared with. It runs the
embedding model a library runs, as Wasm. Our other Workers call it through a
service binding; it has no address. The design is in the
[global catalog ADR](../../docs/adr/global-catalog.md#search-words-to-a-vector).

> [!NOTE]
> Nothing deploys this Worker yet, and its bucket does not exist.

## What is here

| File               | What it does                                                                                    |
| ------------------ | ----------------------------------------------------------------------------------------------- |
| `worker.ts`        | The `SearchWords` entrypoint, and the model an isolate keeps loaded                             |
| `search-text.ts`   | Trims a search and cuts it at 1,600 characters                                                  |
| `model-files.ts`   | Loads the model from the bucket and reads the token rows some words need                        |
| `engine.ts`        | The Wasm module as a typed object                                                               |
| `scripts/build.ts` | Compiles the module from `crates/bookclerk-search-words` and writes the tests' model to `build/` |

## Calling it

Bind the service with `entrypoint = "SearchWords"` and call
`vector(text)`. It answers one of:

- `{ ok: true, model, revision, vector }`, the vector as a `Float32Array` of
  length one;
- `{ ok: false, reason: "invalid" }` for a search without words;
- `{ ok: false, reason: "not_loaded" }` while the bucket has no model.

It has no rate limit, so the caller limits its own users.

## Building and testing

You need the repository's Rust toolchain and Node.

1. `npm ci`
2. `npm run build`, again after a change to the Rust crates
3. `npm run typecheck`, `npm run lint` and `npm test`

The tests run a tiny model through the real Wasm module inside the Workers
runtime.

## The model

`MODEL` and `MODEL_SHA256` in `wrangler.toml` name the model and the SHA-256
of its `model.json`. A test holds them to the embedder plugin's default. The
bucket holds the published pack's `model.json`, `tokenizer.spm.fb`,
`core.onnx` and `base.rows` under `<MODEL>/<MODEL_SHA256>/`
([model packs](../../docs/internals/model-packs.md)).
