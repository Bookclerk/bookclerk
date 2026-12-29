# Training the embedding model

`bookclerk-a8m-1` is the model behind Discover and search by meaning. This
page explains how it was trained, how each step is run, and what was tried
and dropped, so that anyone can check the method or train the next model.

[The decision](../adr/own-embedding-model.md) says why Bookclerk has a
model of its own. The scripts are in `tools/embedding-training/`.

## What the model has to do

The model turns a book's title and description into 384 numbers. Books
that are alike get vectors that are close. Bookclerk asks three things of
them:

- **Books of the same kind** are close, whoever wrote them (Discover).
- **A description finds its book**, or at least the right series, among
  what is said in a library's audiobooks (search).
- **Languages do not matter**: a book and its translation are close.

It also has to run on a quarter of a CPU, which rules out the large models
that do this best.

## The method

A large model teaches a small one. Training starts from Bekko
(`hotchpotch/bekko-embedding-v1-a8m`, MIT), a multilingual model of four
layers. The layers learn. The table of 256,000 tokens stays as published,
so words the training never shows keep their place.

### First stage: catalog data

Two larger models read the title and description of a million books, once.
For each batch of 256 books, the small model learns to compare the books
with each other as the two teachers do on average. It copies the
comparisons and not the vectors, which have other lengths. The first 128
numbers are trained to work alone, too.

That goal alone makes the model better at genre and worse at everything
else, so six more goals are added to the loss:

| Goal | Weight | What it keeps or teaches |
| --- | --- | --- |
| A title finds its own book | 0.3 | Short queries |
| A title or description finds itself in another language | 1 | Translations |
| General text keeps the vector Bekko gives it | 3 | Languages and subjects the catalog lacks |
| Books keep the vector Bekko gives them | 3 | Series, and 8-bit rounding |
| One description of a work finds another | 1 | Finding a book from other words |
| A search phrase finds its book | 0.3 | The way people type |

Another book by the same author never counts as a wrong answer in the last
two.

### Last step: owned audiobooks

Then 150 short steps teach a description to find the text spoken in its
own audiobook. They use sixteen two-minute windows of each of 436
audiobooks a maintainer owns. The model is held near its first-stage
vectors on catalog books at the same time, so that it does not forget
them.

### Rounding to 8 bits

The trained numbers go into Bekko's published ONNX graph, so nothing about
how the model runs changes. The pack builder's own code then rounds it to
8 bits. Three matrix products stay in 32-bit floats: with fewer, one of
the pack builder's check texts moved too far.

## The data

