# Embedding training trial (scratch, not for merge)

Working files for the thread "Train our own embedding model". Design:
the project's design doc. Nothing here ships; the folder is removed before
any pull request.

## Files

- `common.py`: text recipe for the tests, `score()` (same-genre test on
  `ol_books.json`: 765 Open Library books, 16 genres).
- `train.py`: student training (Bekko a8m, token table frozen). Goals:
  `--wt` teacher similarity, `--ws` subject overlap, `--wp` short and long
  form of one book, `--wa` stay near original Bekko. `--epochs 0` only scores.
- `teacher.py`: saves a teacher's vectors for a split.
- `prep.py`, `prep_dev.py`: build `train.json`, `dev.json` from works with
  descriptions, leaving out the test books' authors (`eval_exclude.json`).
- `dev.json`: 2,154 labelled tuning books; authors in neither training nor test.
- `works_ml.json`, `fetch_wiki.py wiki`: the four-language Wikipedia test
  (needs Wikipedia access; writes `wiki_ml.json`).
- `results.log`: the cloud trial (6,000 books, teacher Harrier 270m, CPU).

GPU phase (results in `RESULTS.md`, raw numbers in `results/`):

- `run.sh`: runs one step at low priority and waits while something else
  uses the GPU. `gpu.py`: loading, embedding and scoring on CUDA.
- `wiki_fill.py`: completes `wiki_ml.json` and adds authors. The file holds
  Wikipedia text, so it is not committed: run `fetch_wiki.py wiki`, then this.
- `bakeoff.py`, `bakeoff.sh`, `bakeoff-b.sh`, `combine.py`, `judge.py`,
  `judge.sh`: the teacher comparison and the judge trial.
- `export.py`: counts and training export from the catalog's record files.
- `encode.py`, `encode.sh`: teacher vectors, resumable.
- `train_gpu.py`: `train.py`'s loss on the GPU, over any set of teachers.
- `prune.py`: frees model files. `tables.py`: the tables of `RESULTS.md`.

## Cloud trial, for reference

Same genre (five-book query): Bekko 0.431, teacher-only student 0.493,
teacher Harrier 270m 0.520, Harrier 0.6b 0.490. Subject overlap as the only
goal collapsed the model (0.184): never train on raw subjects alone.
