# Taste grouping measurements

These are the results of the `grouping_variants` measuring run in
`crates/bookclerk-discover/src/taste_eval_grouping.rs`. It ran on 2026-12-09
against Open Library fixtures embedded with two real model packs.

Each model folder holds:

- `report.md`: the harness report.
- `v3.tsv.gz`: format 3, the first 1,200 characters of the description.
- `t1.tsv.gz`: format 4, the whole description, cut at the model's
  512-token limit.
- `t2.tsv.gz`: format 4, chunked. The whole description is split into
  sentence chunks of at most 1,600 characters, and the chunk vectors are
  averaged.
- `long.txt.gz`: the works whose description is longer than 1,200
  characters.

The fixtures use the harness's six-field TSV format with int8 hex vectors.

## Machine

- Astraeus: openSUSE, 8 cores, 30 GiB, GCC 16.2.1.
- No other heavy job was running.
- ONNX Runtime 1.32.0, from `cargo ensure-onnxruntime`.

## Fixture

| | |
| --- | --- |
| Works kept | 2,817 |
| Works per kind | fantasy 420, science fiction 358, mystery 420, historical fiction 359, war 420, memoir 420, romance 420 |
| Texts embedded | 6,246 |
| Median description | 608 characters |
| Descriptions over 1,200 characters | 386 |
| Embedding time, bekko-a8m | 47 s |
| Embedding time, harrier-270m-q4 | 579 s |

## Harness runs

| Model | Wall time | Peak RSS |
| --- | --- | --- |
| bekko-a8m | 28 s | 147 MiB |
| harrier-270m-q4 | 47 s | 147 MiB |

`/usr/bin/time -v` measured the whole `cargo test` command, and peak RSS
is the largest single process.

## Commands

The model packs were pulled from `ghcr.io/bookclerk/models/<model id>` by
blob digest, the way the host downloads them
(`docs/internals/model-packs.md#the-download`). Every file was checked
against the pinned `model.json`.

```bash
export CARGO_TARGET_DIR=$PWD/target CONFIG_SITE=/dev/null CXXFLAGS='-include cstdint'
cargo ensure-onnxruntime
cargo build --release -p bookclerk-plugin-ai-embedder --example embed
python3 scripts/bench/taste_grouping_fixture.py target/taste-grouping/work \
  target/taste-grouping/out target/release/examples/embed \
  target/taste-grouping/models target/onnxruntime-1.32.0/libonnxruntime.so \
  bekko-a8m harrier-270m-q4
BOOKCLERK_TASTE_GROUPING_DIR=$PWD/target/taste-grouping/out/<model> \
BOOKCLERK_TASTE_GROUPING_REPORT=$PWD/target/taste-grouping/out/<model>/report.md \
  cargo test --release -p bookclerk-discover --lib grouping_variants -- --ignored --nocapture
```

## Problems

- GCC 16 does not compile `third_party/sentencepiece-lite`, because
  `sentencepiece_lite.h` uses `intptr_t` without including `<cstdint>`.
  `CXXFLAGS='-include cstdint'` works around it. The header needs the
  include.
- `cargo test` runs in the crate's folder, so
  `BOOKCLERK_TASTE_GROUPING_DIR` and `BOOKCLERK_TASTE_GROUPING_REPORT` must
  be absolute paths.
- The "Run 7 fixture" sections come from the harness's built-in fixture,
  so they are the same in both reports.
