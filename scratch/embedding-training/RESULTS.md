# GPU phase results

Everything ran on one RTX 5070 (12 GB). Scores are percentages. Raw numbers
are in `results/`; `tables.py` prints the tables.

## Tests

- **test, five-book** and **test, one book**: `common.score` on the 765
  Open Library books (`seed5_p10`, `knn_p10`). Never used to choose anything.
- **dev**: 2,154 tuning books, share of the 10 nearest with the same label,
  books by the same author left out. Used for every choice, with the
  Wikipedia test beside it for teachers.
- **en, es, fr, de**: Wikipedia introductions of up to 758 works in 15 genres,
  share of the 10 nearest in the same language with the same genre.
  **en→de, en→es**: English book, neighbours in the other language.
  **match en→es**: the nearest Spanish text is the same work.

The Wikipedia test was rebuilt for this phase: `wiki_fill.py` fills what
Wikipedia's rate limit lost and adds each work's authors, so books by one
author are left out, as in the other tests. Two Spanish introductions are
missing. Its numbers are therefore not comparable with the November test,
whose scoring code was not in this folder.

Stock Bekko and Harrier 270m reproduce the cloud trial's numbers (43.1 and
52.0 on the five-book test).

## Teacher bake-off

Instructions: *enjoy* "find books that a reader of it would also enjoy",
*genre* "find books of the same genre", *themes* "find books with similar
themes, tone and genre". The vectors are of `title\ndescription[:1600]`.

| Model | Weights | Instruction | test, five-book | test, one book | dev | en | es | fr | de | en→de | en→es | match en→es | Texts/s | Peak GiB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| bekko-embedding-v1-a8m | fp32 | none | 43.1 | 30.3 | 49.9 | 30.1 | 25.0 | 20.9 | 19.4 | 21.5 | 27.6 | 98.4 | 2120.9 | 1.0 |
| harrier-oss-v1-270m | fp32 | enjoy | 52.0 | 39.6 | 58.3 | 41.2 | 36.8 | 34.0 | 27.4 | 31.3 | 39.8 | 96.8 | 197.2 | 1.9 |
| harrier-oss-v1-270m | fp32 | genre | 54.7 | 41.5 | 59.5 | 44.9 | 41.1 | 38.6 | 32.5 | 34.9 | 42.5 | 95.6 | 198.6 | 1.9 |
| harrier-oss-v1-270m | fp32 | themes | 53.8 | 40.5 | 59.0 | 43.1 | 40.7 | 36.6 | 28.7 | 32.2 | 41.5 | 96.2 | 196.2 | 1.9 |
| harrier-oss-v1-0.6b | fp16 | enjoy | 49.0 | 39.1 | 60.4 | 46.5 | 47.1 | 40.7 | 33.3 | 36.3 | 48.6 | 93.9 | 115.8 | 2.0 |
| harrier-oss-v1-0.6b | fp16 | genre | 57.3 | 42.8 | 61.4 | 52.7 | 51.5 | 44.3 | 39.8 | 43.8 | 54.3 | 95.9 | 117.2 | 2.0 |
| harrier-oss-v1-0.6b | fp16 | themes | 56.7 | 41.4 | 60.7 | 52.5 | 51.0 | 44.1 | 39.5 | 43.9 | 53.6 | 96.3 | 115.9 | 2.0 |
| Qwen3-Embedding-0.6B | fp16 | enjoy | 50.8 | 40.5 | 57.4 | 45.6 | 39.5 | 39.5 | 28.8 | 32.9 | 41.9 | 90.0 | 115.7 | 2.0 |
| Qwen3-Embedding-0.6B | fp16 | genre | 52.0 | 40.4 | 58.1 | 51.4 | 43.6 | 42.1 | 32.4 | 37.4 | 46.6 | 85.0 | 117.1 | 2.0 |
| Qwen3-Embedding-0.6B | fp16 | themes | 52.9 | 40.4 | 58.7 | 50.1 | 44.1 | 42.1 | 34.6 | 37.0 | 46.9 | 83.6 | 115.9 | 2.0 |
| Qwen3-Embedding-4B | fp16 | enjoy | 60.0 | 45.7 | 65.5 | 53.4 | 53.0 | 47.5 | 39.5 | 42.6 | 54.5 | 90.5 | 26.1 | 8.7 |
| Qwen3-Embedding-4B | fp16 | genre | 59.8 | 45.0 | 67.1 | 56.0 | 55.2 | 49.6 | 40.8 | 45.8 | 56.0 | 85.9 | 26.3 | 8.7 |
| Qwen3-Embedding-4B | fp16 | themes | 56.9 | 42.4 | 65.8 | 55.3 | 54.3 | 49.3 | 40.8 | 45.0 | 55.6 | 89.5 | 26.0 | 8.7 |
| Qwen3-Embedding-8B | 4bit | enjoy | 58.0 | 44.9 | 65.1 | 49.3 | 50.0 | 45.9 | 35.1 | 40.0 | 51.2 | 93.4 | 17.8 | 6.0 |
| Qwen3-Embedding-8B | 4bit | genre | 58.8 | 46.3 | 66.2 | 54.5 | 55.2 | 49.2 | 38.8 | 44.2 | 56.1 | 90.7 | 18.0 | 6.0 |
| Qwen3-Embedding-8B | 4bit | themes | 56.7 | 43.2 | 64.6 | 51.2 | 52.8 | 47.6 | 38.1 | 42.7 | 53.6 | 92.9 | 17.8 | 6.0 |
| Linq-Embed-Mistral | 4bit | enjoy | 58.7 | 44.4 | 65.8 | 54.3 | 50.6 | 46.0 | 39.8 | 45.0 | 54.2 | 97.8 | 16.1 | 5.6 |
| Linq-Embed-Mistral | 4bit | genre | 63.1 | 48.0 | 67.0 | 59.0 | 54.4 | 49.4 | 44.3 | 48.6 | 57.7 | 97.5 | 16.2 | 5.6 |
| Linq-Embed-Mistral | 4bit | themes | 59.2 | 45.1 | 65.5 | 55.1 | 51.2 | 46.1 | 41.3 | 45.7 | 54.4 | 97.5 | 16.1 | 5.6 |
| KaLM-Embedding-Gemma3-12B-2511 | 4bit | enjoy | 58.0 | 47.6 | 65.5 | 48.6 | 48.4 | 44.9 | 35.9 | 40.3 | 49.3 | 97.2 | 11.6 | 8.2 |
| KaLM-Embedding-Gemma3-12B-2511 | 4bit | genre | 62.3 | 50.4 | 69.0 | 56.9 | 57.4 | 52.6 | 44.3 | 48.2 | 57.5 | 96.3 | 11.7 | 8.2 |
| KaLM-Embedding-Gemma3-12B-2511 | 4bit | themes | 57.6 | 46.3 | 65.0 | 50.6 | 49.9 | 45.5 | 38.1 | 42.3 | 51.4 | 98.0 | 11.6 | 8.2 |

Two models averaged (mean of their similarity matrices):

| Pair | test, five-book | test, one book | dev | en | es | fr | de | en→de | en→es | match en→es |
|---|---|---|---|---|---|---|---|---|---|---|
| q4-genre + h06-genre | 61.6 | 46.3 | 66.8 | 56.9 | 56.5 | 50.0 | 42.6 | 47.8 | 58.1 | 94.4 |
| q4-genre + q8-genre | 61.2 | 46.3 | 67.7 | 56.2 | 56.1 | 50.3 | 40.7 | 46.0 | 57.3 | 90.1 |
| q4-genre + h270-genre | 61.7 | 46.1 | 66.9 | 55.0 | 53.9 | 48.7 | 40.6 | 45.5 | 55.6 | 94.8 |
| q4-enjoy + q4-genre | 60.5 | 45.7 | 66.7 | 55.1 | 54.5 | 49.1 | 40.2 | 44.4 | 55.6 | 89.5 |
| q4-genre + linq-genre | 63.6 | 47.9 | 68.5 | 59.8 | 57.7 | 51.8 | 44.8 | 49.8 | 59.4 | 96.4 |
| h06-genre + linq-genre | 64.1 | 48.0 | 66.8 | 59.3 | 56.4 | 50.2 | 44.8 | 49.2 | 59.2 | 97.6 |

What this shows:

- **Best usable teacher: Qwen3-Embedding-4B with the genre instruction.**
  Chosen on dev and the Wikipedia test.
- **Partner: Harrier 0.6b, genre instruction.** The average gains on the
  Wikipedia test in every language and is level on dev, and Harrier costs a
  quarter of the time. Qwen3 8B as partner gains less outside dev and is
  slower than the 4B itself.
- *genre* is the best or level instruction on dev for every model but
  Qwen3 0.6B. The labels are genres, so the test favours it: it does not
  show that *genre* is better for taste.
- Qwen3 8B at 4-bit does not beat the 4B at fp16. It was not run at 8-bit, so
  size and rounding are not told apart.
- Linq-Embed-Mistral is level with the 4B on dev and better on most other
  tests, but its licence is CC BY-NC 4.0 (non-commercial). KaLM is the
  strongest single model on dev, on Gemma 3's own terms. Both are for
  information only and train nothing here.
- Harrier 270m ran at fp32: it is Gemma 3 based, and those models can
  overflow at fp16. Its speed is not comparable with the fp16 rows.

## Judge trial

300 dev books, each one's 30 nearest from Qwen3 4B (genre) re-ranked.
Precision at 10, same label. *Blend* adds the judge's and the teacher's
scores, each standardized per book.

| Judge | Weights | Before | After | Blend | All 30 | Best possible | Pairs/s | Peak GiB |
|---|---|---|---|---|---|---|---|---|
| Qwen3-Reranker-4B | fp16 | 68.9 | 68.6 | 69.1 | 63.7 | 90.3 | 16.05 | 8.1 |
| gemma-4-12B-it | 4bit | 68.9 | 68.3 | 69.6 | 63.7 | 90.3 | 5.23 | 8.2 |

- **Neither judge beats the teacher's own order.** Blending adds 0.2 and 0.7
  points, within what 300 books can show.
- At 5 pairs a second, 30 pairs for each of 1,000,000 books would take
  about 66 days. At 16 a second, about 22 days.
- The measure is genre labels. A judge could still be better on taste, which
  these labels cannot show. One prompt per judge was tried.

