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

## Cloud trial, for reference

Same genre (five-book query): Bekko 0.431, teacher-only student 0.493,
teacher Harrier 270m 0.520, Harrier 0.6b 0.490. Subject overlap as the only
goal collapsed the model (0.184): never train on raw subjects alone.