| Data | Source and terms | Amount |
| --- | --- | --- |
| Books | Open Library's titles and descriptions, from the [global catalog](../adr/global-catalog.md) | 1,000,000 of 1,657,918 usable |
| Series and authors of test books | Wikidata (CC0) | |
| Translations | Titles and descriptions of a work's editions in two languages | 55,978 pairs of titles, 4,732 of descriptions |
| Second descriptions | Two editions' descriptions of one work that share at most 15% of their four-word runs | 64,608 pairs, and 3,216 held out |
| General text | [Tatoeba](https://tatoeba.org/en/downloads) (CC BY 2.0 FR) and [Europarl](https://www.statmt.org/europarl/) (its site knows of no copyright restrictions) | 767,144 texts, at most 6,000 a language and source |
| Search phrases | Written by Gemma 4 12B (Apache 2.0) from descriptions | 40,120 books |
| Audiobooks | A maintainer's own | 436 books |
| Teachers | Qwen3-Embedding-4B (Apache 2.0) and Harrier 0.6b (MIT) | |

The model itself is under MIT. `packaging/notices/components.toml` credits
Tatoeba's contributors and Europarl, so the credit is in the notices of the
hosted demo's image, the only one that holds the model.

Some data is never used:

- **Wikipedia text**, because its license asks that works made from it are
  shared alike. Introductions are fetched for a test and train nothing.
- **Anything from a pirated source**, and reading logs or ratings of any
  site.
- **A patron's taste or ratings**, unless that person was asked and the
  question named training.

> [!IMPORTANT]
> What is said in an audiobook you own is yours to train on and not to pass
> on. The steps keep it in the work folder, readable by you alone, and
> print counts and scores only. No transcript is in the repository, in a
> pack, or in anything Bookclerk publishes.

## The tests

Every test's books and authors are left out of training. The lists are in
`tools/embedding-training/test-sets/`, with ids, titles and labels and
without descriptions. The owned audiobooks' authors are matched by name and
listed only in the work folder.

The development sets (series, held-out translations, second descriptions
and search phrases) are drawn from the catalog, each on its own. Both
training stages leave out every work and author of all of them.

> [!IMPORTANT]
> `bookclerk-a8m-1` was made before the scripts did this. Some of its scores
> were taken on books that another goal had trained on. See
> [Books that were seen](#books-that-were-seen).

| Test | What is asked |
| --- | --- |
| Same genre | Five books of one genre ask for ten more by other authors (765 books) |
| Next in series | Is the nearest book one of the same series? |
| Right series first | A description looks for its audiobook's spoken text (109 owned books) |
| Description, other language | A description looks for the same work in another language |
| Description, other language, many books | The same with titles, among 100,000 other books in all languages (1,578 works) |
| Titles en-de, en-es, en-fr | A novel's title looks for its translation (up to 758 novels) |
| Same work en-es | An English introduction looks for the Spanish one |
| Introduction alone en-de, en-es, en-fr | The same without the titles; reported, not part of the bar |
| 8-bit agreement | The least similarity of the two forms' vectors on the pack builder's check texts |

A new model passes when it reaches 55% on the same genre, loses at most 2
points to Bekko on every other line, and agrees to 0.99. The bar was set
before the last runs, except for the line with many books. That one was
added when `bookclerk-a8m-1` had shipped, and is for the models after it.
Settings were chosen on a separate list of 2,154
development books, never on the 765.

`bookclerk-a8m-1` in 8 bits, scored with these scripts:

| Measure | Bekko | Bar | bookclerk-a8m-1 |
| --- | --- | --- | --- |
| Same genre | 43.2% | 55% | 55.8% |
| Next in series | 79.2% | 77.2% | 81.2% |
| Right series first | 79.8% | 77.8% | 87.2% |
| Description, other language | 63.5% | 61.5% | 66.5% |
| Description, other language, many books | 66.1% | 64.1% | **56.4%** |
| Titles en-de | 77.6% | 75.6% | 76.7% |
| Titles en-es | 82.3% | 80.3% | 84.4% |
| Titles en-fr | 78.7% | 76.7% | 78.7% |
| Same work en-es | 98.4% | 96.4% | 97.6% |
| 8-bit agreement | 0.992 | 0.99 | 0.993 |

The [decision](../adr/own-embedding-model.md#consequences) has scores made
through the plugin's own code, which differ by up to a point.

### Books that were seen

When `bookclerk-a8m-1` was made, each set was kept out of its own goal only.
A work held out of the translations could still be a training book, or be
in the second descriptions. This is how many works of each set another goal
trained on:

| Set | Works | Seen by another goal | Same author seen |
| --- | --- | --- | --- |
| Description, other language | 279 | 269 | 274 |
| Held-out translations, titles and descriptions | 3,038 | 1,008 | 2,251 |
| Next in series | 1,037 | 384 | most |
| Another description | 1,912 | 1,255 | 1,718 |
| Search phrases | 997 | 48 | 163 |

The 765 same-genre books, the 758 translated novels and the 2,154
development books were in no goal, by work or by author. The held-out
audiobooks were not affected by this either; they have
[small overlaps of their own](#limits).

Scored again on the works that no goal had seen, with both models in 32
bits:

| Measure | Works or pairs | Bekko | bookclerk-a8m-1 | Difference, 95% range |
| --- | --- | --- | --- | --- |
| Next in series | 653 | 80.9% | 79.9% | -0.9 (-3.1 to +1.4) |
| Another description | 657 | 78.8% | 78.1% | -0.8 (-3.2 to +1.5) |
| Titles, all held-out pairs | 2,519 | 58.3% | 61.6% | +3.3 (+1.9 to +4.5) |
| Search phrase, first ten | 2,820 phrases | 49.0% | 63.1% | +14.1 (+12.5 to +15.7) |
| Description, other language | 17 | too few | too few | |

- **The gains on search phrases and titles hold.** Leaving out seen authors
  as well gives +14.1 and +3.8.
- **The small gain on series does not.** On unseen books the two models
  cannot be told apart.
- **The line "Description, other language" shows nothing about unseen
  books.** For 222 of its 373 pairs, the same two texts were a training pair
  of the second descriptions.
- **On unseen books that skill is probably a little worse than Bekko's.**
  The nearest clean test is the novels' introductions without their titles:

| Introduction alone, 8 bits | Bekko | bookclerk-a8m-1 |
| --- | --- | --- |
| English to German (371) | 99.5% | 97.0% |
| English to Spanish (756) | 97.0% | 92.5% |
| English to French (488) | 98.0% | 93.4% |

With the title the loss is under one point here, where the candidates are a
few hundred novels in one language. Among many books in many languages it is
much larger, as the next part shows.

The next model is trained with every set left out, which costs 1.8%
of the books, 8.5% of the translations, 8.4% of the second descriptions and
2% of the phrases. The works of the next part cost another 0.2% of the books.

### Other languages in a large catalog

`bookclerk-a8m-1` was tested again on 1,578 works that no goal had trained on,
each with a description in two languages. For 1,460 of them no goal had seen
the author either; on those alone, no difference in the first table changes by
more than half a point.
Each description looks for the other among the 1,578 partners and 102,154
other unseen books, 87% of them in English. Both models are in 32 bits.

| How often the same work is found | Bekko | bookclerk-a8m-1 | Difference, 95% range |
| --- | --- | --- | --- |
| With titles, first | 65.3% | 55.2% | -10.1 (-12.0 to -8.5) |
| With titles, first ten | 86.9% | 79.0% | -7.9 (-9.8 to -6.2) |
| Without titles, first | 54.4% | 52.7% | -1.7 (-3.9 to +0.7) |
| Without titles, first ten | 76.3% | 76.0% | -0.4 (-3.6 to +2.5) |
| A description alone finds the titled book, first | 55.7% | 51.5% | -4.2 (-5.9 to -2.5) |
| Without titles, among the 1,578 partners only | 68.5% | 68.1% | -0.4 (-2.8 to +2.0) |

The pairs of languages with 100 works or more, by how often the work comes
first:

| Pair | Works | Difference with titles | Difference without titles |
| --- | --- | --- | --- |
| English and German | 434 | -3.9 (-7.5 to -0.9) | -4.7 (-8.8 to +0.8) |
| English and Spanish | 386 | -5.2 (-7.7 to -2.7) | 0.0 (-3.3 to +3.2) |
| English and French | 316 | -19.9 (-24.1 to -16.0) | +0.2 (-3.2 to +3.4) |
| English and Dutch | 142 | -21.5 (-27.0 to -16.1) | +5.3 (-1.0 to +11.2) |

- **Among books in all languages, the model is worse than Bekko at finding a
  translation.** With titles, as the catalog's vectors have them, it loses far
  more than the 2 points the bar allows.
- **The cause is a pull to the text's own language.** With a title in the
  text, the model puts books in the same language closer than Bekko does. When
  only books in the wanted language are candidates, the two are level (79.5%
  against 79.3%).
- **The loss grows with the number of books**: 3 points among 1,000 others, 7
  among 10,000 and 10 among 100,000. The older test has a few hundred
  candidates, so it did not show this.
- **Series are level.** On 1,844 unseen books in 436 series, the nearest book
  is of the same series for 83.5%, against 84.2% with Bekko: -0.7 (-2.0 to
  +0.7). That is no gain.

Some of these works may have descriptions that do not match, or a second
record among the other books. Both models meet the same ones.

The scripts draw 100,000 other books of their own. With those and in 8 bits,
the first line is 66.1% against 56.4%.

Where it can show in Bookclerk:

- **Library search and More like this**, in a library with books in several
  languages: a translation may stand lower than it should. In a small library
  the loss is small.
- **Suggestions with "All languages" chosen.** Otherwise Discover drops books
  in languages the reader does not listen in
  [before it scores them](discovery.md#languages-ownership-and-shelves).

The model stays
([decision](../adr/own-embedding-model.md#translations-among-many-books)). The
next one has to pass this test too.

## Train a model

You need:

- Linux, Python 3.13 and an NVIDIA graphics card. 12 GB of memory is enough
  for every step. With `device.checkpointing` on, 8 GB is enough for all but
  the larger teacher.
- About 40 GB of disk, and the catalog's record files. See
  `tools/catalog/README.md`.
- `ffmpeg`, if you use audiobooks of your own.

### Set up

1. Install the packages:

   ```bash
   cd tools/embedding-training
   python3 -m venv venv
   venv/bin/pip install --require-hashes -r requirements.txt
   ```

2. Copy `environment.example.toml` to `environment.toml` and fill in your
   paths. Everything about your computer is in this file: folders, the
   graphics card, memory limits and the chat server. `--set
   device.train=cpu` replaces one value for one command.

3. For a new model, copy `recipe.toml`, give it a new `id` and change what
   you want. Pass it with `--recipe`. The committed recipe is that of
   `bookclerk-a8m-1`.

Each step below is run as:

```bash
venv/bin/python -m embedding_training <step>
```

### List your own audiobooks

This part is optional. The last step and the line of the bar about the right
series need 50 audiobooks or more. List them now, before you make the data,
so that the first stage never learns from their authors' books.

Write one JSON object a line, with the audio files in playing order, and set
`paths.own_books` to the file:

```json
{"item": "1", "title": "…", "subtitle": null, "authors": ["…"], "narrators": ["…"], "series": [{"name": "…", "sequence": "1"}], "description": {"text": "…"}, "files": ["book.m4b"]}
```

> [!WARNING]
> Books added later are not left out of what was already made. Run
> `left-out` and every step after it again, up to the training.

### Make the data

| Step | What it does |
| --- | --- |
| `left-out` | Finds the authors of your audiobooks in the catalog, by any name it has for them. The later steps skip their books, and refuse to run without this one when `paths.own_books` is set |
| `export` | Writes the training books, split by author. `--files 40` reads a small part for a trial |
| `test-books` | Adds descriptions to the test lists |
| `wikipedia` | Fetches the introductions for the title tests |
| `pairs` | Writes the translation pairs |
| `second` | Writes the pairs of descriptions |
| `general` | Samples the general text |
| `phrases` | Asks a chat server for search phrases |
| `unseen` | Writes the test of descriptions in two languages, with 100,000 other books that no goal trains on. Run it last, and again after any of the steps above |

`unseen` takes its works from `test-sets/unseen-works.jsonl`, which holds ids
only. `unseen --find` writes a new list to `data/unseen-works.jsonl`: works
that no goal trains on, with descriptions in two languages. It tells the
language from the letters, since records often name the wrong one, and no
embedding model has a say in what is picked.

`phrases` needs a server that speaks OpenAI's chat format. The recipe's
model was run with llama.cpp:

```bash
llama-server -m gemma-4-12B-it-qat-q4_0.gguf --port 8080 --parallel 6 --ctx-size 24576
```

### Run the first stage

```bash
venv/bin/python -m embedding_training teach
```

```bash
venv/bin/python -m embedding_training train first
```

`teach` saves the teachers' vectors and is by far the longest step. It can
be stopped and goes on where it was. Beside the vectors it keeps what they
were made from, so vectors of other books or another teacher are refused.

Vectors saved before the scripts did that, such as those of
`bookclerk-a8m-1`, have no such marks. To use them again, put them and the
`data` files they were made from in the work folder and run:

```bash
venv/bin/python -m embedding_training trust-vectors
```

> [!WARNING]
> This takes your word for it. It checks the number of rows and that none is
> empty, but not that the vectors belong to these books, this teacher and
> this instruction. Check the files with `manifest --check` first, and do not
> run `export` again in between.

`train` took about four and a half
hours on a 12 GB card, and saves only at the end.

With `device.busy_mib` set, both stop with exit code 75 when other programs
hold more than that much memory of the card `device.train` names.

### Tune on your own audiobooks

Without audiobooks, skip this part: the first stage's weights are the model,
and `bar` cannot judge the line about the right series.

1. Run `transcribe`. It hears sixteen windows of each book.

2. Run `split` once. It holds out a fifth of the books for good, whole
   authors and whole series together, and refuses to draw again. When one
   author or series ties most of the books together, nothing can be held
   out and it says so.

3. Run `tune first final`.

### Pack and judge

The commands name the tuned model, `final`. Without the last step, write
`first` in its place.

1. Make the graphs of Bekko and of your model:

   ```bash
   venv/bin/python -m embedding_training graph base
   ```

   ```bash
   venv/bin/python -m embedding_training graph final
   ```

2. Score both with `score base` and `score final`.

3. Compare them. The exit code is 0 only when every line passes:

   ```bash
   venv/bin/python -m embedding_training bar final
   ```

If only the 8-bit agreement misses, `precision final` tries leaving each
further matrix product in 32 bits. Put the best one in the recipe's
`pack.full_precision` and make the graph again.

To ship the result, follow [Embedding model packs](model-packs.md).

### Keep what you used

`manifest` writes the size and SHA-256 of every file in the work folder.
Keep it with a copy of the folder. `manifest --check work/manifest.json`
tells later whether anything changed; give it the path of the manifest you
kept. The work folder holds your transcripts, so keep
the copy private.

## Will I get the same model?

No, but one that scores the same. Seeds, data order and packages are
fixed. A graphics card's arithmetic is not: it rounds sums differently from
run to run.

`bookclerk-a8m-1` was trained twice from the same data. No judged measure
differed by more than 0.8 points. The vectors of the two are not the same,
though: for one description they agree to 0.99 on average. So never mix
vectors of two trainings, and give a new training a new id.

The scripts now also leave more out than they did for `bookclerk-a8m-1`
([Books that were seen](#books-that-were-seen)), so a new run differs a
little more.

From the same weights, `graph` gives the same bytes every time.

## What was tried and dropped

| Idea | Result |
| --- | --- |
| Only the teachers' comparisons | Genre up 12 points or more, but translated titles down 8 to 13 |
| One teacher | Qwen3 alone loses more translations, Harrier alone falls under 55% on genre |
| Larger teachers | At 4 bits, Qwen3-Embedding-8B was no better than the 4B. Linq-Embed-Mistral and KaLM-Embedding-Gemma3 scored higher and were left out over their terms |
| A chat model that re-ranks the teacher's answers | No clear gain, and weeks of computing |
| More books | 1,000,000 did no better than 300,000 until second descriptions were added |
| Half of each batch not in English | No gain over the translation pairs |
| Wikidata's genres or translation links as further goals | No clear difference |
| Old books' full text from Project Gutenberg | Finds old books better and modern ones no better, and costs genre |
| Descriptions written by a chat model | No gain over real ones |
| Telling volumes of a series apart | Titles, numbers and words do that better, in search |

## How search weighs spoken words

`search-weights final` repeats the library's search score over your own
audiobooks for several weights of a spoken word. It gave the figures in
[What is said in a book](taste-evaluation.md#what-is-said-in-a-book).
It has since been brought closer to the search: initials, compounds and
elisions are split as the index splits them, and the most common words of a
question are left out. No figure moved by more than half a point, and all are
within one point of that table, which still has the earlier run.

## Limits

- **The genre test favors the method.** The teachers were asked to find
  books of the same genre, and the test's labels are genres.
- **The owned audiobooks are one library**, in English. With 109 held-out
  books, a score is only known to within about 7 points either way.
- **A few translations by held-out authors were trained on.** When
  `bookclerk-a8m-1` was made, the last step did not leave the owned
  audiobooks' authors out of the translation pairs. Of its 21,600 draws, 42
  (23 different pairs) were by authors of the 109 held-out books, and 15 of
  those books have such an author. The first stage used none of these 23 pairs.
  The last step was repeated with other pairs in their place, on three
  seeds: every held-out book got the same result, so the scores above
  stand. `pairs` now leaves these authors out.
- **Some authors were missed under another name.** The held-out audiobooks'
  authors were matched by the catalog's main name for a person only. Eight
  more people have one of those names as an alternate name; some are the
  same author, others only share a name. The first stage trained on 16 of
  their books, 16 of their translation pairs and 5 of their pairs of
  descriptions, and the last step drew 2 of the pairs. 32 of the 109 books
  are concerned. On the other 77 the right series comes first for 87.0%,
  against 76.6% with Bekko, a larger gain than on all 109 (87.2% against
  79.8%), so the gain does not rest on them. `left-out` now reads alternate
  names too.
- **Rounding has little to spare**: the agreement is 0.993 against a bar of
  0.99, and the layers left in 32 bits were picked on the same check texts.
- **The phrases of the test and of the training share a writer**, so part
  of the gain there may be its style.

## Next steps

- [Embedding model packs](model-packs.md): how the trained graph becomes a
  pack, and how the plugin runs it.
- [Bookclerk ships its own embedding model](../adr/own-embedding-model.md):
  the decision and its consequences.
- [Taste evaluation](taste-evaluation.md): how the model does at
  suggesting books.