## Training data

From the catalog build's record files (Open Library 2026-11-30, Wikidata
2026-12-21, `wd-final`), read only. `export.py` joins them as
`tools/catalog/records.ts` does. Full counts: `results/counts.json`.

| Works | Count |
|---|---|
| All | 42,129,289 |
| With a description | 1,986,710 |
| With Wikidata facts | 255,431 |
| With Wikidata genres | 32,994 |
| In a Wikidata series | 15,226 |
| With a Wikipedia plot | 15,566 |
| With a plot and a description | 9,898 |
| With Wikidata genres and a description | 15,222 |

| Description length (characters) | Works |
|---|---|
| 1 to 49 | 228,392 |
| 50 to 149 | 538,876 |
| 150 to 199 | 143,550 |
| 200 to 499 | 391,485 |
| 500 to 999 | 393,570 |
| 1,000 to 1,599 | 210,868 |
| 1,600 to 3,999 | 77,324 |
| 4,000 and more | 2,645 |

Usable for training: **1,657,918**. Left out of the works with a description:
228,392 under 50 characters or untitled, 52,450 with no author, 42,592 by an
author of the test or dev books (or one of those works or titles), and 5,358
by an author of the Wikipedia test (added here, so that test is clean too).

Language, from the works' editions, known for 1,604,479 of the usable works:
English 1,128,639, French 69,748, Indonesian 47,768, Spanish 37,544, Chinese
32,313, German 27,611, Dutch 26,715, Arabic 23,796, Thai 23,226, Hindi 19,128.

Split by author: 1,628,427 training, 29,491 validation (1.8%). Works that
share an author, directly or through others, stay on one side; the largest
such group (191,038 works) is kept in training. Training rows with Wikidata
genres: 10,613; with a series: 4,189; with a plot: 6,444.

Not counted: series stated only on Open Library editions, and editions'
own descriptions (2,096,770).

## Training settings

Student: Bekko a8m with its token table frozen. Chosen on dev and the
validation split only. First 3 epochs on 100,000 books, Harrier 0.6b teacher:

| Batch | Rate | dev | dev, 128 numbers | validation KL |
|---|---|---|---|---|
| 256 | 0.0001 | 58.4 | 57.5 | 0.3997 |
| 256 | 0.0003 | 59.1 | 58.4 | 0.3564 |
| 256 | 0.001 | 59.6 | 59.1 | 0.3273 |
| 1024 | 0.001 | 59.1 | 58.4 | 0.3540 |
| 1024 | 0.002 | 59.1 | 58.9 | 0.3370 |
| 256 | 0.002 | 59.7 | 59.5 | 0.3250 |
| 512 | 0.0003 | 58.8 | 58.0 | 0.3737 |
| 512 | 0.001 | 59.4 | 58.9 | 0.3356 |
| 512 | 0.002 | 59.5 | 59.1 | 0.3255 |
| 1024 | 0.004 | 59.1 | 59.2 | 0.3292 |

Then the number of epochs, batch 256, 100,000 books, Qwen3 4B teacher:

| Epochs | Rate | dev | dev, 128 numbers | validation KL |
|---|---|---|---|---|
| 3 | 0.002 | 63.0 | 62.6 | 0.7376 |
| 3 | 0.003 | 62.7 | 62.6 | 0.7602 |
| 10 | 0.001 | 63.7 | 63.3 | 0.6800 |
| 10 | 0.002 | 63.4 | 63.3 | 0.6799 |

Chosen: batch 256, rate 1e-3, 10 epochs. The validation losses of different
teachers cannot be compared.

## Runs up to 300,000 books

All values are percentages. Each run is scored once, after its last epoch.

| Run | Books | Epoch | Batch | LR | val KL | dev | dev 128 | test, five-book | same, 128 | test, one book | listing | title de | title es | title fr | en | es | fr | de | en→de | en→es | match en→es |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| stock |  |  | 256 | 0.0001 |  | 49.9 | 46.7 | 43.1 | 39.2 | 30.3 | 89.1 | 77.6 | 82.6 | 78.5 | 30.2 | 25.0 | 20.8 | 19.5 | 21.6 | 27.5 | 98.4 |
| final-q4-100k | 100000 | 10 | 256 | 0.001 | 0.6822 | 63.6 | 63.2 | 56.1 | 55.0 | 41.8 | 95.6 | 66.5 | 70.0 | 67.2 | 52.3 | 41.9 | 43.1 | 32.7 | 39.2 | 47.3 | 89.0 |
| final-q4-300k | 300000 | 10 | 256 | 0.001 | 0.5755 | 64.8 | 64.5 | 56.8 | 56.1 | 42.4 | 93.9 | 64.6 | 71.4 | 67.4 | 54.6 | 44.7 | 43.0 | 34.8 | 40.9 | 50.3 | 90.1 |
| final-q4-300k-seed1 | 300000 | 10 | 256 | 0.001 | 0.5783 | 64.6 | 64.7 | 58.4 | 57.4 | 43.7 | 94.5 | 66.2 | 70.5 | 67.9 | 53.6 | 44.3 | 43.4 | 34.0 | 41.6 | 50.2 | 86.9 |
| final-h270-300k | 300000 | 10 | 256 | 0.001 | 0.2574 | 58.7 | 58.9 | 53.5 | 53.8 | 40.0 | 96.1 | 71.0 | 73.9 | 71.0 | 45.5 | 37.4 | 37.2 | 27.3 | 33.7 | 41.3 | 93.5 |
| final-h06-300k | 300000 | 10 | 256 | 0.001 | 0.2512 | 60.0 | 60.1 | 55.3 | 56.0 | 41.0 | 96.7 | 68.9 | 73.0 | 69.9 | 51.3 | 42.8 | 40.7 | 31.9 | 39.2 | 47.3 | 92.1 |
| final-q4h06-300k | 300000 | 10 | 256 | 0.001 | 0.3232 | 63.9 | 64.1 | 57.0 | 56.9 | 42.7 | 95.8 | 69.5 | 74.2 | 69.9 | 53.8 | 45.2 | 43.8 | 33.4 | 41.2 | 50.7 | 91.5 |

- Every trained model beats stock Bekko at same-genre search by 10 to 15
  points on the test books, and roughly doubles it on the Wikipedia test,
  also across languages.
- Qwen3 4B is the best single teacher. The two seeds differ by 1.6 points
  (56.8 and 58.4), so Qwen3 4B and the average of Qwen3 4B with Harrier 0.6b
  (57.0) are equal within that spread, and so are 100,000 and 300,000 books.
- **What got worse:** finding the same book by its title in another language
  (77.6 to 82.6 for stock, 64.6 to 74.2 for the Qwen3 4B and paired runs), and
  matching a book's English and Spanish introductions (98.4 to 86.9 and 91.5).
  The paired teacher loses least of the Qwen3 4B runs. See the next section
  for the remedies.
- Vectors cut to 128 numbers lose at most 1.1 points after training; stock
  loses 3.9.
- Books and training steps grow together here, so "more books" also means
  "more steps".
- A goal on books that share a Wikidata genre (`--wg`, 1,758 of the 300,000
  books have one) does not help: five-book 56.4 at weight 0.05 and 55.9 at 0.2,
  against 56.8 and 58.4 for two seeds without it.

## Keeping other languages

Training on mostly English books costs the student cross-language matching.
Three remedies were tried on 100,000 books with both teachers (`screen.sh`):

- **anchor**: stay close to stock Bekko on general text in many languages;
- **pairs**: the same work's title or description in two languages, from the
  catalog, pulled together (`pairs.py`; test works left out);
- **balance**: at most about half of each batch in English.

| Run | same-genre, five-book | one book | titles en→de, es, fr | Wikipedia en, es, fr, de | en→de, en→es | same work en→es |
| --- | --- | --- | --- | --- | --- | --- |
| stock Bekko | 43.1 | 30.3 | 77.6, 82.6, 78.5 | 30.2, 25.0, 20.8, 19.5 | 21.6, 27.5 | 98.4 |
| no remedy | 55.4 | 42.0 | 68.9, 72.9, 70.8 | 53.8, 43.1, 43.3, 33.1 | 39.8, 48.8 | 91.5 |
| anchor 1 | 57.6 | 42.6 | 70.7, 77.0, 71.3 | 52.2, 42.9, 43.3, 32.7 | 40.2, 49.1 | 92.3 |
| anchor 3 | 57.4 | 42.5 | 72.8, 77.0, 72.2 | 52.4, 43.4, 43.3, 33.1 | 40.2, 48.8 | 93.0 |
| anchor 10 | 56.5 | 42.3 | 72.8, 77.9, 74.4 | 52.7, 43.5, 42.4, 33.7 | 40.5, 49.0 | 93.5 |
| pairs 0.3 | 56.2 | 42.4 | 76.7, 82.6, 77.4 | 53.2, 41.9, 42.4, 32.1 | 40.8, 48.0 | 92.5 |
| pairs 1 | 56.5 | 42.3 | 77.0, 84.3, 77.1 | 53.0, 41.7, 42.9, 32.7 | 41.0, 48.1 | 92.7 |
| balance | 56.7 | 42.6 | 71.3, 73.3, 70.8 | 52.7, 41.7, 41.6, 32.0 | 38.8, 48.3 | 92.1 |
| 300,000 books, no remedy | 57.0 | 42.7 | 69.5, 74.2, 69.9 | 53.8, 45.2, 43.8, 33.4 | 41.2, 50.7 | 91.5 |
| 300,000 books, pairs 1, anchor 3 | 57.8 | 43.4 | 77.3, 83.5, 77.6 | 54.2, 45.3, 43.5, 35.9 | 42.6, 50.2 | 95.2 |
| 300,000 books, pairs 1 | 56.8 | 42.6 | 75.5, 83.4, 76.0 | 54.0, 43.6, 44.8, 34.6 | 41.8, 49.2 | 93.8 |

Two seeds of one setting differed by 1.6 points on the five-book test, so
the genre differences between remedies are noise. Pairs bring titles back to
about 2.5 points of stock Bekko or better for no measurable loss of genre.
Pairs 1 with anchor 3 is the best setting: on 300,000 books titles are within
about one point of stock, and matching the introduction of the same work across
languages is 3.2 points under it, which misses the target of 2.

