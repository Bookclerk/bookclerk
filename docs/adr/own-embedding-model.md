# ADR: Bookclerk ships its own embedding model

- **Status:** Accepted
- **Date:** 2026-12-27
- **Related:** [The embedder in Rust](rust-embedder.md), whose choice of
  model this replaces, [Embedding model packs](../internals/model-packs.md),
  [Global catalog](global-catalog.md),
  [Taste evaluation](../internals/taste-evaluation.md)

## Context

The `embedder` plugin ran Bekko (`bekko-embedding-v1-a8m`) as published: a
general multilingual model of 4 layers and 384 numbers a text, small
enough for a quarter of a CPU. Bookclerk asks one narrow thing of it:
place books by what they are about, from a title, genres and a
description, so that Discover finds books of the same kind and series and
a search by meaning finds the described book.

Measured on the catalog's own books, Bekko found a book of the same genre
first for 43% of books. A larger model does better and cannot run where
Bookclerk runs.

Vectors of different models are never compared, so every library embeds
again when the model changes, and the global catalog's vectors must come
from the same model. No release has shipped yet, which makes this the
cheapest time to change.

## Decision

**The embedder's model is `bookclerk-a8m-1` ("Bookclerk 1"), trained by the
project from Bekko.** It keeps Bekko's shape, tokenizer and token table, so
the pack layout, the Rust runtime and the memory it needs are unchanged.
Only the four layers were trained; the 256,000 token rows are the
published ones, byte for byte.

**It is the only model offered.** `bekko-a8m` leaves the plugin's list. A
library that had chosen it gets the default installed and embeds again.

**How it was trained.** The layers learned to give the vectors two larger
models give (Qwen3-Embedding-4B and Harrier 0.6b, run on one desktop
graphics card) for the texts Bookclerk embeds:

- about a million catalog works as the catalog writes them (title
  and description);
- pairs that should sit together: two descriptions of one work, and a
  work's title in two languages;
- search phrases written by a language model for 40,000 books, each paired
  with its book;
- Bekko's own vectors for general text, as an anchor, so languages and
  subjects outside the catalog keep their place;
- last, passages transcribed from 436 audiobooks a maintainer owns, each
  paired with its book's description. The text stays on the maintainer's
  machines and in a private store; no pack, file or page holds any of it.

Left out on purpose: plot summaries from Wikipedia, any data from
Audnexus or AudiobookDB, reading logs and ratings of any site, and any
text from an unlicensed source.

**What it had to beat.** The bar was set before the last runs: the same
genre first for at least 55% of books, no more than 2 points under Bekko
on any other score, and the pack builder's unchanged checks. 109 of the
transcribed books, sharing no author or series with the trained ones, are
a test set that no run ever trains on. For this model, 23 translated titles
and descriptions by those books' authors did slip into the last step;
repeating it without them changed no test book's result
([Limits](../internals/embedding-training.md#limits)).

**The weights are MIT**, as Bekko's are, and Bekko's notice travels with
them. The 32-bit graph the pack is built from is published in the project's
registry, pinned by digest
([Source files kept in the registry](../internals/model-packs.md#source-files-kept-in-the-registry)).

**The id carries a version.** A retrained model is `bookclerk-a8m-2`, never
new bytes under an old id, because the id names a vector space.

## Alternatives

- **Keep Bekko.** No work, and 12 points worse at the thing Bookclerk
  uses it for.
- **Ship a larger model.** Harrier 270m was dropped for its cost on small
  servers ([The embedder in Rust](rust-embedder.md)); nothing has changed
  there.
- **Train on taste data** (which readers liked which books). Rejected for
  this model: on a public ratings set used for measurement only, the
  trained model ranked what a reader liked next no better than Bekko. A
  separate small layer for Discover is planned instead
  ([Global catalog](global-catalog.md)).
- **Train the word match into the model.** Search already blends words with
  meaning; training on it moved scores by about a point and cost genre
  accuracy.

## Consequences

Scored through the plugin's own code from the published 8-bit pack, on
100,000 catalog works unless a row says otherwise:

| | Bekko | bookclerk-a8m-1 |
| --- | --- | --- |
| A book of the same genre comes first | 43.1% | 55.8% |
| The next book of the series is in the first ten | 79.7% | 80.6% |
| A description finds its series first | 79.8% | 88.1% |
| A description in another language finds the work | 63.5% | 65.7% |
| A description finds its own audiobook's text first (109 test books) | 47.7% | 51.4% |
| A search phrase finds its book in the first ten | 49% | 62% |
| Held-out pairs of titles find their translation first (3,872 pairs) | 57.2% | 59.8% |

- **Some of these scores were taken on books the model had seen.** The sets
  for series, descriptions in another language, titles and phrases were each
  kept out of one training goal but not out of the others. On unseen books
  the gains on phrases and titles hold, and the one on series does not. The
  score for descriptions in another language says nothing about unseen
  books (269 of its 279 works were seen), and a clean test without titles
  puts the model 2 to 5 points under Bekko, outside the 2 points allowed
  above. The same-genre test is clean
  ([Books that were seen](../internals/embedding-training.md#books-that-were-seen)).
- **It finds translations worse than Bekko among many books**, which was
  measured after the model had shipped
  ([Translations among many books](#translations-among-many-books)).
- **A description finds the right series more often than the right
  volume.** For every model tried, about a third of misses are another
  volume of the same series. Search separates volumes by title, number and
  words, not by the vector.
- **It is about 10% slower** (20 descriptions in 218 ms against 198 ms on
  one core) and the download is 122.5 MB against 119.9 MB, because three
  matrix products stay in 32-bit floats where Bekko needs one.
- **Discover ranks slightly better overall and worse on two narrow
  tests** ([Taste evaluation](../internals/taste-evaluation.md#with-bookclerk-a8m-1)).
  No setting was retuned.
- **Polish titles may be weaker**: 36% against 52% on 29 titles, too few to
  be sure. A retraining checks it first.
- **The catalog's vectors** are computed with the 32-bit graph on a
  graphics card and asked with the 8-bit pack. Measured on 434,358 works,
  the two forms of a work's vector have a mean cosine similarity of
  0.9991, and 96% of the ten nearest works are the same.
- **Retraining is a maintainer's job, not a workflow.** One run takes about
  five hours on one desktop graphics card, once the larger models' vectors
  are saved. [Training the embedding model](../internals/embedding-training.md)
  has the method and the scripts.
- **The check against "the published model"** in the pack builder now
  compares the 8-bit pack with the project's own 32-bit graph. Bekko's
  pack is no longer built.

### Translations among many books

Added on 2026-12-29. A larger test on 1,582 works the model never saw asks for
a description in another language among 102,154 other unseen books. With
titles, `bookclerk-a8m-1` puts the same work first for 55.2%, and Bekko for
65.4%. Without titles it is 52.7% against 54.4%, and among the 1,582 partners
alone 68.1% against 68.6%. On 1,844 unseen books in series it is 83.5% against
84.2%, so there is no gain on series. With a title in the text, the model
prefers books in the text's own language; among books in one language the two
models are level
([the full results](../internals/embedding-training.md#other-languages-in-a-large-catalog)).

- **The model stays, and nothing is embedded again.** What it was chosen for
  holds: genre, search phrases, and finding the right series from a
  description. Suggestions leave out languages the reader does not listen in
  before they are scored. Library search and More like this can place a
  translation too low in a library with several languages.
- **The bar for the next model gains this test**: with titles, among 100,000
  other books in many languages, at most 2 points under Bekko.
  `bookclerk-a8m-1` does not pass it.
