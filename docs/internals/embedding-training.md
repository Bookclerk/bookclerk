# Training the embedding model

How `bookclerk-a8m-1`, the model the `embedder` plugin runs, was trained
and judged, and how a maintainer trains its successor. Why the project
trains its own model is in the
[ADR](../adr/own-embedding-model.md). How the trained model becomes the
pack a library downloads is in [Embedding model packs](model-packs.md).

The scripts are in
[`tools/embedding-training`](https://github.com/Bookclerk/bookclerk/tree/main/tools/embedding-training).
They are a maintainer's research tools. No build, package or CI job runs
them.

## What is trained

The model keeps the shape of `hotchpotch/bekko-embedding-v1-a8m`: four
layers, 384 numbers a text, the same tokenizer. Only the four layers are
trained. The 256,000 token rows stay the published ones, so the pack
layout and the Rust runtime are unchanged.

Training is distillation. Two larger models, the teachers, embed the
training texts once. The small model, the student, learns to place the
same texts the same way relative to each other.

## Data

| Data | Amount | Source |
| --- | --- | --- |
| Catalog works, as the catalog writes them (title, genre line, description) | 1,000,000 | Global catalog records |
| Two different descriptions of one work | From edition-level descriptions | Global catalog records |
| One work's title or description in two languages | 55,667 title pairs, 4,631 description pairs | Global catalog records |
| Search phrases a patron might type, each paired with its book | 40,000 books | Written by a local chat model from the descriptions |
| General multilingual text, for the anchor | Up to 6,000 texts a language | Tatoeba, European Parliament debates |
| Passages of audiobooks, each paired with its book's description | 436 books | Transcribed from audiobooks a maintainer owns |

Left out on purpose: plot summaries from Wikipedia, reading logs and
ratings of any site, and any text from an unlicensed source.

> [!IMPORTANT]
> The transcripts are private. They stay on the maintainer's machines and
> in a private store. No pack, file or page of the project holds any of
> their text, and the scripts print scores and counts only.

Books are held out by whole authors, so no test book shares an author
with a training book. Of the transcribed library, 109 books are held out
for good, by whole authors and whole series. No run may ever train on
them.

## Teachers

The teachers were chosen by scoring candidates on book tests, not by a
leaderboard. The score is how often the nearest books to a query of five
books of one genre are of that genre, on 765 test books.

| Model | Same genre | Note |
| --- | --- | --- |
| Bekko a8m, the base model | 43.1% | |
| Harrier 270m | 54.7% | |
| Harrier 0.6b | 57.3% | Chosen |
| Qwen3-Embedding-4B | 59.8% | Chosen |
| Qwen3-Embedding-8B, 4-bit | 58.8% | |
| Both chosen teachers, averaged | 61.6% | What the student learns from |

Two stronger candidates were ruled out by their licences. Having a chat
model or a reranker judge each pair again gained under a point and would
have taken weeks, so it was dropped.

Both teachers get the instruction "find books of the same genre". The
instruction matters: a different one cost several points.

## Goals

The main stage, `train_gpu.py`, sums these goals:

1. **Teacher similarity.** In each batch, the student's similarities
   between texts should match the average of the teachers'. This is asked
   of all 384 numbers and of the first 128.
2. **Pairs.** The two texts of a pair should be nearest each other in the
   batch: two descriptions of one work, translations, a search phrase and
   its book.
3. **Anchor on general text.** On text that is not about books, the
   student should keep the base model's vectors.
4. **Anchor on book text.** On book texts too, a lighter pull towards the
   base model. Without it, books of one series drifted apart.

The settings that made the shipped model:

```text
train_gpu.py --teachers q4,h06 --n 1000000 --bs 256 --lr 0.001 --epochs 10 --final
  --wx 1 --wa 3 --wself 3 --ws 1 --wq 0.3 --drop data/drop-authors.json --seed 0
final_tune.py <weights of the main stage> <tag> 150 100 0 1
```

The last step, `final_tune.py`, runs 150 steps on the transcribed books:
a description against passages of its own book, with a strong anchor to
the weights it started from.

## The bar

A model replaces the shipped one only if its 8-bit pack passes all of
these. The bar was set before the last runs.

- The same genre first for at least 55% of the test books.
- No more than 2 points below the base model on: the next book of a
  series, the right series from a description on the 109 held-out books,
  a description in another language, translated titles, and one work in
  English and Spanish.
- The pack's own check: every check text's 8-bit vector agrees with the
  32-bit one to at least 0.99.

A description is judged on finding the right series, not the exact
volume. For every model tried, about a third of the misses are another
volume of the same series. Search tells volumes apart by title, number
and words ([Library search](library-search.md)).

`bar.py` prints the report. The shipped model's figures are in the
[ADR](../adr/own-embedding-model.md).

## What was tried and left out

| Tried | Result |
| --- | --- |
| Open Library subjects as a training goal | Alone, it collapsed the model. As a light extra goal, no gain. |
| More than 300,000 books | No clear gain over 300,000. The shipped model still used 1,000,000. |
| Translation pairs from Wikidata | No clear difference. Left out. |
| A description against the full text of public-domain books | Helped old books, not modern ones, and cost genre. |
| Descriptions a chat model wrote from book text | No gain. |
| Tuning a teacher on catalog links first | The teacher improved. The student did not. |
| Training word matching into the vectors | About one point. Search blends words and vectors instead. |
| Training aimed at telling volumes of a series apart | Stopped. Series siblings cap it for every model. |

The 8-bit form needed no special training. Leaving three matrix products
in 32-bit floats is enough to pass the pack's check.

## Training a new model

1. **Decide whether it is worth it.** A run takes about five hours on a
   desktop graphics card with 12 GB. A new model means every library and
   the catalog embed again.
2. **Build the corpus** from the current catalog records, or reuse a
   stored snapshot. A snapshot holds the export, both teachers' vectors,
   the tests, the phrases, the scripts and a manifest of checksums.
3. **Train, pack and score** with `rebuild.py`, as the
   [tool's README](https://github.com/Bookclerk/bookclerk/blob/main/tools/embedding-training/README.md)
   describes. It ends with the bar's report.
4. **Check the weak spots first.** Polish titles scored 36% against the
   base model's 52% on 29 titles, too few to be sure.
5. **Ship it** as a new model id, by the steps in
   [Embedding model packs](model-packs.md#how-packs-are-built).

A rebuild was proved once, in clean folders: the rebuilt model passed the
bar with every score within one point of the original. It does not give
the same bytes, because a graphics card's arithmetic differs from run to
run. Vectors of two builds are never mixed.

> [!NOTE]
> Three paths are untested: one fetch of a whole snapshot from the store
> in one go, training on a card with 8 GB, and making the teachers'
> vectors or the phrases again from scratch.

## What contributed data can add

Book facts that libraries contribute (descriptions, editions, series and
translation links) join the corpus as they are. Taste arrives as lists of
liked books and first trains a small layer for Discover
([Global catalog](../adr/global-catalog.md#taste-layer)). It is not part of this
training.
