# Replay plot descriptions against a staged catalog

Use this offline check to see whether a synopsis search finds a specific
work among the catalog candidates. It exercises the same text input and
packed query encoder in both runs. It excludes Discord presentation,
personalization, remote field lookups and network latency.

## Run a paired comparison

From `tools/catalog`, install the catalog dependencies and stage these files.

- `ROUTED` is the local bucket folder containing `search/routed/` for
  `PLOT_ROUTING` in [plot-search.ts](../plot-search.ts).
- `PLOTS` is the matching immutable synopsis file from
  [the catalog build](../README.md).
- `MODEL` is the packed model folder containing `model.json` and its files.
  Its manifest must match [the query Worker](../../search-words/wrangler.toml).
- Build `../search-words/build/search_words.wasm` with the
  [query Worker build instructions](../../search-words/README.md).

```sh
npm ci
npm test -- plot-eval.test.ts
node scripts/plot-eval.ts "$ROUTED" "$PLOTS" "$MODEL" ../search-words/build/search_words.wasm memory
node scripts/plot-eval.ts "$ROUTED" "$PLOTS" "$MODEL" ../search-words/build/search_words.wasm low
node scripts/plot-eval.ts "$ROUTED" "$PLOTS" "$MODEL" ../search-words/build/search_words.wasm familiar
```

The runner calls unified search twice with a limit of 25. The baseline
uses routed search. The second run also uses the pinned synopsis file.
The output includes the pin, file key, number of successful synopsis
probes, and the target's one-based ranks in fixture order. Zero means
none of the expected IDs was found. Unlisted records count as misses,
even if the title matches. `first`, `top5` and `top25` count hits at those cutoffs.
`mrr5` averages reciprocal rank across **all** prompts, assigning zero
to a miss or a rank below the first five. Compare the number of works
gained and lost separately in each set.

## What each set measures

- [Memory](book-plots-memory.json) contains 40 plot descriptions written
  from memory without consulting catalog summaries. Queries were frozen
  before inspecting results. Expected IDs were matched from normalized
  work or edition titles and credited author surnames. For a work with
  multiple verified records, the first matching ID determines its rank.
  One target could not be verified. Its empty list counts as a miss in
  both runs. Five targets also appear in the familiar set.
- [Low activity](book-plots-low.json) contains 25 newly written
  descriptions. Each target has 1–99 public entries in the November 2026
  Open Library snapshot, counting shelf entries and ratings. Those
  counts measure activity and can include several entries by one reader.
  The sample has five works apiece from broad speculative, crime,
  historical, romance and family subject groups. Selection used credited
  works in the first hexadecimal ID partition with 140–560 character
  English blurbs. We skipped entries lacking a usable plot or describing
  an adaptation. Each prompt paraphrases the source without naming the
  book, author or characters. The prompts and targets were fixed before
  replay. These are source-based clues, so the set cannot establish how
  often an independently remembered plot succeeds.
- [Familiar books](book-plots.json) is the existing 24-question tuning
  set. Record it separately. A strong score there can mask regressions
  among less frequently shelved books.

Keep expected IDs in the evaluation fixtures only. When selecting
between ranking changes, reserve a new independent set for confirmation.

## Frozen paired results

The local replay used the 42,132,697-work routing pin
`6243c5023578fa9d84da3e28e57f9db86d48b238fa618df59f62d2b07d1ac42b.193404`
and the 1,711,150-work synopsis file with SHA-256
`2383815514a2ea6fa6bf5eaad8e903a96b688398dc9bee9e442fbce4031ed8b2`.
Each cell shows the baseline followed by the supplemented catalog run.

| Set | Questions | First | Top 5 | Top 25 | MRR at 5 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Memory | 40 | 4 → 13 | 9 → 20 | 12 → 31 | 0.154 → 0.394 |
| Low activity | 25 | 1 → 2 | 1 → 3 | 1 → 4 | 0.040 → 0.090 |
| Familiar | 24 | 4 → 12 | 8 → 15 | 11 → 20 | 0.240 → 0.556 |

At five results, the memory set gained 12 targets and lost one. The
low-activity set gained two and the familiar set gained seven, each with
no losses. Only three of the 25 less frequently shelved works appeared in
the top five. Further evaluation should include more obscure titles.
