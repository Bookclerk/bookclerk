# Search words

The `bookclerk-search-words` Worker turns the words someone searches for into
the vector the global catalog's own vectors are compared with. It also makes
the vectors of books and episodes whose text changed. It runs the
embedding model a library runs, as Wasm. Our other Workers call it through a
service binding; it has no address. The design is in the
[global catalog ADR](../../docs/adr/global-catalog.md#search-words-to-a-vector).

> [!NOTE]
> Nothing calls this Worker yet: the catalog's binding to it is commented out
> until its first deploy.

## What is here

| File               | What it does                                                                                    |
| ------------------ | ----------------------------------------------------------------------------------------------- |
| `worker.ts`        | The `SearchWords` and `TextVectors` entrypoints, and the model an isolate keeps loaded         |
| `batch.ts` | Makes a book's vector from its pieces and its genre line, as a library does |
| `search-text.ts`   | Trims a search and cuts it at 1,600 characters                                                  |
| `model-files.ts`   | Loads the model from the bucket and reads the token rows some words need                        |
| `engine.ts`        | The Wasm module as a typed object                                                               |
| `model-source.ts` | Where the published model's files are |
| `scripts/publish-model.ts` | Puts the pinned model in the bucket |
| `scripts/build.ts` | Compiles the module from `crates/bookclerk-search-words` and writes the tests' model to `build/` |

## Calling it

Bind the service with `entrypoint = "SearchWords"` and call
`vector(text)`. It answers one of:

- `{ ok: true, model, revision, vector }`, the vector as a `Float32Array` of
  length one;
- `{ ok: false, reason: "invalid" }` for a search without words;
- `{ ok: false, reason: "not_loaded" }` while the bucket has no model.

It has no rate limit, so the caller limits its own users.

For texts to be found, bind `entrypoint = "TextVectors"` and call
`embed(texts)` with 1 to 64 texts, none blank, of at most 400,000 characters
together. It answers one of:

- `{ ok: true, model, revision, vectors }`, one `Float32Array` a text in the
  texts' order. They are the model's own numbers: the caller scales them to
  bytes if it stores them so;
- `{ ok: false, reason: "invalid" }` for a batch over those limits;
- `{ ok: false, reason: "not_loaded" }` while the bucket has no model.

A text may hold the marks a library's book texts hold: `U+001F` parts the
pieces of a long text and `U+001E` comes before its genre line. The pieces are
averaged and the genre line counts as much as they do. A text without marks is
embedded as it is, up to the 512 tokens the model reads.

Measured with bookclerk-a8m-1 in Node on one core: 9 ms for a title or a
genre line, 160 ms for a description of about 700 characters and 0.33 s for
one of 1,600.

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

`npm run publish-model` downloads them from the public registry, checks each
against its SHA-256 and uploads them, unless the bucket has the model. `-- --dry-run` only
downloads and checks.

## Deploy

`.github/workflows/search-words-deploy.yml` deploys the Worker when this folder
or the crates it is built from change on `main`. It puts the model in the
bucket first, so a new model is a change to `MODEL` and `MODEL_SHA256`. What the
Cloudflare token needs is in
[Cloudflare Worker deploys](../../docs/contributing/automation.md#cloudflare-worker-deploys).
