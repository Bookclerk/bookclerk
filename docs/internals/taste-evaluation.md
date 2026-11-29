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
  axis.
- **Profile, fits added** and **profile, best + 0.15 of second**: the
  same profile with two other ways to make one score, for comparison.

## Results

All 71 tastes, reduced vectors (what the test prints):

| Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| One centroid | 0.917 | 0.933 | 0.89 | 0.58 | 0.76 | 0.000 | n/a | n/a |
| Previous axes | 0.942 | 0.954 | 0.81 | 0.54 | 0.80 | 0.192 | 0.70 | 0.04 |
| Profile | 0.948 | 0.958 | 0.83 | 0.75 | 0.79 | 0.000 | 0.76 | 0.07 |
| Profile, fits added | 0.948 | 0.959 | 0.81 | 0.58 | 0.79 | 0.000 | 0.78 | 0.07 |
| Profile, best + 0.15 of second | 0.948 | 0.958 | 0.83 | 0.67 | 0.79 | 0.000 | 0.76 | 0.07 |

With the model's full vectors the profile reaches NDCG 0.971 against
0.966 for the previous axes and 0.948 for one centroid, with the small
interest in the ten for 0.75 of the cases against 0.54 and 0.58.

What the numbers say:

- **A book's score no longer depends on the other candidates.** The
  previous method moved a book's score by up to 0.19 when half of the
  candidates were taken away. The profile's does not move.
- **Ranking quality is kept.** The profile ranks as well as the previous
  axes, and better than one centroid.
- **A small interest is seen.** Scoring by the best axis puts a book of
  the smaller interest in the ten for three quarters of the cases.
  Adding the fits up does it for 0.58, no better than one centroid.
- **Light library books beside heavy wishes is the weak case.** There
  the profile's ten are less often of the taste's kinds (NDCG 0.940)
  than with the fits added (0.986), because the strong axis of wishes
  takes the whole row. Strength and fit are to be separated to address
  it.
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
| When works are no leaning | Bars from the 75% to the 90% point, or none | 0.971 each | The scale's own 0 is used: one fewer setting, and the group of unrelated nonfiction books is left out |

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
- the same taste gives two different profile revisions.

> [!NOTE]
> The fixture is one model and one seeded library, and kinds come from
> store genre lines. The measures compare methods; they are not a
> measure of how well real people like their shelves.
