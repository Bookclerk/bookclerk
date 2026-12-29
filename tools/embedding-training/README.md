# Embedding model training

The scripts that trained `bookclerk-a8m-1`, the model the `embedder` plugin
runs. What they do and what was measured is in
[Training the embedding model](../../docs/internals/embedding-training.md).

They are research tools for a maintainer with a graphics card, not part of
any build. Nothing in the workspace, the packages or CI runs them.

## What you set

Nothing about a machine is written into the scripts. Every script runs in
a work folder of your choice and reads and writes below it (`data/`,
`vec/`, `models/`, `onnx/`, `logs/`). The rest comes from arguments and
these variables:

| Variable | Read by | Meaning |
| --- | --- | --- |
| `TRAINING_BUCKET` | `upload.py` | Name of the private bucket the corpus is kept in. A key for any other bucket is refused. |
| `BEKKO_DIR` | every script that loads the base model | Folder with the base model's files. Unset, the pinned revision is fetched from the hub. |
| `OPEN_LIBRARY_DUMP`, `WIKIDATA_DUMP` | `bundle.py` | Dates of the dumps the catalog records were built from, written into the manifest. |
| `LLAMA_DIR`, `CHAT_GGUF` | `chat-server.sh` | Folder with `llama-server`, and the chat model's file. |
| `CHAT_HOST`, `CHAT_PORT` | `chat-server.sh`, `llm.py`, `regen-phrases.sh` | Where the chat model listens. Default `127.0.0.1:18080`. |
| `CHAT_MODEL`, `CHAT_MODEL_REVISION`, `LLAMA_CPP_BUILD` | `phrases_bundle.py` | The chat model's pins, written beside the phrases. |
| `SEQS` | `llm.py` | Requests sent to the chat model at once. Default 8. |

The bucket's key is read from standard input as JSON, `{"id": …, "key": …}`.
It is never an argument or a variable, and no script stores it.

> [!WARNING]
> Transcripts of audiobooks are private. `own_bundle.py` and the `-own`
> forms of `upload.py` send them only to the private bucket. Never commit
> them, print them or put them in a log.

## The scripts, in the order a new model uses them

1. **Catalog export.** `export.py`, `pairs.py`, `pairs_filter.py`,
   `second_desc.py`, `drop_authors.py` and `series_dev.py` read the global
   catalog's record files (`catalog.py` holds the shared reading code) and
   write the training rows, the pairs and the held-out tests. `general.py`
   prepares the general text the anchor uses.
2. **Teachers.** `encode.py` saves each teacher's vectors for the training
   rows. It can be stopped and started again.
3. **Search phrases.** `chat-server.sh` serves a chat model with llama.cpp
   and `llm.py phrases` has it write what a patron might type for a book.
4. **Transcripts.** `whisper_run.py` transcribes samples of audio files,
   `own_split.py` fixes which books are held out for good, and
   `lib_embed.py` with `lib_score.py` score a model on that library.
5. **Training.** `train_gpu.py` is the main stage and `final_tune.py` the
   last step on transcripts. `gpu.py` and `common.py` hold what they share.
   `run.sh` runs one step at low priority and waits while something else
   uses the card.
6. **The shipped form.** `pack8.py` rounds a model to 8 bits as
   `scripts/model_packs.py` does and scores both forms, `unround.py` finds
   which matrix products must stay in 32-bit floats, `check64.py` is the
   pack's own agreement check and `bar.py` judges the result.
7. **Keeping it.** `bundle.py`, `own_bundle.py`, `phrases_bundle.py` and
   `rebuild_bundle.py` lay the corpus, the transcripts, the phrases and the
   rebuild kit out as the bucket holds them, each with a manifest of
   checksums. `upload.py` sends them and verifies the copy without
   downloading it.

Each script's first lines say how to call it.

## Rebuilding a model from the bucket

`rebuild.py` fetches a snapshot, trains, packs and scores. It ends with
exit code 0 (passes the bar), 1 (misses it), 2 (a stage failed) or 3
(stopped early, as asked). Everything it uses is pinned in the snapshot's
`rebuild/SPEC.json`: every file with its SHA-256, both teachers and the
base model with their revisions, the locked packages
(`requirements.lock`, with hashes), seeds, settings, the commit of these
scripts, the phrase writer with its prompt and revision, and the permanent
test list.

Before you start:

1. Check the storage account's daily download cap. A rebuild downloads
   about 9.4 GB. The script prints the size and refuses unless you allow
   it with `--max-download-gb`. `--local <folder>` uses copies already on
   disk instead, when their checksums are right.
2. Use Python 3.13 on Linux x86-64 with an NVIDIA card. The packages come
   from PyPI and download.pytorch.org, not from the bucket.
3. Have the bucket's key ready as JSON on standard input.

```bash
python3.13 rebuild.py <snapshot> --work <folder> --max-download-gb 10 < key.json
```

| Stage | What it does | Time on a 12 GB card | Disk | Reads transcripts |
| --- | --- | --- | --- | --- |
| `fetch` | Fetches the files the chosen stages need | 3 min for 9.25 GB | 9.4 GB | Only for `tune`, `pack`, `score` |
| `env` | Installs the locked packages | 2 min | 7 GB | No |
| `train` | Stage 1: 1,000,000 books, 10 passes | 4 h 21 min | 0.4 GB | No |
| `tune` | Stage 2: the transcribed books | 2 min | 0.4 GB | Yes |
| `pack` | Makes the 8-bit form and scores it | 4 min, processor only | 0.3 GB | Yes |
| `score` | Judges the bar | Seconds | None | Yes |

A finished stage is skipped when the command is run again. `--stages`
picks stages, so the long `train` stage can run on one machine and the
stages that read transcripts on another: copy `models/base.pt` between the
work folders. `--ckpt` trains on a card with 8 GB, about four times slower
(an estimate; it has not been run to the end).

The teachers' vectors (6.9 GB) and the search phrases come from the
snapshot. `--regenerate teachers` and `--regenerate phrases` make them
again, which takes many hours and about 2.5 hours on a 12 GB card. Neither
path was part of the proof run, so treat both as untested.

A rebuild does not give the same bytes. Order, seeds and data are fixed,
but a graphics card's arithmetic is not. Expect differences of the size
seen between seeds, and make every vector again after a rebuild.
