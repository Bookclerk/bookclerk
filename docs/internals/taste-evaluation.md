# Taste evaluation

This page records how the [taste profile](discovery.md#the-taste-profile)
is measured, and what the measurements said when its scale and scoring
rule were chosen in November 2026. The harness is a test in the code
(`crates/bookclerk-discover/src/taste_eval.rs`), so the numbers can be
produced again from any checkout.

## Running it

```bash
cargo test -p bookclerk-discover taste_eval -- --nocapture
```

The run prints the table below and a profile of each exported taste. It
reads vectors only: no model is called and nothing is downloaded. It
takes about 20 seconds.

`BOOKCLERK_TASTE_EVAL_FIXTURE` names another fixture file of the same
format, such as an export with the model's full vectors.

## The fixture

`crates/bookclerk-discover/src/taste_eval_run7.tsv` was exported from a
measuring run with the default model on a seeded library:

- 441 books (library works and store candidates), each with its title,
  authors and genre line. No descriptions are stored.
- The 192 books of the
  [reference corpus](discovery.md#the-scale-of-an-axis).
- The two tastes of that run, as seed works with their weights.

To keep the file small the vectors are reduced from 384 to 128
dimensions and to one byte a dimension. Pairwise cosines correlate
0.995 with the model's own. The choices below were made on the full
vectors and hold on the reduced ones; the full-vector results are given
beside the table.

## The cases

A book has a **kind** when its genre line names one of seven: fantasy,
science fiction, mystery, historical fiction, war, memoir or romance. A
store's umbrella category that names two at once ("Science Fiction &
Fantasy") names neither.

The harness draws 71 tastes from those books, the same ones every run:

| Family | Cases | Seed works |
| --- | --- | --- |
| One interest | 12 | 8 of one kind |
| Tiny | 12 | 2 of one kind |
| Two interests | 12 | 6 and 6 |
| Large and small | 12 | 10 of one kind and 2 of another |
| Library books and wishes | 12 | 10 light works (0.5 each) of one kind and 3 heavy (1.5 each) of another |
| Three interests | 8 | 5, 5 and 5 |
| No leaning | 3 | One of each kind |

For each taste the other books are ranked, and the ten best are
measured.

## The measures

| Measure | Meaning |
| --- | --- |
| Recall@10 | Books of the taste's kinds among the ten, over the most there could be |
| NDCG@10 | The same, counting a book more the higher it ranks |
| Interests in top 10 | The share of the taste's kinds with a book among the ten |
| Small interest in top 10 | How often the smaller kind has one, where the case has a smaller kind |
| Stability | How much of the ten stays when one seed work is left out (mean Jaccard overlap) |
| Score shift | The most a book's score moves when half of the other candidates are taken away |
| Similar: own kind | The share of books of the taste's kinds that read as similar (a score above 0.25) |
| Similar: other kind | The share of books of other kinds that do |

## The methods

- **One centroid**: the cosine to the mean of all seed works.
- **Previous axes**: the axes as they were scored before the shared
  profile. A fit of 1 is the axis's own works, a fit of 0 the cosine
  that three quarters of the candidates on offer stay under, and the
  fits add up (the best in full, the second at half, the third at a
  quarter).
- **Profile**: the stored profile as shipped. A book scores as its best
  axis: its fit times the axis's pull.
- **Profile, fits added** and **profile, best + 0.15 of second**: the
  same profile with two other ways to make one score, for comparison.
- **Profile, row varied by interest**: the profile's order with the ten
  shared between interests as the "Similar to your books and wishes"
  shelf shares its row: one axis takes at most half while books of
  another axis fit at least 85% as well.

## Results

All 71 tastes, reduced vectors (what the test prints):

| Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| One centroid | 0.917 | 0.933 | 0.89 | 0.58 | 0.76 | 0.000 | n/a | n/a |
| Previous axes | 0.942 | 0.954 | 0.81 | 0.54 | 0.80 | 0.192 | 0.70 | 0.04 |
| Profile | 0.959 | 0.967 | 0.85 | 0.75 | 0.77 | 0.000 | 0.76 | 0.07 |
| Profile, fits added | 0.949 | 0.960 | 0.84 | 0.50 | 0.76 | 0.000 | 0.78 | 0.07 |
| Profile, best + 0.15 of second | 0.955 | 0.965 | 0.84 | 0.67 | 0.78 | 0.000 | 0.77 | 0.07 |
| Profile, row varied by interest | 0.951 | 0.961 | 0.91 | 0.83 | 0.78 | 0.000 | 0.76 | 0.07 |

With the model's full vectors the profile reaches NDCG 0.975 against
0.966 for the previous axes and 0.948 for one centroid, with the small
interest in the ten for 0.71 of the cases against 0.54 and 0.58. Varied
by interest it is 0.968, with 0.91 of a taste's interests in the ten
against 0.85.

What the numbers say:

- **A book's score no longer depends on the other candidates.** The
  previous method moved a book's score by up to 0.19 when half of the
  candidates were taken away. The profile's does not move.
- **Ranking quality is better.** The profile ranks above the previous
  axes and one centroid.
- **A small interest is seen.** Scoring by the best axis puts a book of
  the smaller interest in the ten for three quarters of the cases.
  Adding the fits up does it for half, less often than one centroid.
- **Light library books beside heavy wishes needed the pull.** Scored
  by fit times strength, the axis of three wishes took the whole row
  (NDCG 0.940 for this family). With the pull, half and half of the
  strength, it is 0.994, and the wishes are still in the ten every time.
- **Variety costs little.** Sharing the row between interests shows 0.91
  of a taste's interests against 0.85 for 0.006 of NDCG. It is used on
  the shelf that is about the taste as a whole, not in the score.
- **A taste with no leaning has no good answer.** With one work of each
  kind every method is poor, and books of other kinds read as similar as
  often as books of the taste's own.

## Choices the harness decided

Each was measured on the full vectors over the same 71 tastes.

| Choice | Tried | NDCG@10 | Outcome |
| --- | --- | --- | --- |
| A fit of 1 | Where a further book of the kind would sit (each work measured with itself left out), fits added | 0.904 | Rejected: two or three works set the bar so low that much of the catalog was a full fit, and 0.17 of books of other kinds read as similar |
| A fit of 1 | Where the axis's works sit with themselves counted | 0.963 to 0.971 | Kept |
| A fit of 0 | The cosine 85% of the reference corpus stays under | 0.960 | Rejected for 90% |
| A fit of 0 | 90% | 0.971 | Kept: 0.04 of other kinds read as similar |
| A fit of 0 | 93% | 0.973 | Rejected: fewer of the taste's own kinds read as similar (0.65 against 0.73) |
| One score | Fits added (1, 0.5, 0.25) | 0.970 | Rejected: the small interest in the ten for 0.58 of cases |
| One score | Best axis | 0.971 | Kept: 0.75 to 0.83 |
| One score | Best + 0.15 of the second | 0.971 | Rejected: 0.67 to 0.75, nothing gained |
| What a ranking multiplies a fit by | The axis's strength | 0.971 | Rejected: three wishes took the row from ten library books (0.977 for that family) |
| What a ranking multiplies a fit by | Nothing | 0.973 | Rejected: the small interest in the ten for 0.62 of cases |
| What a ranking multiplies a fit by | Half, and half of the strength (the pull) | 0.975 | Kept: 1.000 for that family |
| What a ranking multiplies a fit by | The strength by summed weight, alone or mixed in | 0.966 to 0.973 | Rejected: less stable (0.68 to 0.73) |
| A varied row: what a book must reach to pass a better one | Any fit above 0.25 | 0.962 | Rejected: a taste of one interest lost places to weaker books |
| A varied row: what a book must reach to pass a better one | 85% of the better book's score | 0.968 | Kept |
| When works are no leaning | Bars from the 75% to the 90% point, or none | 0.971 each | The scale's own 0 is used: one fewer setting, and the group of unrelated nonfiction books is left out |

## Names and kinds of book

A book's text names its authors and series, and the ranking also adds
points for a liked author on its own (see
[Recommendation ranking](discovery.md#recommendation-ranking)). A second
test measures how much of a taste's ranking follows names rather than
kinds of book, so that text formats without names can be compared with
today's on the same books:

```bash
cargo test -p bookclerk-discover taste_eval::content_and_entity -- --nocapture
```

It adds three families of tastes to the 71, all drawn from the
fixture's authors (the fixture has no series, so an author's run of
books stands in for a long series):

| Family | Cases | Seed works |
| --- | --- | --- |
| One author's run | 5 | 6 books of one author and 2 of the same kind by others |
| One author, two kinds | 4 | 2 books of one author in each of two kinds, and 3 of each kind by others |
| Eclectic, no author twice | 3 | 4 books of each of three kinds, every one by another author |

| Measure | Meaning |
| --- | --- |
| New-author recall@10 | Recall@10 once every book by an author of the seeds is taken out of the pool |
| Seed authors in top 10 | The share of the ten by an author of the seeds, ranked by the semantic score alone |
| Author-pure axes | The share of the profile's axes where one author holds more than half of the weight |
| Seed authors in top 10, ranked with author points | The same share once the ranking's points are added: 6 per unit of semantic score above 0.25, and the liked-author points of the strongest seed author (saturating at 3) |
| Share of top 10 kept when author points are added | The books of the ten still there once the author points are added, over ten, per taste |
| The same two, uncapped points (before) | With the points the ranking used before: 0.9 per unit of weight, summed over a book's seed authors |

Authors are compared as lowercase letters and digits, so "J.R.R.
Tolkien" and "J. R. R. Tolkien" are one author.

On the committed fixture (book text format 2), all 83 tastes:

| Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors, with author points (before) | Share of top 10 kept (before) |
| --- | --- | --- | --- | --- | --- | --- |
| One centroid | 0.938 | 0.886 | 0.46 | n/a | 0.88 (0.88) | 0.53 (0.51) |
| Profile | 0.971 | 0.952 | 0.60 | 0.27 | 0.82 (0.83) | 0.73 (0.70) |

What these say:

- On the semantic score alone, six of a profile's ten are by an author
  the taste already has. Books by one author are often of one kind and
  one series, so this alone does not show that the names in the text
  decide it; comparing text formats on the same books does.
- The author points then replace about three of the profile's ten
  (0.73 kept), and afterwards 0.82 of the ten are by known authors.
  The cap changes little here because the fixture's seed weights are
  small: at weight 1 the capped points are 0.85 against 0.9 before. It
  matters for a much-read author, where weight 6 gives 2.6 points
  instead of 5.4; the largest change in the table is a profile with two
  interests, 0.69 kept before and 0.75 now.
- In the one-author's-run family, 0.73 of the profile's axes are made of
  that author.

`BOOKCLERK_TASTE_EVAL_VARIANTS` names an export of the same books
embedded with several text formats: the fixture's rows, each led by the
name of its format (seven fields a row). The test then reports every
format side by side. A format without names was to be adopted when, on
both models, NDCG@10 stayed within 0.005 of format 2, new-author recall
rose and fewer of the ten were by seed authors.

Run 9 measured four formats on the same books with both models (bekko-a8m, the default, and Harrier 270m; see
[Embedding benchmarks](embedding-benchmarks.md)):
format 2 (A0); title, genres and description (A1); genres and
description alone (A2); and A1 keeping authors and series for a book
with neither genres nor description (A1-sparse). All tastes, profile,
semantic score alone:

| Model | Format | NDCG@10 | New-author recall@10 | Seed authors in top 10 |
| --- | --- | --- | --- | --- |
| bekko-a8m | A0 (format 2) | 0.960 | 0.956 | 0.63 |
| bekko-a8m | A1, A1-sparse | 0.963 | 0.955 | 0.58 |
| bekko-a8m | A2 | 0.961 | 0.960 | 0.59 |
| Harrier 270m | A0 (format 2) | 0.978 | 0.969 | 0.64 |
| Harrier 270m | A1, A1-sparse | 0.977 | 0.973 | 0.58 |
| Harrier 270m | A2 | 0.978 | 0.972 | 0.58 |

A1 and A1-sparse match here because every book of the fixture has genres
or a description. With books that have neither kept in, A1 and A2 lose
(on the default model A1 drops 0.017 NDCG@10 and 0.035 recall) and only
A1-sparse holds, so A1-sparse became text format 3. New-author recall
stays level on the default model rather than rising; the rule's other
two conditions hold on both, and the drop in seed authors is the effect
looked for. The committed fixture stays format 2 so that its guard
numbers keep comparing like with like.

### Held-out tastes about names

No setting of the profile or the ranking was chosen on these tastes, so
they test the choices rather than repeat them:

```bash
cargo test -p bookclerk-discover taste_eval::held_out_name -- --nocapture
```

| Family | Seed works |
| --- | --- |
| An author's long run | 10 books of one author's kind (an author with at least 12) and 2 of the kind by others, three draws each; the fixture has no series, so this stands in for a large series |
| One author's kind, not their other kinds | 2 or 3 books of one kind by an author who also wrote books of another kind, and 3 of the kind by others |

Beside the measures above, they report the share of the ten that are by
a seed author but of no kind the taste is interested in: an author's
other kinds of book, reached by the name alone. The fixture's kinds are
broad, so "another kind" is often a neighbor (fantasy and science
fiction, war and memoir) rather than an unrelated genre.

Profile, run 9 exports, format 2 (A0) and format 3 (A1-sparse), each
share given as semantic score alone / with today's points / with the
uncapped points before:

| Model | Taste | Format | NDCG@10 | Seed authors in top 10 | Their other kinds in top 10 |
| --- | --- | --- | --- | --- | --- |
| bekko-a8m | Long run | A0 | 0.946 | 0.78 / 1.00 / 1.00 | 0.07 / 0.21 / 0.22 |
| bekko-a8m | Long run | A1-sparse | 0.957 | 0.68 / 0.99 / 1.00 | 0.05 / 0.19 / 0.22 |
| bekko-a8m | Other kinds | A0 | 0.899 | 0.58 / 0.85 / 0.90 | 0.08 / 0.19 / 0.25 |
| bekko-a8m | Other kinds | A1-sparse | 0.910 | 0.50 / 0.86 / 0.91 | 0.06 / 0.16 / 0.21 |
| Harrier 270m | Long run | A0 | 0.976 | 0.76 / 0.96 / 0.96 | 0.03 / 0.16 / 0.17 |
| Harrier 270m | Long run | A1-sparse | 0.982 | 0.71 / 0.96 / 0.96 | 0.02 / 0.17 / 0.17 |
| Harrier 270m | Other kinds | A0 | 0.857 | 0.70 / 0.90 / 0.95 | 0.15 / 0.22 / 0.26 |
| Harrier 270m | Other kinds | A1-sparse | 0.879 | 0.58 / 0.80 / 0.85 | 0.12 / 0.18 / 0.21 |

What these say:

- Format 3 helps on held-out tastes too: NDCG@10 rises and fewer of the
  ten are by seed authors on the semantic score alone.
- The cap helps a little, but not enough: with liked-author points, a
  long run still fills nearly the whole raw ranking with its author, and
  about a fifth of the ten are that author's other kinds. Such a book
  still clears the similarity threshold, so the author's points lift it
  past better fits by other authors. The similar-taste shelf's limit of two
  by one author applies after this ranking and is not measured here.

## Cost

On one core of a cloud machine, in a test build:

| Taste | Build the profile | Score one book | Stored size (384 dimensions) |
| --- | --- | --- | --- |
| 26 seed works, 4 axes | 19 ms | 9 µs | About 16 KB |
| 38 seed works, 6 axes | 26 ms | 12 µs | About 24 KB |

Building a profile and scoring a book call no model.

## Guard rails

The test fails when, over all 71 tastes on the committed fixture:

- a book's score moves at all with the candidates on offer;
- the profile's NDCG@10 falls to that of one centroid, to 0.94, or more
  than 0.01 under the previous axes;
- more than 0.10 of books of other kinds read as similar;
- the small interest is seen no more often than with the fits added or
  with the previous axes;
- the varied row shows fewer of a taste's interests than the plain
  order, or costs more than 0.02 of NDCG;
- the same taste gives two different profile revisions.

> [!NOTE]
> The fixture is one model and one seeded library, and kinds come from
> store genre lines. The measures compare methods; they are not a
> measure of how well real people like their shelves.