**More pairs.** Wikidata's 4,580 translation links gave 1,915 new pairs after
dropping test and dev works and near-identical wording (`pairs_p629.py`). Two
seeds each on 100,000 books, pairs 1 and anchor 3, without / with them: titles
en→de 77.6, 78.5 / 78.0, 77.6; en→es 85.0, 84.6 / 84.4, 84.6; en→fr 78.5, 79.2
/ 79.4, 79.4; same work en→es 93.9, 93.8 / 94.2, 95.0; five-book 56.5, 56.7 /
57.0, 56.4. No clear difference, so the last runs leave them out.

## Full text, on Project Gutenberg books

2,084 books with a description, a Gutenberg text and a shelf category. A hit
shares a category (Gutenberg's own, broad ones left out); books by the same
author never count. Eight passages of about 500 characters. Ranges are 95%
bootstrap ranges over books.

| | Precision at 10 | Against description only |
|---|---|---|
| Teacher reads the description | 68.5 | |
| Teacher reads description and passages | 72.7 | +4.2 (3.4 to 5.0) |
| Teacher reads passages only | 69.2 | +0.7 (-0.4 to 1.8) |
| Student before this training | 56.1 | |
| Student, teacher reads the description | 55.7 | |
| Student, teacher reads description and passages | 57.0 | +1.3 (0.8 to 1.8) |
| Student, teacher reads passages only | 55.0 | -0.7 (-1.4 to -0.1) |

The student always reads the description only, and is scored on authors it did
not train on (five folds, three seeds, about 1,670 books each). The teacher and
student rows search different numbers of books, so compare within each group.
So full text helps when it is added to the description, and a small part of
that reaches the student. A pair of a passage and the
description as a further goal changes nothing (0.0, -0.3 to 0.3). These are mostly old public-domain novels.

## Data sources allowed for training

Decided 2026-12-25:

- Publisher descriptions, and transcripts of owned audiobooks: yes.
- Data contributed to the global catalog: yes, under terms of use that say
  so. None exists yet, so no run here uses any. Patrons' taste and ratings
  stay opt-in per patron, and the prompt names training.
- Wikipedia plots: no, because of their share-alike licence.
- Pirated sources: never.

The runs here train on Open Library titles and descriptions only. No plots,
transcripts or contributed data are in them.

## Transcript pilot

Approved by the owner on 25 December: 16 two-minute windows of every audiobook
in their library (546 books, all English, all with a description), with Whisper
large-v3-turbo. The text stays on the machine that makes it. If the tests show
that it helps the model, it joins the training corpus in the owner's dedicated
private bucket (owner's decision, 25 December); it is never distributed.

- 545 of 546 books done; one file is cut off and cannot be sampled. 8,709
  windows, at 139 books an hour on an RTX 4060 with the exact-bytes reader.
- 20.6 GB read in all, early tests included; about 30 MB and 18 downloads a
  book.
- Whisper got the title, authors, series and narrators as a hint. Windows with
  few words, hint text or long repeats were transcribed again without hints
  (68 of 8,709): 27 got better text, 41 stayed. One of 11 dropped windows came
  back.

## The owner's library as a test

545 books, 419 with a fine tag (a tag on at most 15% of the books), 390 in a
series with another book. Genre: the share of the 10 nearest books by other
authors that share a fine tag (chance 7.4). Series: how often the nearest book
is of the same series. Own book: how often a description's nearest content
vector (the mean of the book's passage vectors) is its own book. Brackets are
95% intervals over books.

| Model, 300,000 books | genre | series, nearest | own book |
| --- | --- | --- | --- |
| stock Bekko | 28.4 (26.2 to 30.7) | 95.4 (93.1 to 97.2) | 49.2 |
| Harrier 270m student | 34.4 | 79.7 | 23.1 |
| Harrier 0.6b student | 35.4 | 82.1 | 33.2 |
| Qwen3 4B student | 37.2 | 79.5 | 16.0 |
| both teachers | 36.8 | 80.3 | 23.3 |
| both teachers, pairs 1 | 36.4 | 82.8 | 26.8 |
| both teachers, pairs 1, anchor 3 | 37.3 (34.6 to 40.1) | 84.4 (80.8 to 87.7) | 27.0 (23.5 to 30.8) |
| Harrier 0.6b, the teacher | 37.3 | 95.9 | 51.6 |
| Qwen3 4B, the teacher | 39.1 (36.4 to 41.9) | 89.5 | |

Every student gains 6 to 9 points of genre over stock (intervals clear of
zero) and loses 13 to 16 points of series and half or more of its ability to
match a description to its own text. The teachers do not have that loss, so it
comes from the training. The likely cause: a random batch almost never holds two
books of one series, so nothing teaches the student to keep them together. Two
remedies on 100,000 books (`screen2.sh`), scored on 1,037 books of 327 Wikidata
series that no run trained on (nearest book of the same series):

| Run | series | dev genre |
| --- | --- | --- |
| stock Bekko | 79.8 | 49.9 |
| pairs 1 | 60.4 | 63.0 |
| and half of each batch in groups of four books by one author | 65.1 | 62.0 |
| and an anchor (1) to stock Bekko on the book texts | 72.5 | 62.9 |
| and both | 74.4 | 61.8 |

The anchor on the book texts at three weights, with pairs 1 and anchor 3 on
general text, 100,000 books (`screen3.sh`). The library columns are as above:

| Weight | series | test, five-book | titles en→de, es, fr | same work en→es | Wikipedia genre, en | library genre | library series | own book |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| stock Bekko | 79.8 | 43.1 | 77.6, 82.6, 78.5 | 98.4 | 30.2 | 28.4 | 95.4 | 49.2 |
| 1 | 73.3 | 56.5 | 78.5, 84.9, 79.2 | 97.4 | 51.3 | 35.8 (33.2 to 38.5) | 93.1 (90.5 to 95.6) | 38.2 |
| 3 | 77.8 | 55.5 | 78.8, 84.9, 79.9 | 98.3 | 49.1 | 34.3 (31.7 to 36.9) | 96.2 (94.1 to 98.2) | 42.0 |
| 10 | 80.2 | 53.3 | 78.8, 84.7, 80.1 | 98.4 | 43.7 | 32.5 (29.9 to 35.1) | 95.9 (93.8 to 97.7) | 46.1 |

**Weight 1 is chosen** for the last runs. Both cross-language measures are then
within one point of stock or above it, with no loss on the five-book test and
about two points lost on the Wikipedia genre test.

Teachers with and without eight passages of 500 characters:

| Teacher | description | description and passages | passages only |
| --- | --- | --- | --- |
| Harrier 0.6b, genre | 37.3 | 36.8 (-1.6 to +0.8) | 30.2 |
| Qwen3 4B, genre | 39.1 | 36.9 (-3.6 to -0.8) | 33.2 |
| both, genre | 40.1 | 37.9 (-3.6 to -0.9) | 34.2 |
| both, series | 95.6 | 97.4 | 85.6 |

Passages do not help genre here; for Qwen3 4B they cost a little.

Trained further on the library (`lib_cv.py`): five folds with whole authors
held out, five seeds, from the 300,000-book model with pairs 1 and anchor 3.
The student reads only descriptions.

| Teacher reads | genre | series, nearest |
| --- | --- | --- |
| before training on | 37.3 | 84.4 |
| description | 37.0 | 91.0 |
| description and passages | 36.6 | 93.3 |
| difference made by passages | -0.4 (-1.4 to +0.6) | +2.4 (0.7 to 4.2) |

No genre gain is measurable at this library's size; the series gain is small
but clear of zero. The Gutenberg books showed +1.3 for genre (0.8 to 1.8) with
four times as many books, an effect this library may be too small to show.

## 1,000,000 books

The chosen settings, both teachers, 10 passes, 2 hours 29 minutes on the RTX
5070 (`final-q4h06-best-1m`), next to the same on 300,000 books:

| Measure | 300,000 | 1,000,000 |
| --- | --- | --- |
| dev genre | 63.6 | 63.9 |
| test, five-book | 56.6 | 57.5 |
| test, one book | 42.6 | 42.8 |
| titles en→de, es, fr | 77.6, 84.0, 79.0 | 76.4, 84.0, 77.6 |
| same work en→es | 97.6 | 97.9 |
| Wikipedia genre en, es, fr, de | 52.5, 44.2, 41.1, 34.0 | 52.9, 45.1, 43.0, 34.5 |
| series, Wikidata | 74.5 | 75.4 |
| library genre | 37.4 (34.8 to 40.0) | 37.4 (34.8 to 40.0) |
| library series | 93.6 (91.0 to 95.9) | 93.6 (91.3 to 95.9) |
| own book | 39.1 (35.0 to 43.3) | 37.8 (33.9 to 42.0) |

No difference is larger than the spread between seeds. More books, with more
steps, no longer improve this student; what it is taught does.

### With second descriptions

`final-q4h06-second-1m`: the same with `--ws 1`. 3 hours 28 minutes. Intervals
are 95%, over books or pairs drawn again (`ci.py`).

| Measure | stock Bekko | without | with | with minus stock | with minus without |
| --- | --- | --- | --- | --- | --- |
| test, five-book | 43.2 (41.6 to 44.8) | 57.4 (55.6 to 59.3) | 57.7 (55.9 to 59.5) | 14.5 (13.1 to 16.0) | 0.3 (-0.2 to 0.8) |
| series, Wikidata | 79.7 (77.1 to 82.1) | 75.2 (72.5 to 77.7) | 79.5 (76.9 to 81.9) | -0.2 (-2.3 to 1.9) | 4.2 (2.6 to 6.0) |
| other description | 78.9 (77.1 to 80.8) | 78.1 (76.3 to 80.0) | 80.0 (78.1 to 81.8) | 1.1 (-0.3 to 2.5) | 1.9 (0.6 to 3.2) |
| description, other language | 63.5 (58.7 to 68.1) | 60.9 (56.0 to 65.7) | 68.1 (63.3 to 72.7) | 4.6 (1.6 to 7.8) | 7.2 (4.0 to 10.7) |
| dev genre | 49.9 (48.6 to 51.2) | 63.9 (62.6 to 65.3) | 64.0 (62.6 to 65.4) | 14.1 (13.2 to 15.0) | 0.1 (-0.2 to 0.4) |
| test, one book | 30.4 (28.6 to 32.2) | 42.8 (40.7 to 45.1) | 42.9 (40.6 to 45.2) | 12.5 (11.1 to 13.9) | 0.0 (-0.6 to 0.7) |
| listing finds book | 89.2 (86.8 to 91.2) | 95.9 (94.5 to 97.3) | 95.9 (94.4 to 97.3) | 6.8 (4.7 to 8.9) | 0.0 (-0.9 to 0.9) |
| title en-de | 77.6 (73.1 to 82.2) | 76.4 (71.9 to 81.3) | 76.7 (71.9 to 81.0) | -0.9 (-3.6 to 1.8) | 0.3 (-1.5 to 2.1) |
| title en-es | 82.6 (79.7 to 85.5) | 84.1 (81.2 to 86.8) | 81.9 (78.9 to 84.7) | -0.7 (-2.5 to 1.0) | -2.2 (-3.7 to -0.9) |
| title en-fr | 78.5 (74.7 to 82.1) | 77.6 (73.8 to 81.2) | 78.1 (74.0 to 81.9) | -0.5 (-2.9 to 1.8) | 0.5 (-1.6 to 2.5) |
| Wikipedia genre en | 30.1 (28.4 to 31.9) | 52.9 (50.6 to 55.4) | 51.9 (49.6 to 54.4) | 21.8 (20.1 to 23.5) | -1.0 (-1.7 to -0.3) |
| Wikipedia genre es | 25.0 (23.5 to 26.6) | 45.2 (42.8 to 47.6) | 44.9 (42.7 to 47.3) | 19.9 (18.1 to 21.6) | -0.3 (-1.0 to 0.5) |
| Wikipedia genre fr | 20.9 (19.1 to 22.7) | 43.0 (39.9 to 46.1) | 42.8 (39.8 to 45.8) | 21.9 (19.5 to 24.1) | -0.2 (-1.1 to 0.7) |
| Wikipedia genre de | 19.4 (17.6 to 21.3) | 34.7 (31.8 to 37.7) | 33.7 (30.9 to 36.7) | 14.3 (12.1 to 16.7) | -0.9 (-1.9 to 0.1) |
| Wikipedia genre en-de | 21.5 (20.2 to 22.9) | 40.6 (38.5 to 42.8) | 40.0 (38.0 to 42.2) | 18.5 (16.9 to 20.1) | -0.6 (-1.4 to 0.2) |
| Wikipedia genre en-es | 27.6 (26.0 to 29.2) | 49.5 (47.1 to 51.9) | 49.7 (47.2 to 52.1) | 22.1 (20.4 to 23.8) | 0.2 (-0.5 to 0.9) |
| same work en-es | 98.4 (97.5 to 99.2) | 97.8 (96.6 to 98.8) | 97.5 (96.4 to 98.5) | -0.9 (-1.7 to -0.3) | -0.3 (-1.1 to 0.5) |
| library genre | 28.4 (26.2 to 30.7) | 37.4 (34.8 to 40.0) | 36.6 (33.9 to 39.2) | 8.1 (6.6 to 9.7) | |
| library series | 95.4 (93.1 to 97.2) | 93.6 (91.3 to 95.9) | 94.6 (92.3 to 96.7) | | |
| own book | 49.2 (45.1 to 53.2) | 37.8 (33.9 to 42.0) | 43.1 (38.9 to 47.3) | -6.1 (-9.7 to -2.6) | 5.3 (2.2 to 8.4) |
| own book, first five | 72.3 (68.6 to 76.1) | 62.0 (57.8 to 65.9) | 67.5 (63.5 to 71.4) | | |

The goal keeps most of its gain at this size, but less than on 100,000 books,
where own book was 46.6. 300,000 books at weights 1 and 3 come next
(`night3.sh`).

### The bar for replacing stock Bekko

Set by fritz-fritz on 2026-12-26: at least 55% same-genre on the test books
(five-book); no more than 2 points below stock on series, on every
cross-language measure and on "a description finds its own book"; and an 8-bit
pack that passes the shipped check. `final-q4h06-second-1m` misses only on own
book. Finding the right book is a main goal from here on, well above stock.

### Where the corpus and the weights are

The private bucket `bookclerk-training`, sent and verified on 2026-12-26 (97
files, 11 GB, sizes and SHA-256 records, one file downloaded and compared):
`snapshots/2026-12-26-ol20261130-wd20261221/` and `models/` with
`final-q4h06-best-300k`, `final-q4h06-best-1m` and `final-q4h06-second-1m`. No
transcripts. The working copy stays on the training machine until the trials
end and fritz-fritz confirms.

### The 8-bit form of that model

On the shipped pack's 64 check texts, one text at a time as the plugin runs
(`check64.py`): stock's least cosine is 0.9922, as published. This model, with
the same one layer left in full precision, gets 0.9880 on one text (a line of
an ISBN, an ASIN and a web address), below the build's limit of 0.99. Leaving
`/layers.1/mlp/Wo/MatMul` in full precision as well gives 0.9924, for 1.3 MB
more (`keep.py`). That layer was picked on the same 64 texts.

| One text at a time (`agree.py`) | stock | 300,000 | second, one layer | second, two layers |
| --- | --- | --- | --- | --- |
| 545 library descriptions, mean, least | 0.9979, 0.9964 | 0.9985, 0.9969 | 0.9986, 0.9974 | 0.9987, 0.9975 |
| 363 transcript passages, mean, least | 0.9976, 0.9954 | 0.9968, 0.9922 | 0.9907, 0.9703 | 0.9922, 0.9694 |

Transcript passages move more than before. The scores hold, measured with one
layer left: five-book 57.6 against 58.0, library genre 36.5 against 36.7, own
book 42.6 against 42.4, same work en→es 97.0 against 97.4.

## Subject tags

A book against up to three of its cleaned Open Library subjects (`--wt2`,
`subject_tags.py`: 6,157 tags, three quarters of the books), 100,000 books:

| Weight | test, five-book | dev | library genre | library series | own book | against none |
| --- | --- | --- | --- | --- | --- | --- |
| none | 56.5 | 62.6 | 35.8 | 93.1 | 38.2 | |
| 0.1 | 56.4 | 62.7 | 35.4 | 93.3 | 36.7 | -1.5 (-3.5 to 0.6) |
| 0.3 | 56.6 | 62.9 | 35.4 | 93.6 | 36.1 | -2.0 (-4.2 to 0.0) |

No gain, so the tags are left out.

## A description finds its own book's text

A further goal on 100,000 books, with the chosen settings: a book's description
against the mean of three of its own Gutenberg passages, other books of the
batch as wrong answers, never two by one author (`--wo`). 2,372 books, scored on
the owner's library, which shares no book or author with them.

| Weight | own book | against none | library genre | library series | test, five-book | Wikipedia genre, en | same work en→es |
| --- | --- | --- | --- | --- | --- | --- | --- |
| none | 38.2 (34.3 to 42.2) | | 35.8 | 93.1 | 56.5 | 51.3 | 97.4 |
| 0.3 | 42.8 (38.5 to 47.0) | +4.6 (1.3 to 8.1) | 35.3 | 93.1 | 54.4 | 49.1 | 96.3 |
| 1 | 40.2 (36.0 to 44.4) | +2.0 (-1.3 to 5.5) | 34.3 | 91.8 | 53.2 | 47.8 | 95.8 |
| 1, second run | 40.7 (36.5 to 45.0) | +2.6 (-0.9 to 5.9) | 34.1 | 93.3 | 53.3 | 48.4 | 95.2 |
| 1, and passages with each other | 40.0 (36.0 to 44.2) | +1.8 (-1.3 to 5.1) | 33.7 | 93.1 | 52.4 | 45.1 | 95.9 |
| 3 | 39.6 (35.4 to 43.7) | +1.5 (-2.0 to 5.0) | 33.5 | 92.3 | 52.2 | 46.4 | 96.4 |
| stock Bekko | 49.2 (45.1 to 53.2) | +11.0 (7.3 to 14.7) | 28.4 | 95.4 | 43.1 | 30.2 | 98.4 |

Only the lowest weight helps the modern library clearly, by about 5 of the 11
points to stock, and it costs about 2 points of genre. More weight fits the old
books more closely and transfers less. The second run at weight 1 and the one with passages were meant
to use the books LibriVox has a summary of as well (`fetch_lv.py`,
`fetch_own.py`), but the file they read was empty; `own4.sh` runs that again
with 7,100 books at weights 0.3 and 0.1. At 0.3: own book 45.3 (41.1 to 49.2),
library genre 34.5, library series 93.1, five-book 53.0, Wikipedia genre en
46.0, same work en→es 94.4. More books help the goal more and cost more genre. At 0.1: own
book 43.9 (39.6 to 48.1), +5.7 (2.4 to 9.2), library genre 35.3, library series
94.4, five-book 54.6, Wikipedia genre en 47.4, same work en→es 95.9.
Second descriptions gain as much and cost less, so own text is left out.

## Second descriptions

The catalog has 2,096,770 descriptions of single editions, for 1,675,761
works (`second_desc.py`). Most repeat the work's own text. Pairs that share at
most 15% of their four-word runs: 67,824, from about 40,000 works, some in two
languages; 3,216 are held out by author. 139,693 works without a description of
their own gain one this way, 79,352 of them of 200 characters or more: 8% on
top of the 1,657,918 usable works. Many of those are reports and theses.

As a goal on 100,000 books with the chosen settings, one description against
the other (`--ws`), half of the time without the title:

| Weight | own book | against none | library genre | library series | test, five-book | series, Wikidata | other description found | same work en→es |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| none | 38.2 (34.1 to 42.2) | | 35.8 (33.2 to 38.6) | 93.1 (90.5 to 95.4) | 56.5 | 73.3 | 78.8 | 97.4 |
| 0.3 | 44.6 (40.2 to 48.6) | +6.4 (3.7 to 9.4) | 34.8 (32.2 to 37.5) | 94.6 (92.3 to 96.7) | 55.7 | 75.3 | 80.4 | 97.5 |
| 1 | 46.6 (42.4 to 50.6) | +8.4 (5.1 to 11.6) | 35.1 (32.5 to 37.7) | 94.1 (91.5 to 96.4) | 55.3 | 77.2 | 80.6 | 97.2 |
| stock Bekko | 49.2 (45.1 to 53.2) | +11.0 (7.3 to 14.7) | 28.4 (26.2 to 30.7) | 95.4 (93.1 to 97.2) | 43.1 | 79.8 | 78.9 | 98.4 |

This does more for "a description finds its own book" than Gutenberg's text
does, and costs less: about a point of genre, within the spread of two seeds.
Within the first five answers it equals stock (73.0 and 72.3). **Weight 1 goes
into the second 1,000,000-book run** (`night2.sh`), which was to be Qwen3 4B
alone; the two teacher choices were equal at 300,000 books.

## The chosen settings on 300,000 books, and the shipped 8-bit form

Both teachers, pairs 1, anchor 3 on general text, anchor 1 on the book texts,
without the books of the library's authors (`final-q4h06-best-300k`).
`pack8.py` puts the trained weights into the published graph and rounds it as
`scripts/model_packs.py` does; both forms were scored through ONNX Runtime.

| Measure | stock | stock, 8-bit | trained | trained, 8-bit |
| --- | --- | --- | --- | --- |
| dev genre | 49.9 | 50.0 | 63.5 | 63.5 |
| test, five-book | 43.1 | 43.2 | 56.6 | 56.4 |
| test, one book | 30.3 | 30.2 | 42.5 | 42.3 |
| titles en→de, es, fr | 77.6, 82.6, 78.5 | 77.6, 82.3, 78.7 | 77.3, 83.8, 79.2 | 77.6, 83.8, 79.0 |
| same work en→es | 98.4 | 98.4 | 97.6 | 97.8 |
| Wikipedia genre en, es, fr, de | 30.2, 25.2, 20.7, 19.5 | 30.0, 25.0, 20.7, 19.6 | 52.6, 44.3, 41.3, 34.3 | 52.6, 43.8, 41.1, 33.8 |
| series, Wikidata | 79.7 | 79.2 | 74.0 | 73.4 |
| library genre | 28.4 (26.1 to 30.7) | 28.0 (25.8 to 30.3) | 37.4 (34.8 to 40.2) | 37.1 (34.5 to 39.8) |
| library series | 95.6 (93.6 to 97.4) | 95.1 (92.8 to 97.2) | 93.1 (90.5 to 95.6) | 92.8 (90.0 to 95.4) |
| own book | 49.0 (44.9 to 53.0) | 48.3 (44.0 to 52.3) | 38.9 (35.0 to 42.9) | 38.5 (34.7 to 42.8) |

Rounding moves no measure by more than 0.7 points, so training that accounts
for it is not needed. Cosine between the two forms, over 1,634 library texts:
mean 0.9961 and lowest 0.9884 for the trained model, 0.9967 and 0.9931 for
stock. The pack's bar of 0.992 is measured on its own check texts, so the final
model has to pass there; if it does not, one more layer stays in full precision.

## Finding the right book

**A larger test** (`held.py`, `own_big.py`): a quarter of the Gutenberg authors,
by name, 3,323 books, 2,298 of them with a real description. No own-text goal
uses their books.

**Generated blurbs** (`llm.py blurbs`): a store-style description of 80 to 150
words and one sentence for each Gutenberg book, written by Gemma 4 12B (Apache
2.0, Google's 4-bit file) on llama.cpp from every other sampled passage.
Training and tests pair a blurb only with the passages it was not written from.
About 3,300 an hour on the RTX 5070, six at a time; 5% are dropped, mostly for
holding the title.

**Closer to stock, with second descriptions** (100,000 books, `gap.sh`):
`g-ws1-self3` is `--ws 1` with the anchor to stock on the book texts at 3 in
place of 1. The first model to clear the bar, by little on genre and in one run:

| Measure | stock | `--ws 1 --wself 1` | `--ws 1 --wself 3` | against stock |
| --- | --- | --- | --- | --- |
| test, five-book | 43.2 | 55.3 | 55.5 (53.5 to 57.1) | +12.1 (10.8 to 13.4) |
| series, Wikidata | 79.7 | 77.2 | 79.8 (77.0 to 81.9) | -0.1 (-1.9 to 1.6) |
| titles en→de, es, fr | 77.6, 82.6, 78.5 | 77.6, 84.7, 78.5 | 78.5, 84.6, 79.0 | +0.9, +1.9, +0.5 |
| same work en→es | 98.4 | 97.2 | 97.6 (96.3 to 98.5) | -0.9 (-1.9 to 0.0) |
| description, other language | 63.5 | 64.6 | 64.9 (60.1 to 69.4) | +1.3 (-1.3 to 4.3) |
| Wikipedia genre en | 30.1 | 49.8 | 48.6 (46.3 to 51.0) | +18.5 (17.0 to 20.0) |
| library genre | 28.4 | 35.1 | 33.6 (30.9 to 36.4) | |
| library series | 95.4 | 94.1 | 95.4 (93.3 to 97.4) | |
| own book | 49.2 | 46.6 | 48.8 (44.6 to 53.0) | |
| own book, first five | 72.3 | 73.0 | 74.1 (70.5 to 77.8) | |
| 8-bit, least cosine of the 64 texts | 0.9922 | | 0.9935 | one layer left in full precision |

**First run with blurbs** (`b-ws1-wo03`: `--ws 1 --wself 1 --wo 0.3`, 3,119
blurbs written, about 2,150 of them for training; the writer stopped there on a
text longer than its slot, since fixed). 95% intervals over authors:

| Own book found first | old books, real description | old books, blurb | old books, one sentence | library |
| --- | --- | --- | --- | --- |
| stock Bekko | 41.9 (39.3 to 44.7) | 22.2 (19.0 to 25.5) | 12.1 | 49.2 (45.1 to 53.2) |
| Harrier 0.6b, the teacher | 45.9 (43.4 to 48.4) | 34.9 (31.6 to 38.2) | 22.6 | 51.6 |
| `s-wx1-wa3-self1` | 44.1 (41.4 to 47.1) | 31.0 (27.3 to 34.5) | 13.5 | 38.2 (34.1 to 42.2) |
| `final-q4h06-best-1m` | 42.7 (39.8 to 45.7) | 27.0 (23.6 to 30.3) | 12.6 | 37.8 (33.9 to 42.0) |
| `final-q4h06-second-1m` | 46.2 (43.3 to 49.3) | 31.3 (27.9 to 34.6) | 16.2 | 43.1 (38.9 to 47.3) |
| `b-ws1-wo03` | 52.6 (50.0 to 55.4) | 44.0 (40.4 to 47.3) | 20.5 | 47.0 (42.9 to 51.2) |

The gain on old books by unseen authors does not reach the modern library: the
same settings without blurbs (`o-ws1`) get 46.6 there. The run also misses the
bar on genre (five-book 53.4) and on the same work en→es (93.7).

**Blurbs at other settings.** With the stronger anchor (`--wself 3 --ws 1`), 95%
intervals:

| `--wo` with blurbs | own book, old books | own book, library | library genre | five-book | same work en→es |
| --- | --- | --- | --- | --- | --- |
| none (`g-ws1-self3`) | not scored | 48.8 (44.6 to 53.0) | 33.6 | 55.5 | 97.6 |
| 0.3 | 53.0 (50.4 to 55.8) | 49.9 (45.9 to 54.1) | 34.2 | 54.0 | 95.2 |
| 1 | 52.5 (49.7 to 55.4) | 49.4 (45.1 to 53.8) | 33.5 | 52.6 | 94.4 |

Old books' text is left out: no clear gain on the library, and the bar is missed
on genre and on the same work in two languages.

## What modern books' own text is worth

`own_cv.py`, on the owner's library: five folds with whole authors held out
(174 author groups), three seeds. From `g-ws1-self3`, 150 steps match a
description to the mean of three transcript passages of its book; an anchor on
catalog descriptions keeps the rest in place. A held-out book's description
searches the content vectors of all 545. Intervals over authors. No model of
this test is kept, and no transcript text leaves the machine.

| Trained on | own book | change | first five | library genre, change | five-book |
| --- | --- | --- | --- | --- | --- |
| nothing | 48.8 (43.7 to 55.5) | | 74.1 | | 55.5 |
| 100 books | 53.1 (47.5 to 60.4) | +4.3 (1.5 to 7.2) | 80.1 | +1.1 (-0.2 to 2.3) | 53.7 |
| 200 books | 55.5 (49.6 to 62.9) | +6.7 (3.7 to 10.0) | 81.9 | +1.0 (-0.3 to 2.3) | 53.3 |
| all of four folds, about 436 | 56.6 (51.2 to 63.9) | +7.8 (4.9 to 11.1) | 83.6 | +1.1 (-0.4 to 2.3) | 53.2 |
| 436 Gutenberg books, as a control | 50.7 (45.5 to 57.5) | +1.9 (0.2 to 3.6) | 74.1 | -0.4 (-0.9 to 0.1) | 55.1 |

The last step, 200 to 436 books, adds 1.2 (0.1 to 2.1): still rising, ever more
slowly. Modern text is what helps, though part of the gain may be the style of
transcripts rather than the age of the books. Genre on the test books falls
below the bar and has to be won back.

## The last step on the owner's transcripts

By the owner's decision (2026-12-27) a final model may train on their own
transcripts. `own_split.py` fixed the split once: 109 of 545 books, whole authors
and whole series, are held out for good; `final_tune.py` trains on the other 436
and refuses a split that shares an author. The transcripts and the split are in
the private bucket under the snapshot's `own-library-transcripts/`.

Cross-validated from the million-book model (`final-q4h06-second-1m`, one seed,
anchor weight 40): own book 43.1 to 52.8 (+9.7, 6.0 to 13.9), five-book 57.8 to
56.2.

Candidates from that model, 150 steps. Own book is on the 109 held-out books,
where stock scores 47.7 and an interval is about 9 points either way:

| Anchor, translated pairs, seed | own book | five-book | series | en-de titles | same work en→es |
| --- | --- | --- | --- | --- | --- |
| 40, 0, 0 | 55.0 | 56.3 | 81.0 | 76.1 | 96.2 (fails) |
| 40, 1, 0 | 52.3 | 56.3 | | | 96.3 (fails) |
| 100, 1, 0 | 51.4 | 56.6 | 81.3 | 76.1 | 96.7 |
| 100, 1, 1 | 53.2 | 56.5 | 81.4 | 75.8 | 96.6 |
| 100, 1, 2 | 52.3 | 56.3 | 81.2 | 75.5 (fails) | 96.4 |

The bar is 75.6 for en-de titles and 96.4 for the same work. The setting was
picked from four on the same tests, so this is on the line, not a pass. In 8 bits
the seed 0 model has one check text at 0.9893; leaving `/layers.1/mlp/Wo/MatMul`
unrounded too gives 0.9908 (+1.3 MB). With the standard rounding its same-work
score is 96.2 against 98.4 for stock in 8 bits; with the other recipe it is 96.4,
on the line, five-book is 56.8 and own book on the held-out books 53.2.

## Search phrases

`llm.py phrases` (Gemma 4 12B) writes three phrases a patron might type for a
modern catalog description. `phrase_test.py`: 2,963 phrases for 997 validation
books, whose authors no run trains on, against 29,491 books.

| Model | first | first ten |
| --- | --- | --- |
| stock Bekko | 22.9 (21.2 to 24.6) | 48.6 (46.5 to 50.8) |
| Harrier 0.6b | 27.3 (25.4 to 29.2) | 54.3 (52.2 to 56.5) |
| Qwen3 4B | 32.4 (30.3 to 34.3) | 61.2 (59.0 to 63.3) |
| `g-ws1-self3` | 23.8 (22.0 to 25.6) | 52.2 (50.1 to 54.5) |
| the same with `--wq 0.3` | 27.2 (25.5 to 29.0) | 59.1 (56.9 to 61.2) |
| the same with `--wq 1` | 27.7 (25.9 to 29.5) | 60.5 (58.3 to 62.5) |

The phrases of the test and of the training come from the same writer, so part of
the gain may be its style. `--wq 0.3`: five-book 56.0, series 79.7, same work
98.2, library own book 46.8 (0.4 below the bar). `--wq 1`: five-book 56.0, series
77.8. The million-book run uses 0.3.

## One teacher or two

On the larger test of old books Qwen3 4B finds a description's own book 28.1 (25.9
to 30.4) times in 100, below stock (41.9) and Harrier 0.6b (45.9). So one run
learned from Harrier alone, otherwise as `--wq 0.3` above, 100,000 books:

| Teachers | own book, library | library genre | five-book | phrases, first ten | same work en→es |
| --- | --- | --- | --- | --- | --- |
| both | 46.8 (42.8 to 50.8) | 33.6 | 56.0 | 59.1 | 98.2 |
| Harrier alone | 49.0 (44.8 to 53.0) | 32.9 | 54.1 | 57.6 | 97.8 |

A trade, and genre falls below the bar: both teachers stay.

Second descriptions at three times the weight (`--ws 3 --wq 0.3`) gain nothing
either: own book on the library 46.6 (42.6 to 50.6), five-book 55.9, series 79.3,
phrases 59.0 in the first ten, same work 97.2. `--ws 1` stays.

## The checkpoint: clears the bar with room (`cand3`)

**Checkpoint, not shipped** (owner's decision, 2026-12-27): Bekko stays in use while the
next steps continue. `RUNBOOK.md` says how to rebuild it.

`final-q4h06-phrases-1m`: 1,000,000 books, 10 epochs, both teachers, `--wx 1 --wa 3
--wself 3 --ws 1 --wq 0.3`, phrases for 40,120 books. Then `final_tune.py` on the
436 training books of the owner's library: 150 steps, anchor 100, translated
pairs 1. Those settings were fixed before this model was scored. `final3.sh` runs
both parts. Shipped form: seed 0 in 8 bits with `/layers.0/mlp/Wo/MatMul` and
`/layers.1/mlp/Wo/MatMul` unrounded too (106 MB against 103).

| Measure | stock | bar | before the last step | three seeds | seed 0, 8 bits |
| --- | --- | --- | --- | --- | --- |
| same genre, five-book | 43.2 | 55 | 56.8 | 55.9, 55.8, 55.6 | 55.8 |
| series | 79.7 | 77.7 | 79.7 | 80.7, 81.0, 81.2 | 81.2 |
| own book, 109 held-out books | 47.7 | 45.7 | 43.1 | 50.5, 50.5, 49.5 | 51.4 |
| own book, first five | 75.2 | | 71.6 | 80.7, 81.7, 80.7 | 80.7 |
| description, other language | 63.5 | 61.5 | 66.2 | 66.2, 65.7, 66.2 | 66.5 |
| titles en-de | 77.6 | 75.6 | 76.4 | 76.4, 76.7, 76.7 | 76.7 |
| titles en-es | 82.6 | 80.6 | 84.0 | 84.1, 84.3, 84.0 | 84.4 |
| titles en-fr | 78.5 | 76.5 | 78.3 | 78.5, 78.5, 78.1 | 78.7 |
| same work en→es | 98.4 | 96.4 | 98.1 | 97.9, 97.8, 97.6 | 97.6 |
| least agreement, 64 check texts | 0.992 | 0.99 | | | 0.9927 |
| phrases, first ten | 48.6 | | 61.5 | 62.2, 62.1, 61.8 | |

Every line passes. Genre passes by under a point, and its interval (about 54 to
58) reaches below 55. The own-book gain over stock on the 109 books is +3.7 (-2.8
to 11.0) for the 8-bit form, first five +5.5 (-0.9 to 11.9): not settled by that
test alone. The five-fold test above, from other starting models, is the stronger
evidence for the step. On old books the million-book model finds 47.1 (44.1 to
50.3), against 41.9 for stock.

**How a book's passages are combined** (`combine.py`, no training). The mean of
the mean vector's score and the three closest passages' takes `cand3` from 50.5
to 54.1 (45.0 to 64.2) on the 109 held-out books and first five from 80.7 to 84.4;
stock on all 545 books goes from 49.2 to 48.6 (first five 72.3 to 74.1). The single
closest passage is worse everywhere. Not settled, not adopted.

## Generated descriptions of modern books

`own_blurbs.py`: Gemma 4 E4B, on Astraeus only, wrote four descriptions of each of
the 436 training books, each from half of the book's passages (1,730 kept, 14
rejected). `aug_cv.py`, five folds inside those 436 books, one seed (stopped after
it), from `final-q4h06-phrases-1m`: own book 47.4 before; 53.9 with real
descriptions only; 53.5 with half of them generated; 53.7 with half generated and
400 steps. No gain. A generated description finds the real one of its book first
only 14.7 times in 100: the writer that fits an 8 GB card is generic.

## What the own-book misses are, and word matching

`misses.py` and `words.py`, no training. Words are BM25 over a book's sampled
passages, title left out; both scores are scaled alike and added half and half,
fixed beforehand.

| 109 held-out books | right | other book of the series | same author, other series | another author | first five |
| --- | --- | --- | --- | --- | --- |
| stock | 47.7 | 32.1 | 0.9 | 19.3 | 75.2 |
| checkpoint, 8 bits | 51.4 | 35.8 | 0.9 | 11.9 | 80.7 |
| words alone | 46.8 | | | | 84.4 |
| stock + words | 52.3 | 35.8 | 5.5 | 6.4 | 88.1 |
| checkpoint + words | 55.0 | 35.8 | 4.6 | 4.6 | 89.0 |

Intervals are about 9 points either way. On all 545 books, fair for stock and words
only: stock 49.2 (45.1 to 53.2), words 53.4 (49.2 to 57.4), both 58.0 (53.9 to 62.0),
first five 72.3, 81.1 and 85.0. Every system stops at a third of the books going to
another volume of the right series. Stock is right for 69.7 of 100 books with no
series mate in the library and 41.0 with one.

`amount.py`, passages read a book (4, 8, 12, all of about 16), all 545 books, stock:
vectors 35.2, 42.8, 46.0, 49.2; words 37.8, 46.1, 50.6, 53.4; both 43.3, 51.7, 54.9,
58.0. More of the text still helps words. For the checkpoint on the held-out books
vectors are level from 8 passages on (51.9, 52.8, 50.5).

## Tuning the smaller teacher on catalog links

`tune_teacher.py link 1500 1`: low-rank changes to Harrier 0.6b, 1,500 steps, 96
minutes on the 12 GB card, merged into one set of weights. It learned from second
descriptions, search phrases, translations and old books' own text (test authors
left out), and was held to both untuned teachers' similarities so as to keep genre.

| | before | after |
| --- | --- | --- |
| second description of the same work | 75.3 | 83.7 |
| description in another language | 51.2 | 64.9 |
| phrase to book, among 1,000 | 46.3 | 55.5 |
| same genre, development books | 61.4 | 64.8 |
| old books by authors not trained on, own book (3,571) | 45.9 | 68.8 (66.5 to 71.2) |
| **the library's 545 books, none trained on: own book** | 51.6 | **57.1, +5.5 (2.0 to 8.6)** |
| the same, first five | 76.0 | 85.0, +9.0 (6.2 to 11.9) |
| the same, right series first | 81.7 | 91.0, +9.4 (6.2 to 12.5) |
| the same, genre | 37.3 | 39.1 |

Most of the gain was there after 500 steps.

**It does not reach a student that learns as before.** `p-tuned` is `p-wq03`
(100,000 books) with the tuned Harrier in place of the untuned one. Library: own book
46.8 to 46.4, −0.4 (−1.8 to 0.9); first five −0.2 (−1.3 to 0.9); right series 0.0
(−1.1 to 1.1). Phrases 27.2 to 26.4, five-book 56.0 to 55.95. The student only sees how
a teacher compares catalog descriptions with each other, never a description with a
book's text. `kd_cv.py` tests giving it that.

`kd_cv.py`, one seed, five folds of whole authors and series inside the 436 training
books, from `final-q4h06-phrases-1m`. "Copy" is the tuned teacher's similarities among
40 descriptions and 120 passages; the old books are 2,500 of Gutenberg's.

| last step | own book | first five | five-book |
| --- | --- | --- | --- |
| none | 47.0 (41.5 to 53.9) | 71.1 | |
| contrast on own books, 150 steps (the checkpoint's) | 55.5, +8.5 (5.3 to 12.5) | 81.2 | 56.0 |
| the same and copy on own books, 150 | 54.1, +7.1 (3.7 to 11.2) | 80.3 | 55.7 |
| the same and copy on own and old books, 400 | 55.3, +8.3 (5.0 to 12.1) | 80.7 | 55.4 |
| copy on old books only, 400 | 51.6, +4.6 (1.8 to 7.9) | 75.7 | 56.2 |

Copying adds nothing to the own books' text: the student is already near the tuned
teacher. Old books alone, through the tuned teacher, give about half of the gain
with nothing private in it; plain contrast on them gave +1.9 earlier, in another run.

## Judged on the right series; words pick the volume

The owner's decision of 2026-12-27: a description must find the right **series**;
title, book number and word matching pick the volume, and no more training is aimed
at telling volumes apart. `bar.py` now judges "right series first" on the 109
held-out books (no more than 2 points below stock, as before) and shows the exact
volume beside it without judging it. A book with no series mate in the library must
itself be first. The checkpoint passes.

| first result | stock | checkpoint, 8 bits |
| --- | --- | --- |
| right series, 109 held out | 79.8 (72.5 to 87.2) | 87.2 (80.7 to 92.7) |
| right series, all 545 (436 trained on) | 77.2 (73.6 to 80.7) | 93.9 (91.7 to 96.0) |
| exact volume when the series is right, 109 | 59.8 | 58.9 |
| exact volume when the series is right, all 545 | 63.7 | 66.6 |

### The volume step

`volume.py`, no training. Vectors find the first book; every book that shares a
series with it is a candidate. The score is BM25 (k1 1.2, b 0.75, word rarity over
the library) of the description's body over a candidate's sampled passages, divided
by the best candidate's; plus 0.3 if the candidate's title stands in the body; plus
0.5 if the body names its number ("book three", "the second novel"). The
description's own title line is left out, since it would give the volume away. Both
weights were chosen on the 436 books with the right series given: words 51.9, with
title 59.0, with number 59.4, with both 65.8.

| | 109 held out | all 545 |
| --- | --- | --- |
| stock: vectors alone | 47.7 | 49.2 |
| stock: vectors, then words | 54.1, +6.4 (−2.8 to 14.7) | 56.3, +7.2 (3.8 to 10.5) |
| checkpoint: vectors alone | 51.4 | 62.6 |
| checkpoint: vectors, then words | 54.1, +2.8 (−7.3 to 12.8) | 68.6, +6.1 (2.2 to 9.7) |
| stock, series found by vectors and words together | series 88.1, volume 56.0 | series 87.9, volume 64.4 |
| checkpoint, the same | series 90.8, volume 56.9 | series 92.3, volume 67.2 |
| 80 and 390 books with a mate, series given: chance | 20.0 | 18.5 |
| the same: words, title and number | 51.2 (40.0 to 62.5) | 62.8 (58.2 to 67.7) |

The checkpoint's figures on all 545 include its training books, and so do the two
weights' on all 545. On the 109 the gain is not settled. Two variations
(`volume_try.py`, `volume_mix.py`), judged on the 436 only, did not help: word rarity
inside the series (65.2) and the vectors' score added (64.8 at best).

### Another language

Every book here is English, so the local chat model translated the descriptions'
bodies into German, names kept (`own_translate.py`, 542 of 545; text stays on
Astraeus). Machine translation, so a rough guide. The checkpoint is its unrounded
form here. All 542:

| | right series | vectors alone | vectors, then words |
| --- | --- | --- | --- |
| stock, English | 77.3 | 48.3 | 56.6 |
| stock, German | 74.4 | 46.1 | 51.3, +5.2 (1.5 to 8.9) |
| checkpoint, English | 95.9 | 64.0 | 69.9 |
| checkpoint, German | 90.4 | 58.7 | 61.4, +2.8 (−1.1 to 6.8) |

On the 109, German: stock 78.9, 45.9, 50.5; checkpoint 85.3, 54.1, 54.1. Names
carry the words across, but words alone fall from 50.6 to 46.8 with the series given.
Languages in another script were not tested, and would leave only the number.

## Reader test (for information, not part of the bar)

Do books that the same readers like sit close together? `reader-test/`, on
goodbooks-10k (CC BY-SA 4.0, derived from Goodreads), used only for measuring: it is in
its own folder, and in no training set, teacher cache, snapshot or bucket.
7,755 books with an Open Library description of at least 80 characters; text: title,
a line break, the description without markup cut at 1,600 characters, no
instruction. Share of a reader's hidden liked books in the first 20, mean of three
seeds (`embed_pt.py`, then `head3.py <seed> <npz>`; the checkpoint unrounded).

| | known books | authors new to the reader | books with no taste data |
| --- | --- | --- | --- |
| popularity | 0.104 | 0.108 | 0.191 |
| stock, mean of liked | 0.103 | 0.033 | 0.092 |
| checkpoint, mean of liked | 0.086 | 0.032 | 0.107 |
| stock, 5 nearest liked | 0.179 | 0.032 | 0.081 |
| checkpoint, 5 nearest liked | 0.165 | 0.031 | 0.082 |

The checkpoint is a little worse on known books in all three seeds and level on
authors new to the reader, where both are far below plain popularity. Neither
model carries taste by itself.

### What contributed taste profiles could add: lists or vectors

`reader-test/profiles.py <seed> bekko.npz 10000`: 10,000 simulated patrons, each
sending either a noised list of liked books (a fifth dropped, about ten random ones
added) or only vectors made from that same list. Stock Bekko, 1,000 other readers,
hits in the first 20, mean of three seeds. Measuring only, on the same public data.

| | known books | authors new to the reader |
| --- | --- | --- |
| nothing contributed: 5 nearest liked | 0.179 | 0.032 |
| popularity | 0.104 | 0.108 |
| vectors, one a patron: patrons most alike | 0.162 | 0.036 |
| vectors, one a patron: learned layer | 0.140 | 0.056 |
| vectors, up to three a patron: learned layer | 0.093 | 0.071 |
| how many liked each book, with 5 nearest liked | 0.222 | 0.116 |
| lists: books liked together by 20 or more | 0.181 | 0.155 |

These are simple uses of vectors; a better one may exist. None of the three gave a
clear gain for books nobody has rated yet.

### Word matching: what the app has today, and whether it can be trained in

The app's search on main already blends words and vectors (0.6 and 0.4,
`crates/bookclerk-search/src/blend.rs`). Its words cover names only: title, authors,
series, narrators, subtitles. A model of that blend (`product_blend.py`; stems and
misspellings left out), with descriptions cut to 1,000 bytes as queries against
transcript vectors. Right series first, in percent:

| | stock, 109 | stock, 545 | checkpoint, 109 | checkpoint, 545 (436 trained on) |
| --- | --- | --- | --- | --- |
| vectors alone | 77.1 | 76.9 | 88.1 | 95.2 |
| the app today, names | 78.0 | 77.2 | 88.1 | 94.5 |
| the app's formula, book text added | 79.8 | 82.4 | 89.9 | 95.8 |
| vectors and BM25 over book text, half and half | 81.7 | 86.4 | 92.7 | 92.3 |

On the 109 these differences are within the noise. In the app a book's vector comes
from its description, so a pasted description would find itself; this stands for text
the app has not stored.

A query over 1,024 bytes is not embedded and goes by names alone
(`MAX_QUERY_BYTES`, `library_meaning.rs`). 280 of the 545 descriptions are longer. On
those, names alone put the right series first for 42.5 (36.8 to 48.2), against 81.4
for stock vectors and 97.5 for the checkpoint's (`product_long.py`).

Training the word signal in (`words_cv.py`): from the model before its last step,
five folds of whole authors inside the 436, two rounds with different seeds. The
target is the fused order of vectors and BM25; hard examples are the wrong books by
other authors that it puts first. Volumes of one series were not pushed apart.

| right series first | alone, round 1 / 2 | with BM25, round 1 / 2 | same genre, round 1 |
| --- | --- | --- | --- |
| before the last step | 75.2 / 75.2 | 88.8 / 88.8 | |
| last step as it is | 85.6 / 86.2 | 90.4 / 90.6 | 56.0 |
| + copying the fused order | 86.5 / 86.2 | 91.1 / 90.8 | 55.9 |
| + hard examples | 85.6 / not run | 91.1 / not run | 56.0 |
| + both, and 2,500 old public books, twice the steps | 86.7 / 87.4 | 91.1 / 91.1 | 55.3 |

The best arm gains about 1 point alone and about half a point beside word matching.
In round 1 its interval was -0.4 to 3.0 alone. It also trained twice as long, so the
gain may not come from the words. A third round was started and stopped. No arm was
taken to the 109 or the full bar, and public books alone were not tried.

### The checkpoint as a pack, built and run by the repository's code

Owner's decision, 2026-12-27: the checkpoint replaces Bekko. Working id
`bookclerk-a8m-1`; nothing is published. `scripts/model_packs.py` of main
(fe6f923f4) built it from `cand3`'s float ONNX file (130,099,079 bytes, SHA-256
`b702035d1b0f0190effd2c0e73ff34d6872078dca3f9e8f3d845c8469dc78003`). Graph,
tokenizer and token table are byte-identical to Bekko's; 25 of 27 tensors differ.
`full_precision`: `/layers.0/mlp/Wo/MatMul`, `/layers.1/mlp/Wo/MatMul`,
`/layers.3/mlp/Wo/MatMul`. The same run gave Bekko's pinned digests exactly.

| | Bekko | checkpoint |
| --- | --- | --- |
| cut graph, bytes | 9,226,759 | 11,875,201 |
| pack and download, bytes | 119,884,217 | 122,532,666 |
| `check`: largest difference (0.02 allowed) | 0.0063 | 0.0060 |
| `check`: least cosine (0.99 needed) | 0.9922 | 0.9927 |
| load and 25 titles, median of 9 | 30 ms | 33 ms |
| load and 20 descriptions, median of 9 | 198 ms | 218 ms |
| load and 220 descriptions, median of 3 | 2,045 ms | 2,266 ms |
| peak memory, 220 descriptions | 60 MiB | 64 MiB |

Times are of the `embed` example, one text a run, on a Ryzen 7 9800X3D
(`pack_time.py`), so not the ADR's table: about a tenth slower.

Every text of the bar embedded by the plugin's code (`rust_score.py`): it passes.

| | bar | Python, 8 bits | plugin |
| --- | --- | --- | --- |
| same genre, five-book | 55.0 | 55.8 | 55.8 |
| next in series | 77.7 | 81.2 | 80.6 |
| right series first, 109 | 77.8 | 87.2 | 88.1 |
| description, other language | 61.5 | 66.5 | 65.7 |
| titles en-de / en-es / en-fr | 75.6 / 80.6 / 76.5 | 76.7 / 84.4 / 78.7 | 77.0 / 84.0 / 78.3 |
| same work en-es | 96.4 | 97.6 | 97.6 |
| exact volume, 109 (shown only) | | 51.4 | 49.5 |

### Discover's taste evaluation, both models

Main 3fa961b04, both packs, every text embedded by the plugin's code; all tables
side by side in `taste-tables.md`. Nothing was retuned. The committed fixtures hold
no descriptions, so they cannot be made again exactly. `taste/small.py` rebuilt them
for both models: same books, text format 4, all 384 numbers, with a description for
405 of the 969 rows (store listings, then Open Library's dump), and only title and
genres for the rest. The Open Library fixtures (2,817 books of 7 kinds, 7,269 of 20
close kinds) come from the repository's own script and its December fetch.

| Product's method | Bekko | new |
| --- | --- | --- |
| Rebuilt fixture, 71 tastes: NDCG@10 | 0.972 | 0.987 |
| own kinds / other kinds read as similar | 0.51 / 0.03 | 0.46 / 0.01 |
| small interest on the row (row shared) | 0.96 | 0.92 |
| Open Library, 129 tastes: NDCG@10 | 0.992 | 0.999 |
| own / other read as similar | 0.50 / 0.02 | 0.55 / 0.00 |
| other kinds with any fit | 0.15 | 0.03 |
| Close kinds, 363 tastes: NDCG@10 | 1.000 | 1.000 |
| own / other read as similar | 0.77 / 0.01 | 0.80 / 0.01 |
| small interest in top 10 | 0.71 | 0.68 |
| New interest found, 7 kinds / close kinds | 0.90 / 0.98 | 0.95 / 0.95 |
| Within one kind, 15 tastes: NDCG@10 | 0.904 | 0.854 |
| One author's kind, not their others, 9 tastes | 0.947 | 0.902 |
| 40 judged queries (37 with a book): NDCG@10 by meaning | 0.796 | 0.861 |
| blended with words, as the app does | 0.792 | 0.845 |
| described book in the first ten, 9 queries | 0.67 | 0.89 |
| other language, 7 queries: NDCG@10 | 0.761 | 0.807 |

The committed Bekko fixture passes every guard rail on this machine. On the rebuilt one Bekko
misses three (own kinds 0.513 where 0.53 is asked; a large household's smallest
kind; a described book in the first ten, 0.67 where 0.7 is asked), the new model one
(own kinds 0.463).

Settings that hang on the vectors' scale (`taste/scale.py`, `taste/alike.py`). Books of
the same kind stand as close as before (median cosine 0.46 and 0.47), other kinds much
further (0.29 and 0.15).

| Setting | With the new model |
| --- | --- |
| fit floor 0.25, band 0.20 (`SEED_AXIS_BAND`), halfway 3/4 | works; stricter on the small fixture, better on both large ones |
| grouping, warm start, new interests | works; fewer, steadier groups (12.9 against 20.6 after 140 works) |
| `VARIETY_SHARE` 0.75 | works; the mix is a little better |
| standing 1 / 2 / 4 in search | works; 86 / 26 / 0 books a query against 84 / 22 / 0 |
| `LEAST_ALIKE` 0.2, similar authors and series | looser: 6.4% of author pairs of other kinds pass (4.2%), 17.8% among close kinds (12.9%); 82% of the same kind (64%). About 0.27 would restore the old share. Not tested |
| `LEAST_ALIKE_FEW_BOOKS` 0.65, under 20 books | stricter: 35% of the same kind pass (42%), 0.6% of others (3.1%) |

### The search thread's scoring form

`share_form.py`; definitions in its header. 545 of the owner's descriptions without the title line, in full (98
over 1,600 characters), book vectors from passages. No book's names held every word
of any query, so the form applied to all. Right series first / exact volume first:

| Text field | Scoring | Bekko 109 | Bekko 545 | new 109 | new 545 |
| --- | --- | --- | --- | --- | --- |
| none | vectors alone | 74.3 / 42.2 | 74.5 / 46.1 | 88.1 / 52.3 | 95.8 / 62.9 |
| passages | half and half | 89.9 / 53.2 | 88.4 / 58.9 | 93.6 / 60.6 | 93.2 / 63.5 |
| passages | the form | 90.8 / 53.2 | 87.0 / 55.4 | 92.7 / 56.0 | 96.9 / 67.0 |
| names, passages | half and half | 89.0 / 58.7 | 91.6 / 64.0 | 97.2 / 65.1 | 97.8 / 71.6 |
| names, passages | the form | 92.7 / 54.1 | 90.5 / 59.1 | 92.7 / 54.1 | 97.2 / 69.4 |
| names, description, passages | half and half | 100 / 95.4 | 100 / 97.6 | 100 / 97.2 | 100 / 98.7 |
| names, description, passages | the form | 100 / 91.7 | 99.8 / 95.8 | 100 / 93.6 | 100 / 97.2 |

In the last two rows a description finds itself in the text, so they say nothing
about other wordings. Fairer: the second half of a description asks, the first half
stands in the text (descriptions cut to 1,600 characters first).

| Text field | Scoring | Bekko 109 | Bekko 545 | new 109 | new 545 |
| --- | --- | --- | --- | --- | --- |
| none | vectors alone | 63.3 / 34.9 | 63.1 / 39.3 | 68.8 / 42.2 | 77.8 / 49.2 |
| passages | half and half | 67.0 / 38.5 | 74.3 / 48.1 | 69.7 / 41.3 | 79.8 / 51.2 |
| passages | the form | 71.6 / 37.6 | 75.2 / 47.5 | 73.4 / 44.0 | 83.1 / 54.7 |
| names, passages | half and half | 76.1 / 50.5 | 82.0 / 56.5 | 80.7 / 52.3 | 86.6 / 59.3 |
| names, passages | the form | 77.1 / 42.2 | 79.1 / 51.7 | 78.0 / 46.8 | 85.0 / 56.3 |
| names, half, passages | half and half | 84.4 / 50.5 | 85.5 / 58.2 | 87.2 / 50.5 | 87.5 / 58.7 |
| names, half, passages | the form | 75.2 / 40.4 | 80.2 / 53.0 | 78.9 / 48.6 | 87.3 / 58.7 |

The 109's intervals are about 5 to 9 points wide each way. The 545 include the
books the new model trained on. The mean of 1,600-character pieces did slightly worse
than the first 1,600 characters alone (vectors, 109: 74.3 against 80.7 for Bekko,
88.1 against 89.9 for the new model).

## The catalog's vectors: float on the graphics card, or 8 bits on the processor

A library asks with the 8-bit pack. Can the catalog's vectors come from the float
model on the graphics card, as the last seed's Bekko vectors did? `gpu_check.py`
(20,000 texts, half with a description, picked across languages) and `gpu_scale.py`
(every 97th work of the last seed, 434,358 works, 594,675 distinct texts), both by
the catalog's own text rule. Questions are always 8-bit; the stored form is int8
with a scale.

| | Bekko | bookclerk-a8m-1 |
| --- | --- | --- |
| same work, cosine, 434,358: mean, 1st percentile, least | 0.9982, 0.9955, 0.9830 | 0.9991, 0.9978, 0.9684 |
| ten nearest kept, 20,000 works in the corpus | 94.2% | 95.9% |
| ten nearest kept, 100,000 | 94.0% | 96.0% |
| ten nearest kept, 433,358 | 93.8% | 95.5% |
| mean similarity lost by the ten | 0.00023 | 0.00013 |
| right series, 109 held out: 8-bit corpus, float corpus | 79.8, 81.7 | 88.1, 88.1 |
| right series, all 545 | 76.7, 77.1 | 94.3, 94.3 |

Storing 8-bit vectors as int8 alone keeps 99.4 to 99.5% of the ten. By language
(rough guess from the text), the new model's mean is 0.999 in every group.

| Texts a second on the training machine | short, 91 characters | over 200 characters, about 600 |
| --- | --- | --- |
| 8-bit, one process | 1,008 | 198 |
| 8-bit, six processes | 3,296 | 812 |
| float, RTX 5070 | 19,830 | 3,342 |

The 434,358 works took 162 s on six cores and 30 s on the card. For 42.1 million
that is about 4.4 hours against about 50 minutes; the last Bekko pass took 64
minutes. About 4.6% of works (1.9 million) have a description of 150 characters or
more.

## The language-links run was skipped

A last run was planned for when the catalog's links were rebuilt. On 2026-12-27
the rebuild gave the same 4,580 translation links as before, byte for byte; only
the links to Gutenberg and LibriVox grew (12,634 to 13,953). So the run was
cancelled, and the checkpoint is the final `bookclerk-a8m-1`.

The checkpoint did **not** train on those 4,580 links. It trained on the catalog's
own 55,667 title pairs and 4,631 description pairs (`data/pairs.jsonl`). Of the
4,580, 1,914 pairs were new and usable, and a trial of two seeds each showed no
clear gain ("More pairs", above). That trial scored German, Spanish and French.
Japanese, the largest group of the new pairs, was not scored.

`links_test.py` closes that gap: pairs the checkpoint never saw, 8-bit packs, share
of titles whose translation is the nearest of all, both ways.

| Titles | Pairs | stock | checkpoint | difference (95%) |
| --- | --- | --- | --- | --- |
| new Wikidata pairs, works not trained on | 1,154 | 66.4 | 65.8 | −0.6 (−2.0 to 0.9) |
| of them English and Japanese | 446 | 86.5 | 85.3 | −1.2 (−3.7 to 0.8) |
| of them English and Polish | 29 | 51.7 | 36.2 | −15.5 (−29.3 to −3.4) |
| held-out catalog pairs | 3,872 | 57.2 | 59.8 | +2.6 (1.7 to 3.5) |
| of them with Japanese | 184 | 17.9 | 37.2 | +19.3 (14.1 to 24.5) |

Descriptions: +3.4 (−2.0 to 9.5) on 74 new pairs, +1.9 (−0.9 to 4.6) on 373
held-out ones. Overall the checkpoint holds stock's level on links it never saw.
Polish is worse, on 29 titles only, one of several languages looked at.
