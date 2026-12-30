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
- 192 invented books, eight for each of 24 kinds, as the model reads
  them (`crates/bookclerk-discover/src/testdata/reference_corpus.tsv`).
  Installs once embedded these to measure scales against. They are a
  baseline here and nothing an install uses
  ([Scales without a background](#scales-without-a-background)).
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
| Given an axis | The share of tastes whose profile has an axis at all. Without one a ranking gives no similarity points |

## The methods

- **One centroid**: the cosine to the mean of all seed works.
- **Previous axes**: the axes as they were scored before the shared
  profile. A fit of 1 is the axis's own works, a fit of 0 the cosine
  that three quarters of the candidates on offer stay under, and the
  fits add up (the best in full, the second at half, the third at a
  quarter).
- **Profile**: the stored profile as shipped, its scales measured from
  the seed works alone. A book scores as its best axis: its fit times
  the axis's pull.
- **Profile, fits added** and **profile, best + 0.15 of second**: the
  same profile with two other ways to make one score, for comparison.
- **Profile, row shared by interest**: the profile's order with the ten
  shared out between interests by their weight, as the "Similar to your
  books and wishes" shelf and the store shelves share their rows
  ([Sharing a row](#sharing-a-row)).
- **Profile, plain cosine to the nearest axis**: the profile's axes with
  no scale at all. It gives an order and no point that means "similar".
- **Background of the invented corpus**, **of real books of every kind**
  and **of real books of the taste's kinds**: the same profile with a
  fit of 0 set where 90% of a background of 192 books stays under,
  instead of from the seed works. The real books are drawn from the
  fixture by a hash of their ids, never a seed work and at most two by
  one author. Those of the taste's kinds stand for the library of a
  household with one taste.

## Results

All 71 tastes, reduced vectors (what the test prints):

| Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| One centroid | 0.917 | 0.933 | 0.89 | 0.58 | 0.76 | 0.000 | n/a | n/a |
| Previous axes | 0.942 | 0.954 | 0.81 | 0.54 | 0.80 | 0.192 | 0.70 | 0.04 |
| Profile | 0.954 | 0.965 | 0.91 | 0.92 | 0.75 | 0.000 | 0.55 | 0.05 |
| Profile, fits added | 0.958 | 0.968 | 0.89 | 0.83 | 0.75 | 0.000 | 0.55 | 0.05 |
| Profile, best + 0.15 of second | 0.956 | 0.967 | 0.89 | 0.88 | 0.75 | 0.000 | 0.55 | 0.05 |
| Profile, row shared by interest | 0.956 | 0.967 | 1.00 | 1.00 | 0.76 | 0.000 | 0.55 | 0.05 |
| Profile, plain cosine to the nearest axis | 0.942 | 0.955 | 0.82 | 0.75 | 0.82 | 0.000 | n/a | n/a |
| Background of the invented corpus | 0.958 | 0.967 | 0.86 | 0.75 | 0.78 | 0.000 | 0.77 | 0.07 |
| Background of real books, every kind | 0.958 | 0.967 | 0.81 | 0.54 | 0.79 | 0.000 | 0.45 | 0.10 |
| Background of real books, the taste's kinds | 0.914 | 0.932 | 0.77 | 0.42 | 0.79 | 0.000 | 0.29 | 0.15 |

The profile rows are of fine interests ([Other groupings](#other-groupings))
on scales whose sibling interests do not set each other's lower end
([Where a scale ends](#where-a-scale-ends)). The six axes they replaced
measured NDCG@10 0.965, with 0.53 of the taste's own kinds and 0.03 of
other kinds reading as similar and a small interest seen 0.88 of the
time.

With the model's full vectors the profile reaches NDCG 0.971 against
0.966 for the previous axes and 0.948 for one centroid, with the small
interest in the ten for 0.83 of the cases against 0.54 and 0.58.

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
- **Variety costs little.** Sharing the row between interests shows 0.95
  of a taste's interests against 0.90 for 0.002 of NDCG. It is used on
  the shelf that is about the taste as a whole, not in the score.
- **A taste with no leaning has no good answer.** With one work of each
  kind every method is poor (NDCG 0.72 to 0.80).

## Scales without a background

Until November 2026 an install embedded the 192 invented books once for
each model and measured every axis against them. That cost a model call
at startup, stored vectors nobody ranks, and a second build of every
taste once they were embedded. The harness measured what is lost
without them, on three exports: the committed fixture, the same run
with the model's full 384 dimensions, and the same books embedded by a
second model (Harrier 270M, 4-bit), which Bookclerk no longer offers.

| Export | Scale | NDCG@10 | Small interest in top 10 | Similar: own kind | Similar: other kind | Given an axis |
| --- | --- | --- | --- | --- | --- | --- |
| Committed (128 dimensions) | Seed works alone | 0.967 | 0.88 | 0.41 | 0.01 | 1.00 |
| | Invented corpus | 0.967 | 0.75 | 0.76 | 0.07 | 0.97 |
| | Real books, every kind | 0.964 | 0.58 | 0.44 | 0.10 | 0.90 |
| | Real books, the taste's kinds | 0.928 | 0.46 | 0.31 | 0.17 | 0.80 |
| | No scale (plain cosine) | 0.957 | 0.75 | n/a | n/a | 1.00 |
| Full vectors (384 dimensions) | Seed works alone | 0.971 | 0.83 | 0.32 | 0.01 | 1.00 |
| | Invented corpus | 0.975 | 0.71 | 0.74 | 0.06 | 0.97 |
| | Real books, every kind | 0.973 | 0.54 | 0.42 | 0.09 | 0.90 |
| | Real books, the taste's kinds | 0.939 | 0.50 | 0.28 | 0.14 | 0.83 |
| | No scale (plain cosine) | 0.963 | 0.71 | n/a | n/a | 1.00 |
| Second model | Seed works alone | 0.981 | 0.83 | 0.62 | 0.13 | 1.00 |
| | Invented corpus | 0.977 | 0.78 | 0.80 | 0.10 | 0.99 |
| | Real books, every kind | 0.978 | 0.61 | 0.42 | 0.10 | 0.91 |
| | Real books, the taste's kinds | 0.950 | 0.39 | 0.33 | 0.25 | 0.75 |
| | No scale (plain cosine) | 0.980 | 0.83 | n/a | n/a | 1.00 |

What the numbers say:

- **The order needs no background.** Measured from the seed works
  alone, NDCG is within 0.004 of the invented corpus on every export,
  and the small interest is seen more often.
- **"Similar" becomes stricter.** Fewer books of the taste's own kinds
  pass 0.25 (0.41 against 0.76 on the committed fixture), and hardly
  any of another kind do (0.01 against 0.07). A reason line is shown
  less often and is wrong less often.
- **The band is a number in cosines, so it follows the model.** On the
  second model, whose cosines sit closer together, 0.13 of books of
  other kinds read as similar against 0.10 with the corpus. Neither
  passes the 0.10 guard rail there.
- **A background of real books follows what the books happen to be.**
  Drawn from every kind it orders as well and shows the small interest
  less often. Drawn from the taste's own kinds, as the library of a
  household with one taste is, it drops axes (0.80 of tastes keep one)
  and orders worse than the one centroid. A library's own books are
  therefore not used as a background.

The scale that ships (calibration 3) sets a fit of 0 at the higher of
two points: the upper end (the 90% point) of where the works of the
taste's other interests sit, and 0.20 below halfway between the axis's
own works and where a further book of its kind is expected. Calibration
2 used 0.20 below the axis's own works instead. Other widths, on the
committed fixture:

| A fit of 0 | NDCG@10 | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- |
| The mean of the other interests' works, no limit | 0.960 | 0.72 | 0.18 |
| Their 90% point, no limit | 0.963 | 0.59 | 0.09 |
| Their 90% point, at most 0.15 below | 0.964 | 0.33 | 0.01 |
| At most 0.20 below (calibration 2) | 0.967 | 0.41 | 0.01 |
| 0.20 below halfway to the expected further book (calibration 3, shipped) | 0.965 | 0.53 | 0.03 |
| At most 0.25 below | 0.965 | 0.49 | 0.03 |
| At most 0.30 below | 0.965 | 0.56 | 0.03 |
| At most half of what the axis's works lack to a cosine of 1 | 0.959 | 0.17 | 0.00 |

With no limit, three interests far apart made 0.43 of books of other
kinds read as similar. A width taken from the axis's own closeness,
which would follow the model, was too narrow and ordered worse.

> [!NOTE]
> Without a background every group of seed works is an axis. The corpus
> also dropped groups whose works were no more alike than unrelated
> books, which left 0.03 of tastes on the committed fixture with no
> axis. A rule from the
> works' own held-out closeness dropped nothing on real vectors and was
> left out.

## Choices the harness decided

Each was measured on the full vectors over the same 71 tastes.

| Choice | Tried | NDCG@10 | Outcome |
| --- | --- | --- | --- |
| A fit of 1 | Where a further book of the kind would sit (each work measured with itself left out), fits added | 0.904 | Rejected: two or three works set the bar so low that much of the catalog was a full fit, and 0.17 of books of other kinds read as similar |
| A fit of 1 | Where the axis's works sit with themselves counted | 0.963 to 0.971 | Kept |
| A fit of 0 | The cosine 85% of the invented corpus stays under | 0.960 | Rejected for 90% |
| A fit of 0 | 90% of it | 0.971 | Superseded: measured from the seed works since ([Scales without a background](#scales-without-a-background)) |
| A fit of 0 | 93% of it | 0.973 | Rejected: fewer of the taste's own kinds read as similar (0.65 against 0.73) |
| One score | Fits added (1, 0.5, 0.25) | 0.970 | Rejected: the small interest in the ten for 0.58 of cases |
| One score | Best axis | 0.971 | Kept: 0.75 to 0.83 |
| One score | Best + 0.15 of the second | 0.971 | Rejected: 0.67 to 0.75, nothing gained |
| What a ranking multiplies a fit by | The axis's strength | 0.971 | Rejected: three wishes took the row from ten library books (0.977 for that family) |
| What a ranking multiplies a fit by | Nothing | 0.973 | Rejected: the small interest in the ten for 0.62 of cases |
| What a ranking multiplies a fit by | Half, and half of the strength (the pull) | 0.975 | Kept: 1.000 for that family |
| What a ranking multiplies a fit by | The strength by summed weight, alone or mixed in | 0.966 to 0.973 | Rejected: less stable (0.68 to 0.73) |
| A varied row: what a book must reach to pass a better one | Any fit above 0.25 | 0.962 | Rejected: a taste of one interest lost places to weaker books |
| A varied row: what a book must reach to pass a better one | 85% of the better book's score | 0.968 | Superseded: a row is shared out by weight ([Sharing a row](#sharing-a-row)) |
| A fit of 0 from the seed works | At most 0.20 below the works' own place | 0.967 (128 dimensions) | Superseded: only 0.41 of books of the taste's kinds read as similar, so most books of a liked kind showed no fit on the radar |
| A fit of 0 from the seed works | At most 0.20 below halfway between the works' own place and where a further book is expected | 0.965 (128 dimensions) | Kept (calibration 3): 0.53 of the taste's kinds read as similar, 0.03 of other kinds |
| A fit of 1 | Halfway between the works' own place and where a further book is expected | 0.954 (128 dimensions) | Rejected: ordered worse than moving the lower end |
| When works are no leaning | Bars from the 75% to the 90% point, or none | 0.971 each | The scale's own 0 is used: one fewer setting, and the group of unrelated nonfiction books is left out |

## Sharing a row

A fit says how well a book matches one interest, and many books match one
fully. The order by fit alone then says little about how much of the taste
an interest is: the first row filled with whichever interests had the most
close books on offer. `taste_eval_ranking.rs` measures ways to use the
interest's share, the one the radar draws.

The tastes are uneven, as a library is: six kinds holding 40, 25, 15, 10, 6
and 4% of 40, 120 or 300 works. Half of the runs make the two smallest kinds
wishes, three times as heavy a work as the rest. The books are two exports of
real books, one labelled by broad kind and one by twenty sub-genres, each
embedded with two models. 30 tastes were drawn for each of the 24
combinations, and the first 20 places judged:

- **Own kinds**: the share of the row that is of the taste's kinds.
- **Mix**: how much of the row's mix of kinds is the taste's mix, by weight.
- **Kinds shown**: how many of the six kinds are in the row.
- **Small kinds**: how often one of the two smallest is.

| Order | Own kinds | Mix, even weights | Mix, small kinds wished for | Kinds shown | Small kinds | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| Fit times pull | 1.00 | 0.49 | 0.25 | 0.39 | 0.47 | No variety |
| One interest at most half of the row | 1.00 | 0.58 | 0.34 | 0.49 | 0.64 | Superseded |
| Score times 0.85 to 1 by share | 1.00 | 0.30 | 0.20 | 0.22 | 0.18 | Rejected: the row falls to one interest |
| Score times the share | 1.00 | 0.30 | 0.21 | 0.20 | 0.10 | Rejected, the same way |
| Shared by weight, from 85% of the best fit | 1.00 | 0.88 | 0.84 | 0.89 | 0.88 | Rejected: small tastes show fewer interests |
| **Shared by weight, from 75% of the best fit** | 1.00 | 0.91 | 0.88 | 0.93 | 0.93 | Kept |
| Shared by weight, from 65% of the best fit | 1.00 | 0.93 | 0.90 | 0.95 | 0.97 | Rejected: a little more variety for books that fit clearly worse |
| Shared by weight, from 75% after the pull | 1.00 | 0.91 | 0.88 | 0.94 | 0.94 | Rejected: see below |
| Shared by the square root of the weight, from 75% | 1.00 | 0.87 | 0.86 | 0.93 | 0.94 | Rejected: further from the taste's mix |

What the numbers say:

- **Multiplying a score by the share is the wrong use of it.** So many books
  fit fully that the smallest advantage decides every place, and the row
  becomes the largest interest alone. The share decides how many places an
  interest gets, not how well a book fits.
- **The bar is set before the pull.** A book held only in the house library
  weighs 0.25 beside a wish's 1.5, which leaves its interest a pull of 0.7.
  Judged after the pull it would never reach 75% of a wished kind's books,
  however large the interest. The weight already counts the wishes.

To run it, set the two folders of the
[grouping run](#other-groupings) and:

```bash
cargo test --release -p bookclerk-discover --lib row_orders -- --ignored --nocapture
```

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
| Seed authors in top 10, ranked with author points | The same share once the ranking's points are added: 6 per unit of semantic score above 0.25, and the liked-author points of the strongest seed author (saturating at 3), scaled by the book's fit to the profile's axes |
| Share of top 10 kept when author points are added | The books of the ten still there once the author points are added, over ten, per taste |
| The same two, uncapped points (before) | With the points the ranking used before: 0.9 per unit of weight, summed over a book's seed authors |
| Wanted kinds in top 10 with points | The share of the ten, ranked with the points, of a kind the taste is interested in |

Authors are compared as lowercase letters and digits, so "J.R.R.
Tolkien" and "J. R. R. Tolkien" are one author.

On the committed fixture (book text format 2), all 83 tastes:

| Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors, with author points (before) | Share of top 10 kept (before) |
| --- | --- | --- | --- | --- | --- | --- |
| One centroid | 0.938 | 0.886 | 0.46 | n/a | 0.88 (0.88) | 0.53 (0.51) |
| Profile | 0.970 | 0.945 | 0.58 | 0.26 | 0.71 (0.76) | 0.86 (0.78) |

What these say:

- On the semantic score alone, about six of a profile's ten are by an author
  the taste already has. Books by one author are often of one kind and
  one series, so this alone does not show that the names in the text
  decide it; comparing text formats on the same books does.
- The author points then replace about one of the profile's ten (0.86
  kept, against 0.78 with the uncapped points), and afterwards 0.71 of
  the ten are by known authors. Two changes did this: the points
  saturate (weight 6 gives at most 2.6 points instead of 5.4), and they
  follow the book's fit, so a liked author's book that fits the taste
  poorly gets few. The centroid has no axes and gets the points in
  full, as in the ranking.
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

Profile, run 9 exports, format 3 (A1-sparse). The author's other kinds
in the top 10 are given with the semantic score alone, then with three
kinds of liked-author points: uncapped (0.9 per unit of weight, summed),
capped but given in full whatever the fit, and capped and scaled by fit
(today's):

| Model | Taste | NDCG@10 | Other kinds: semantic | Uncapped | Capped | Scaled by fit | Wanted kinds in top 10: uncapped / capped / scaled |
| --- | --- | --- | --- | --- | --- | --- | --- |
| bekko-a8m | Long run | 0.949 | 0.07 | 0.22 | 0.19 | 0.07 | 0.78 / 0.81 / 0.93 |
| bekko-a8m | Other kinds | 0.903 | 0.06 | 0.18 | 0.12 | 0.06 | 0.80 / 0.86 / 0.90 |
| Harrier 270m | Long run | 0.986 | 0.02 | 0.18 | 0.16 | 0.03 | 0.82 / 0.84 / 0.97 |
| Harrier 270m | Other kinds | 0.904 | 0.11 | 0.17 | 0.15 | 0.12 | 0.82 / 0.84 / 0.87 |

Over all the other tastes, the wanted kinds in the top 10 are 0.92 /
0.93 / 0.95 on bekko-a8m and 0.95 / 0.95 / 0.97 on Harrier 270m. In a
long run, the share of the ten that are the author's own books of the
wanted kind (the next books of a series, here) is 0.72 on bekko-a8m and
0.74 on Harrier 270m with the points scaled, against 0.77 and 0.79
capped in full: about what the semantic score alone gives, since the
fixture has no series points. New-author recall reads the semantic score
alone, so the points cannot change it.

What these say:

- Format 3 helps on held-out tastes too: NDCG@10 rises against format 2
  (0.939 and 0.900 on bekko-a8m, 0.980 and 0.879 on Harrier 270m) and
  fewer of the ten are by seed authors on the semantic score alone.
- Capping the points helps a little; scaling them by fit takes the
  author's other kinds back to the semantic score's own share, and more
  of the ten are of the kinds the taste wants on every model and family.
  It costs the author's own books of the wanted kind a few places in a
  long run. In the ranking, the next book of a liked series keeps its
  own series points (at least 6, and 8 more for the next number), which the
  scaling does not touch. The similar-taste shelf's limit of two by one author
  applies after this ranking and is not measured here.

## Visits

A patron can let the books they only opened from an email or a shelf count
toward their taste (see [What suggestions led
to](../server/notifications.md#what-suggestions-led-to)). A visit is weak
evidence, and it can only happen to a book the library chose to show. So the
question was how little a visit should count.

`crates/bookclerk-discover/src/taste_eval_visits.rs` adds 1, 4 or 12 visited
books to each taste that leaves some kind out. The visits either agree with
the taste (books of its first kind) or don't (books of a kind it has nothing
of). The visited books are left out of the ranking.

| Visits | Each counts | Agreeing visits: own kinds in ten | Other visits: own kinds in ten | Other visits: visited kind in ten |
| --- | --- | --- | --- | --- |
| 1 | Nothing | 0.957 | 0.959 | 0.000 |
| 1 | 0.25, 1 together (shipped) | 0.954 | 0.957 | 0.000 |
| 1 | 0.5 | 0.963 | 0.949 | 0.006 |
| 1 | 1.5, as a wish | 0.963 | 0.809 | 0.144 |
| 4 | Nothing | 0.954 | 0.959 | 0.000 |
| 4 | 0.1 | 0.941 | 0.897 | 0.069 |
| 4 | 0.25, 0.5 together | 0.940 | 0.890 | 0.078 |
| 4 | 0.25, 1 together (shipped) | 0.949 | 0.846 | 0.134 |
| 4 | 0.5 | 0.953 | 0.759 | 0.222 |
| 4 | 1.5, as a wish | 0.963 | 0.319 | 0.665 |
| 12 | Nothing | 0.928 | 0.959 | 0.000 |
| 12 | 0.25, 1 together (shipped) | 0.925 | 0.932 | 0.041 |
| 12 | 0.25, no cap | 0.931 | 0.882 | 0.101 |
| 12 | 1.5, as a wish | 0.949 | 0.376 | 0.612 |

What it says:

- One visit changes nearly nothing. Four to books of a new kind earn it
  about one place in ten, where four wishes would take over the row.
- The cap on all visits together matters once there are many: without it,
  twelve visits take twice as many places.
- Visits that agree with a taste do not make its ten best any better. The
  use of visits is to notice a new interest, a little.
- Counting less (0.1, or a cap of 0.5) halves that notice and protects
  agreeing visits no better, so 0.25 and 1 were kept.

The test holds the shipped weights to at most 0.15 of the ten for a kind
known from visits alone.

This measures the effect on a taste, not whether patrons like the result. A
campaign's own totals (visits, wishes, starts and finishes) are reported
separately and never feed a ranking. Passing a suggestion over counts as
nothing, and rows shared between interests keep showing books nobody has
visited yet.

## Harder tastes

A third test (`harder_tastes_are_measured`) draws tastes whose wanted
books are not simply "books of the seeds' kinds", or whose seeds are
few, many or partly unwanted. It adds a conventional recall: the wanted
books among the 100 best, over all the wanted books on offer.

| Family | Cases | Seed works | Wanted | Watched |
| --- | --- | --- | --- | --- |
| Within a kind | 15 | 4 books sharing a narrower label (epic fantasy, World War II, psychological thrillers, space opera, cozy mysteries) | Other books with the label | Books of the same kind without the label |
| Wishes only | 12 | 3 wished works of one kind (1.5 each) | Books of the kind | None |
| Large household | 3 | 34 works over four kinds: 12, 10, 8 and 4 | Books of the four kinds | Books of the smallest kind |
| Low ratings dropped | 12 | 8 liked works of one kind (3.5 each) | Books of the kind | Books of the low-rated kind |
| Low ratings kept | 12 | The same 8, and 4 low-rated works of another kind kept as held books (0.5 each) | Books of the liked kind | Books of the low-rated kind |

On the committed 128-dimension fixture:

| Taste | Method | Wanted in top 10 | NDCG@10 | Recall@100 | Watched in top 10 |
| --- | --- | --- | --- | --- | --- |
| Within a kind | One centroid | 0.85 | 0.883 | 0.97 | 0.23 |
| Within a kind | Profile | 0.83 | 0.875 | 0.97 | 0.25 |
| Wishes only | One centroid | 0.94 | 0.958 | 0.84 | n/a |
| Wishes only | Profile | 0.94 | 0.958 | 0.84 | n/a |
| Large household | One centroid | 0.93 | 0.948 | 0.24 | 0.20 |
| Large household | Profile | 1.00 | 1.000 | 0.31 | 0.20 |
| Large household | Profile, row shared | 1.00 | 1.000 | 0.32 | 0.13 |
| Low ratings dropped | One centroid | 0.95 | 0.959 | 0.86 | 0.02 |
| Low ratings dropped | Profile | 0.96 | 0.969 | 0.84 | 0.02 |
| Low ratings kept | One centroid | 0.95 | 0.959 | 0.86 | 0.02 |
| Low ratings kept | Profile | 0.93 | 0.952 | 0.63 | 0.07 |

What they show:

- **Within a kind, the profile does not beat one centroid.** A quarter
  of the row is the right kind and the wrong part of it. Four works
  give one axis, so the two methods point the same way; the profile is
  slightly behind (0.875 against 0.883). The narrower label is also
  part of the text the model read, so this family flatters every
  method.
- **Three wishes rank as one centroid.** A taste that small is given no
  axis, and the harness then scores by the one centroid of the seeds,
  so the two rows are the same by construction. A ranking gives such a
  taste no similarity points from a model's vectors
  ([Discovery](discovery.md)); the row shows what the cosine alone
  would order, not what a ranking does.
- **A large household is where axes help most.** The ten best are all
  of the household's kinds, and its smallest kind (4 of 34 works) holds
  two of the ten. Recall@100 is low for every method because four kinds
  have far more than 100 books on offer.
- **Dropping a low-rated book matters once a taste has axes.** Kept as
  held books, four low-rated works form an axis of their own: their
  kind takes 7% of the row and Recall@100 of the liked kind falls from
  0.84 to 0.63. One centroid hides them, since they weigh little. A
  taste is loaded without them (`drop_disliked`), which is the first
  pair of rows.

Not measured here: the fixture has no series numbers and no language
column, so a long series is stood in for by an author's long run
([Held-out tastes about names](#held-out-tastes-about-names)) and other
languages are covered only by the search queries.

## Semantic search

Search by meaning and the taste profile read the same vectors, so the
harness measures search too (`semantic_search_is_measured`). A query is
embedded the way a search embeds one (with the model's query prefix,
when it has one) and the books are ordered by cosine to it.

The fixture (`crates/bookclerk-discover/src/testdata/search_eval_run11.tsv`)
holds the 528 books of a later measuring run as the default model
stored them, and 40 judged queries
(`crates/bookclerk-discover/src/testdata/search_queries.tsv`). Its
vectors are reduced to the 128 strongest directions of the export and
one byte a dimension; query-to-book cosines correlate 0.998 with the
model's own.

| Queries | Count | Example | Wanted |
| --- | --- | --- | --- |
| Label | 7 | "war stories" | Books of that kind |
| Paraphrase | 14 | "astronauts stranded far from Earth" | Books of that kind |
| Known item | 12 (9 on offer) | "a teacher wakes alone on a spaceship with no memory and has to save the sun" | The one book, by its title |
| Other language | 7 | The paraphrases in German, French, Spanish, Italian, Portuguese and Japanese | Books of that kind |

The baseline orders books by how many of the query's words their title,
authors and genre line hold: what a search can do with no model.

| Queries | Method | Wanted in top 10 | NDCG@10 | Mean reciprocal rank | Wanted book first |
| --- | --- | --- | --- | --- | --- |
| All (37) | By meaning | 0.85 | 0.828 | 0.85 | 0.81 |
| All (37) | By shared words | 0.31 | 0.302 | 0.40 | 0.27 |
| Label | By meaning | 1.00 | 1.000 | 1.00 | 1.00 |
| Label | By shared words | 0.67 | 0.638 | 0.64 | 0.43 |
| Paraphrase | By meaning | 0.81 | 0.827 | 0.90 | 0.86 |
| Paraphrase | By shared words | 0.41 | 0.407 | 0.54 | 0.36 |
| Known item | By meaning | 0.89 | 0.754 | 0.72 | 0.67 |
| Known item | By shared words | 0.00 | 0.000 | 0.01 | 0.00 |
| Other language | By meaning | 0.76 | 0.752 | 0.78 | 0.71 |
| Other language | By shared words | 0.13 | 0.144 | 0.36 | 0.29 |

On the full vectors, by meaning:

| Model | All: NDCG@10 | Label | Paraphrase | Known item | Other language | Known item first |
| --- | --- | --- | --- | --- | --- | --- |
| bekko-a8m (384 dimensions) | 0.826 | 1.000 | 0.834 | 0.745 | 0.743 | 0.67 |
| Harrier 270m (640 dimensions, 460 books) | 0.784 | 0.793 | 0.803 | 0.751 | 0.777 | 0.56 |

What it shows:

- **A book described without its title is on the first row** for eight
  of nine, and first for six. Shared words find none of them: the
  fixture's baseline has no descriptions to match.
- **Other languages work, less well.** Three quarters of the row is the
  right kind for a query in a language none of the books is in.
- **Harrier is weaker on a bare label.** "war stories" brings a
  biography and a summary bundle into its ten; its cosines for one
  query span 0.02 to 0.04 against 0.05 to 0.10, so near ties decide.
  It puts a book of the right kind first for every query in another
  language.
- A query takes a median of 2.1 ms to embed on the default model and
  28.5 ms on Harrier (warm, on the measuring machine). The first search
  after the embedder has been idle for a minute takes about 0.3 to
  0.4 s.

What it does not cover: how a store's own order is blended with meaning
on a store search page, the cut that decides which library books "stand
out" for a query, and filters. A book's kind is read from its genre
line, which is also part of the text the model read.

To measure another export: `BOOKCLERK_SEARCH_EVAL_FIXTURE=<file>` with
the same six-field rows (`work`, `candidate` and `query`).

### The Library's blended search

The Library's search adds up what the names, the text and the meaning of a
book say ([Library search](library-search.md#the-blend)). The same fixture
measures the blend with the code the daemon runs
(`the_librarys_blended_search_is_measured`): the books are put in a real
search index, and each query is answered from both sides.

| Measure | Result |
| --- | --- |
| Judged queries, NDCG@10 by meaning alone | 0.828 |
| Judged queries, NDCG@10 blended | 0.799 |
| Titles typed in full, the book first (528) | 0.998 |

The fixture holds no descriptions, so a book's text is its names here: the
worst case for a library, and what one without descriptions gets. The judged
queries are descriptions, so they show what the words cost.
The titles are asked with the vector of an unrelated query, the worst a
model can do, so they show what the words are for.

What it shows:

- **Words cost a description little.** Nearly all of the loss is one query
  of 37: "war stories" lifts titles that hold *war* or *stories*. The one
  book wanted by another drops from first to second.
- **A partial match of the names has to count for less.** Adding 0.2 times
  its square instead of 0.1 gives 0.793.
- **A title that is the query has to count as meant.** Without that rule
  0.991 of the titles came first: a one-word title such as *James* lost
  to a book that has the word in its title and stood out for the stray
  vector.
- The one title that is not first is led by the same dramatization
  under a name that differs only in its brackets.

### Finding a book by its description

Whether a description finds its own book was measured in December 2026 on
2,919 Open Library works with the default model (bekko-a8m) and a real
search index. The queries are not the stored text: 331 are the description
of another edition that shares few words with it, 300 are one sentence of
such a description, and 1,012 are the second half of a description when only
the first half is stored. Names were asked as 250 titles, alone and with one
word of the description or the author, and 428 titles with one letter wrong.

Each cell is the share of queries whose book came first, and in the first
ten.

| Query | Before: names and meaning | Names, text and meaning | Names and text, no model |
| --- | --- | --- | --- |
| Another edition's description | 48% / 61% | 87% / 95% | 74% / 92% |
| One sentence of it | 26% / 44% | 31% / 50% | 29% / 47% |
| An author and two words of the description | 17% / 47% | 34% / 66% | 50% / 86% |
| A title | 100% / 100% | 100% / 100% | 100% / 100% |
| A title and its author | 100% / 100% | 100% / 100% | 100% / 100% |
| A title and a word of the description | 98% / 100% | 97% / 100% | 96% / 100% |
| A title with one letter wrong | 98% / 100% | not measured | 97% / 100% |

What it shows:

- **Text and meaning find different books.** The meaning alone puts 85% of
  the other editions' descriptions first and the text alone 72%; together
  they put 87% first, and a description finds its book without a model too.
- **Each half needs a fixed scale.** Giving both scores the same spread and
  adding them put 78% of those descriptions first, and 70% of the second
  halves against 74% for the blend. For queries in another language it
  found less than half of what the meaning finds alone.
- **A standing has to count up to 8.** A book's own description stands 5 to
  8 deviations above the mean. Counting no more than 4 made it tie with
  books that are merely alike, and cost 2 of 100 descriptions their first
  place.
- **The start of a long text is enough.** Embedding the first 1,600
  characters of a description found the book as often as the average of all
  its pieces. Before, a text over 1,024 bytes was not embedded at all.
- **Quotes in a pasted text have to be words.** Read as conditions, they hid
  the right book from more than a fifth of the descriptions.

On one processor with 11,676 works a search of the index takes a median of
1.3 ms for a short query and 6 ms for a pasted description (0.8 ms and 5 ms
before), and the index takes 0.3 KB a work instead of 0.1 KB.

### What is said in a book

Whether transcripts help a description find its book was measured in
December 2026 on English audiobooks heard in sampled windows, with the model `bookclerk-a8m-1`. Half of each publisher's
description was stored and the other half asked. "Series" is the share of
queries that put a book of the right series first, "book" the share that put
the very book first. In the middle columns a random half of the books had a
transcript, averaged over 20 such halves; its overall figures count every
query. An interval is 2 to 4 points wide either way.

| Way to read the transcript | Half have one: series / book | Books without one | All have one |
| --- | --- | --- | --- |
| Not at all | 88% / 55% | 88% / 55% | 88% / 55% |
| Mean vector at length 1, spoken words at full worth | 86% / 52% | 81% / 34% | not measured |
| Mean of similarities, spoken words at full worth | 88% / 55% | 85% / 43% | 92% / 63% |
| Mean of similarities, spoken words at 0.75 | 89% / 56% | 86% / 47% | 91% / 63% |
| **Mean of similarities, spoken words at half** | 89% / 57% | 88% / 50% | 91% / 63% |
| Mean of similarities, spoken words at a quarter | 89% / 57% | 89% / 53% | 90% / 62% |
| Mean of similarities, no spoken words | 89% / 57% | 90% / 56% | 89% / 60% |

What it shows:

- **Every book transcribed is worth 3 points of series and 8 of the very
  book.** With half of them transcribed the overall gain, 1 and 2 points, is
  within the error.
- **A transcript must not be an advantage in itself.** A book with one has
  more places to match a query. With spoken words at full worth, books
  without one came first 12 points less often, and with a vector scaled back
  to length 1 as well, 22 points less often. Half worth keeps
  what the words bring once every book has some and costs the others least.
- **The first transcripts have to count for less.** With one book in ten
  transcribed, a book that has one comes first in 65% of its searches instead
  of 55%, and the overall share stays at 56%. Measuring the length of a
  recording against the transcribed books alone, instead of all books, gives
  those 72% and costs the others more: the overall share is 1 point lower.
  Fewer than one in ten was not measured.
- **Not solved**: with half of the books transcribed, a book without a
  transcript still comes first about 5 points less often than with none.
- **Rarity has to count both places together.** Counted for each place
  alone it cost up to 8 points.

The limits: publishers' texts in English, both halves of a description by one
writer, most of the books known to the model from its training, and the worth
of a spoken word picked on the queries that judge it. Books with no
description at all gain more, since a transcript is then the only text they
have.

A search takes about twice as long when every book has a sampled transcript.
On one processor with 11,676 works the index answers a few words in a median
of 5 ms instead of 3 ms and a pasted description in 16 ms instead of 8 ms.
It takes 1.9 KB a work instead of 0.3 KB, and building it again for the whole
library takes 32 seconds instead of 3.

## Whole descriptions

Text format 4 embeds a book's whole description where format 3 kept its
first 1,200 characters (see
[Vector spaces](discovery.md#vector-spaces)). It was measured in
December 2026 on 2,817 Open Library works of seven kinds (fantasy,
science fiction, mystery, historical fiction, war, memoir, romance),
embedded with two model packs. Their median description is 608
characters, and 386 run past 1,200. Three texts were compared: format 3,
the whole description left to the model (which stops at 512 tokens), and
the whole description in sentence pieces of at most 1,600 characters
whose vectors are averaged (format 4).

| Text | All 129 tastes, NDCG@10 (bekko-a8m / harrier-270m-q4) | 14 tastes of long descriptions only, interests found |
| --- | --- | --- |
| First 1,200 characters (format 3) | 0.995 / 1.000 | 0.89 / 0.89 |
| Whole, cut by the model at 512 tokens | 0.995 / 1.000 | 0.93 / 0.89 |
| Whole, in averaged pieces (format 4) | 0.994 / 1.000 | 0.93 / 0.89 |

Ranking quality did not move: on these works the kind of book is clear
from the first 1,200 characters. The pieces are kept because they are
the only text that reads the end of a long synopsis at all, and the
tastes built from long descriptions alone found more of their interests
with the default model. With fine interests
([Other groupings](#other-groupings)) the same 14 tastes found 0.96 /
0.93 of them, against 0.93 / 0.89 for format 3.

## Other groupings

`grouping_variants` in
`crates/bookclerk-discover/src/taste_eval_grouping.rs` is an ignored test
that builds taste profiles with other ways of grouping a taste's works
into axes, through the install's own scales, names and fits
([Taste axes](discovery.md#taste-axes)):

| Grouping | What it does |
| --- | --- |
| G0 six axes | Merges the 400 heaviest seed works into at most six axes, then settles: how an install grouped before G4 |
| G1 | K-means over every seed work, started from a spread of 400 |
| G2 | K-means over every seed work, started k-means++ style |
| G3 | G1, started from the axes of the previous build |
| G4 | G3 with up to 30 fine interests (2 works or more each) and 3 to 6 broad groups merged from them |
| G4E | G4 with dated evidence: a tight group of recent works that fit their axis poorly becomes a new interest |
| G4R | What an install groups by now: G4 with recency weights and the new-interest finder (`taste_interests::interests`) |

It reads fixtures of book vectors made with real models
(`crates/bookclerk-discover/scripts/taste_grouping_fixture.py` builds them from Open
Library) from the folder `BOOKCLERK_TASTE_GROUPING_DIR` names, and
writes its report where `BOOKCLERK_TASTE_GROUPING_REPORT` says (both
absolute paths):

```bash
BOOKCLERK_TASTE_GROUPING_DIR=$PWD/target/taste-grouping/out/bekko-a8m \
BOOKCLERK_TASTE_GROUPING_REPORT=$PWD/target/taste-grouping/bekko-a8m.md \
  cargo test --release -p bookclerk-discover --lib grouping_variants -- --ignored --nocapture
```

With `BOOKCLERK_TASTE_GROUPING_SUB_DIR` it also measures a sub-genre
fixture (`sub.tsv` and `sub-kinds.tsv`, built with
`TASTE_FIXTURE_SET=sub`): twenty close kinds, such as vampires beside
werewolves and time travel beside dystopias, each work listed with its
kind, and tastes of up to 5,000 seed works.

On the Open Library works (bekko-a8m / harrier-270m-q4):

| Grouping | NDCG@10 | Small interest seen | Same groups under 0.01 jitter | New kind found |
| --- | --- | --- | --- | --- |
| G0 six axes | 0.995 / 1.000 | 0.62 / 0.57 | 0.80 | 0.05 / 0.00 |
| G1 | 0.994 / 0.999 | 0.81 / 0.86 | 0.69 / 0.65 | 0.33 / 0.24 |
| G2 | 0.991 / 0.995 | 0.79 / 0.90 | 0.56 / 0.58 | 0.05 / 0.14 |
| G3 | 0.994 / 0.999 | 0.81 / 0.86 | 1.00 | 0 |
| G4 | 0.993 / 0.999 | 0.81 / 0.86 | 1.00 | 0.10 / 0.00 |
| G4E | 0.993 / 0.999 | 0.81 / 0.86 | 1.00 | 0.19 / 0.29 |

Warm starts (G3, G4) keep the same groups when vectors move, and see a
small interest more often than G0, at a cost of under 0.002 of
NDCG. At 2,000 seed works G4 keeps NDCG@10 at 1.000 / 0.974, where
G0 gives 1.000 / 0.914 and G1 and G3 give 1.000 / 0.816;
G4 builds such a profile in 380 / 680 ms on an 8-core desktop. G4E
raised no false new interests but found only 19% / 29% of real ones.

On the sub-genre fixture (7,269 works in 20 kinds), at 5,000 seed works
G4 keeps NDCG@10 at 1.000 / 1.000, where G1, G2 and G3 fall to 0.28 to
0.44 and G0 gives 1.000 / 0.979. G4 keeps the same groups
under jitter every time (G0 0.85 / 0.82), sees a small interest
0.83 / 0.87 of the time (G0 0.59 / 0.65), and builds in 709 /
1,226 ms. G4E finds 62% / 48% of new kinds with no false ones, still
short of the 80% wanted. G4 is what an install now groups by
(`taste_interests.rs`); the harness keeps its own copy of each grouping
so their numbers stay comparable.

`recency_variants`, also ignored and run the same way, compares G4 with
G4R on Run 7 and the exports. Seeds are dated in fixture order, the last
the newest. Results (bekko-a8m / harrier-270m-q4):

| Fixture | New kind found, G4R | False new interest, G4R | Interests after growth, G4 → G4R |
| --- | --- | --- | --- |
| Run 7 | 0.92 | 0.00 | — |
| Open Library | 0.95 / 1.00 | 0.05 / 0.05 | 14.9 → 19.0 / 11.0 → 15.9 |
| Sub-genres | 0.98 / 0.95 | 0.12 / 0.08 | 6.0 → 6.3 / 10.8 → 11.9 |

A new kind is found as its own interest 92% to 100% of the time, where
G4 found 0% to 10% and G4E up to 62%. G4R keeps the same groups under
jitter every time, and as the taste grows 99% to 100% of its groups keep
at least half of their works.
Looser settings of the finder (the bar at 1 in 10 of the groups' own
works) raised false new interests to 10% to 17%; a tighter gathering
(1.0 times the median tightness) found only 67% on Run 7.

`recency_variants` also measures **dated tastes**
(`taste_eval_dated.rs`): each seed work gets the purchase, listen and
wish dates a library records, and its ages come from them through the
server's own `seed_ages`, both the age by its newest signal (how much it
counts) and the first age by its oldest (when it first showed up). Each
of 40 old works in three kinds was bought over three years, half
listened to soon after; 3 newcomers of a fourth kind (or, for false
alarms, of the old kinds) follow, and each taste is built twice, warm.
The stories vary how the dates fall: 6 old works listened to again in
the last month, 30 bought on one day (an account linked), 12 undated,
newcomers that are wishes, newcomers bought the same day, and
newcomers over six months among 10 relistens. Results for G4R after
the fixes below (bekko-a8m / harrier-270m-q4):

| Fixture | New kind found and marked new | Interest of the 3 when they are of old kinds | New mark on any other interest |
| --- | --- | --- | --- |
| Run 7 | 0.75 to 0.92 | 0.00 to 0.08 | 0.00 |
| Open Library | 0.81 to 1.00 / 0.76 to 1.00 | 0.10 to 0.24 / 0.05 to 0.19 | 0.00 / 0.00 |
| Sub-genres | 0.92 to 0.98 / 0.90 to 0.95 | 0.00 to 0.07 / 0.02 to 0.13 | 0.00 / 0.00 to 0.01 |

The first dated run found three faults the ordered ages hid. The
**New** mark fell on small old interests whenever their works happened
to be among the newest 20 signals, in 30% to 86% of tastes. Relistens
hid a real new interest: with 10 old works listened to again around
newcomers spread over six months, it was found 17% to 32% of the time.
And when most works shared one purchase date, nothing was ever marked,
because tied works took the newest of their shared places. Three
changes fixed them: new interests and the mark read when a work first
showed up, so a relisten raises a work's weight without making it new;
an interest at least half of whose works the profile before already
had, outside its new interests, is not marked; and a work is among the
newest 20 only while fewer than 20 others are at least as new. The
slow arrival is now found 76% to 92% of the time.

A large dated table (held works bought over five years, 30 finished in
two kinds, 5 recent wishes in a third) checks the ranking: NDCG@10 of G4
and G4R moved between 0.79 and 1.00 with three tastes per size, in both
directions, so recency weights neither clearly help nor hurt there.

The ranking tables also give how many books read as similar (an
aggregate fit above 0.25): of the taste's own kinds and of other kinds,
and with any fit above 0.

## Where a scale ends

An axis's scale, built from the taste's own works, ends at the bottom
where the works of the taste's other interests sit. Fine interests split
one kind of book into several, and each then ended where its siblings'
works sit: books of its own kind read as unrelated. The harness's
`floors_table` compares three ends, on the sub-genre fixture (bekko-a8m /
harrier-270m-q4, all cases):

| Grouping | Scale ends | NDCG@10 | Small interest | Similar: own kinds | Similar: other kinds |
| --- | --- | --- | --- | --- | --- |
| Six axes (before) | Other interests | 1.000 / 1.000 | 0.59 / 0.65 | 0.70 / 0.74 | 0.02 / 0.12 |
| Fine interests | Other interests | 1.000 / 1.000 | 0.83 / 0.87 | 0.60 / 0.64 | 0.01 / 0.10 |
| Fine interests | Other interests, not siblings | 1.000 / 1.000 | 0.70 / 0.72 | 0.77 / 0.92 | 0.01 / 0.19 |
| Fine interests | Own band | 1.000 / 1.000 | 0.62 / 0.65 | 0.82 / 1.00 | 0.02 / 0.32 |

A sibling is an interest whose centre sits at least as close to the axis
as a further book of the axis's kind is expected to. Leaving siblings out
is what an install does (calibration 4): the taste's own kinds read as
similar more often than before on both models, at the cost of the
neighbouring sub-genres harrier-270m-q4 reads as close (0.19 of other
kinds against 0.12). A taste of eight books of one kind gains most: 0.79
/ 0.96 of its kind read as similar, against 0.28 / 0.29. The scale's own
band alone reads too much of other kinds as similar on harrier-270m-q4.

## With bookclerk-a8m-1

The tables above were measured with bekko-a8m, the model the embedder
ran until [Bookclerk's own model](../adr/own-embedding-model.md) replaced
it. The committed fixtures still hold bekko-a8m's vectors: they test the
grouping and ranking code, which does not depend on the model, and they
hold no descriptions to embed again.

To compare the models, the fixtures were rebuilt outside the repository
for both, from the same books (a description was found for 405 of the 969
rows), and the Open Library sets were embedded again. Every text went
through the plugin's code from each model's 8-bit pack, and no setting
was changed:

| | bekko-a8m | bookclerk-a8m-1 |
| --- | --- | --- |
| Rebuilt fixture, 71 tastes: NDCG@10 | 0.972 | 0.987 |
| Its own kinds / other kinds read as similar | 0.51 / 0.03 | 0.46 / 0.01 |
| Open Library, 129 tastes: NDCG@10 | 0.992 | 0.999 |
| Other kinds with any fit | 0.15 | 0.03 |
| A new interest found, 7 kinds / close kinds | 0.90 / 0.98 | 0.95 / 0.95 |
| Within one kind, 15 tastes: NDCG@10 | 0.904 | 0.854 |
| One author's kind and not their others, 9 tastes | 0.947 | 0.902 |
| 40 judged queries: NDCG@10 by meaning | 0.796 | 0.861 |
| The same, blended with words as the Library does | 0.792 | 0.845 |
| A described book in the first ten, 9 queries | 0.67 | 0.89 |
| Queries in another language, 7: NDCG@10 | 0.761 | 0.807 |

- The new model separates kinds more sharply: books of one kind stand as
  close as before (median cosine 0.47 against 0.46), books of other kinds
  further apart (0.15 against 0.29). Ranking across kinds and search gain
  from that; ranking inside one narrow kind loses a little.
- The fit floor, the grouping, the variety share and the standings search
  uses behave as before. Grouping makes fewer, steadier groups (12.9
  against 20.6 after 140 works).
- "Similar authors and series" (`LEAST_ALIKE`, 0.2) is looser: 6.4% of
  pairs of authors of different kinds pass, against 4.2%, and 82% of the
  same kind, against 64%. About 0.27 would give the old share of unrelated
  pairs; that value has not been tested and the setting is unchanged.
- On the rebuilt fixture one guard rail misses for the new model (own
  kinds read as similar, 0.46 where 0.53 is asked) and three for
  bekko-a8m, so the rebuilt fixture is not a drop-in replacement for the
  committed one.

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
- more than 0.10 of books of other kinds read as similar, or no more
  than 0.53 of the taste's own kinds do;
- the profile's NDCG@10 is more than 0.01 under the same profile
  measured against the invented corpus, more of other kinds read as
  similar, or the small interest is seen less often;
- a background of real books of the taste's kinds stops dropping axes
  or comes within 0.02 of the profile's NDCG@10 (the reason a library's
  own books are no background);
- the small interest is seen no more often than with the fits added or
  with the previous axes;
- a shared row of 20 is not at least 0.05 nearer the taste's mix than the
  plain order and the rule before it, or holds clearly fewer books of the
  taste's kinds ([Sharing a row](#sharing-a-row));
- the shared row shows fewer of a taste's interests than the plain
  order, or costs more than 0.02 of NDCG;
- the same taste gives two different profile revisions.

The search tests fail when search by meaning falls to an NDCG@10 of 0.75,
when the Library's blend is 0.03 or more under it, or when 0.99 or less of
the titles typed in full come first.

> [!NOTE]
> The fixture is one model and one seeded library, and kinds come from
> store genre lines. The measures compare methods; they are not a
> measure of how well real people like their shelves.
