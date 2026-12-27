# Rebuilding the model from the private bucket

`rebuild.py` fetches a snapshot, trains, packs and scores, and ends with exit code
0 (passes the bar), 1 (misses it), 2 (a stage failed) or 3 (stopped early, as asked).
Everything it uses is pinned in the snapshot's `rebuild/SPEC.json`: every file with
its SHA-256, both teachers and the base model with their revisions, the locked
packages (`requirements.lock`, with hashes), seeds, settings, the commit of these
scripts, the phrase writer with its prompt and revision, and the permanent test list.

## Before you start

1. **Check the account's daily download cap at Backblaze.** A rebuild downloads
   about 9.4 GB. The script prints the size and refuses unless you allow it with
   `--max-download-gb`. `--local <folder>` uses copies already on disk instead,
   when their checksums are right.
2. Python 3.13 on Linux x86-64 and an NVIDIA card. The packages come from PyPI and
   download.pytorch.org, not from the bucket.
3. The bucket's key as JSON, `{"id": …, "key": …}`, on standard input. It is never an
   argument, and it is not stored.

## Two machines, as we do it

On the 12 GB machine (no transcripts are fetched for these stages):

```bash
python3.13 rebuild.py <snapshot> --work w --stages fetch,env,train --max-download-gb 10 < key.json
```

Copy `w/embed/models/base.pt` to the same place in the work folder on Astraeus.
There:

```bash
python3.13 rebuild.py <snapshot> --work w --stages fetch,env,tune,pack,score --max-download-gb 1 < key.json
```

On Astraeus alone, leave `--stages` out and add `--ckpt`; training then takes about
four times as long.

## Stages

| Stage | What it does | 12 GB card (RTX 5070) | 8 GB card (RTX 4060) | Disk | Transcripts |
| --- | --- | --- | --- | --- | --- |
| fetch | files the chosen stages need | 3 min for 9.25 GB | seconds for tune, pack and score | 9.4 GB | only for tune, pack, score |
| env | the locked packages | 1.5 min | about 1.5 min | 6 GB | no |
| train | stage 1: 1,000,000 books, 10 passes | 4 h | about 15 h with `--ckpt` (estimate) | 0.4 GB | no |
| tune | stage 2: 436 of the owner's books | not allowed there | about 3 min | 0.4 GB | **yes: Astraeus only** |
| pack | 8-bit form and its scores | not allowed there | about 4 min, processor | 0.3 GB | **yes** |
| score | the bar | not allowed there | seconds, processor | – | **yes** |

A finished stage is skipped when the command is run again.

## What is reused, and how to make it anew

- **Teachers' vectors** (6.9 GB) come from the snapshot. `--regenerate teachers`
  makes them again: many hours on the 12 GB card.
- **Search phrases** come from the snapshot. `--regenerate phrases` writes them
  again with the pinned chat model: about 2.5 hours on the 12 GB card, and needs
  `llamacpp/` (llama.cpp b13723) and the model file in the work folder.
- **Generated descriptions** are not used by this checkpoint.

Neither `--regenerate` path is part of the proof run below, so treat both as
untested.

## What is not bit-for-bit the same

Order, seeds and data are fixed, but the card's arithmetic is not: attention and
the sums of gradients on a GPU may round differently from run to run, and other
cards, drivers or library builds differ more. Expect changes of the size seen
between seeds. The original's first stage also used the hub's optional faster
kernels; a rebuild turns them off, because their versions cannot be pinned here.

## Proof run

Not finished yet. See the end of this file when it is.
