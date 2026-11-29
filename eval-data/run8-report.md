# Taste profile run 8 (PR #1431 at 14ab964a)

Measured on Astraeus, 2026-11-29, at `14ab964ad6385c1dd7e4c7cc36a5f4f371b55fcf`
(claude/project-thread-xbkxee). It's a debug build with
`@embedder/bekko-a8m` (revision a5588897), on a fresh files dir with the fuller demo
seed (22 library books, 4 branch books and Sam's 4 wishes). No store accounts
were used and nothing was acquired. The only build change was
`CXXFLAGS="-include cstdint"`, needed by GCC 16 for `third_party/sentencepiece-lite`.
No product code was changed.

The vectors and profiles are in `run8-vectors.json.gz`, next to this file.

## 1. Stored profiles

### Reference corpus and first profile

| Time after daemon start | Event |
| --- | --- |
| 4 s | `/health` answers |
| 9.5 s | First library embed (30 works) |
| 18 s | Sam's first taste stored, **without a profile** (the library wasn't embedded yet) |
| 36–37 s | 192 `reference` vectors written (48 at 36 s, all 192 by 37 s): **about 1 s** |
| 37 s | Sam's first stored profile, `30bd85caf0d3946f`. It was **already calibrated, not provisional** |
| 42 s | First model-ranked feed (Sam) |
| 68 s | Household profile `170c6e626e39f0f1`, calibrated |

**Sam's revision changed about 2 minutes later.** Sam's wishes Wind and Truth and Iron Flame
were embedded again about 2 min after start, when their wish text gained the series.
After the next ranking Sam's revision moved from `30bd85caf0d3946f` to `73b3659984b7f84b`.
Only the Fantasy axis changed (near 0.8232 → 0.8220), and fits moved by at most 0.009.

### Sam (user 1)

Revision `73b3659984b7f84b`, calibrated, seeds 26 of 26 with a vector.

| id | name | works | near | far | strength | own_held_out / own_expected / own_lowest | reference p50 / p75 / p90 / max |
| --- | --- | --- | --- | --- | --- | --- | --- |
| ax_90cf238671 | Historical Fiction | 9: James, The Women (wished); The Book Thief, Tomorrow and Tomorrow and Tomorrow, Crawdads, All the Light, Lessons in Chemistry, Midnight Library, Pachinko (held) | 0.7744 | 0.5947 | 0.959 | 0.682 / 0.689 / 0.588 | 0.354 / 0.425 / 0.595 / 0.749 |
| ax_efcb24f3ea | Fantasy | 7: Iron Flame, Wind and Truth (wished); The Way of Kings, **Ender's Game**, Mistborn ×2, **Dune** (held) | 0.8220 | 0.4820 | 1.0 | 0.731 / 0.740 / 0.654 | 0.296 / 0.367 / 0.482 / 0.704 |
| ax_49e0ea553e | Mystery | 4: Silent Patient, And Then There Were None, Gone Girl, Dragon Tattoo (held) | 0.8102 | 0.4808 | 0.798 | 0.652 / 0.670 / 0.547 | 0.291 / 0.376 / 0.481 / 0.618 |
| ax_63b0bdcc88 | Hard Science Fiction | 3: Children of Time, The Martian, Project Hail Mary (held) | 0.9145 | 0.4260 | 0.798 | 0.806 / 0.826 / 0.760 | 0.276 / 0.338 / 0.426 / 0.607 |

Unplaced: Sapiens, Atomic Habits, Born a Crime (0.5 each).

### Household (user 2 before wishing)

Revision `170c6e626e39f0f1`, calibrated, seeds 30 of 30. Every work's evidence is `household`.

| id | name | works | near | far | strength |
| --- | --- | --- | --- | --- | --- |
| ax_90cf238671 | Historical Fiction | 10 (Sam's 9 + Circe) | 0.7674 | 0.6080 | 0.984 |
| ax_efcb24f3ea | Fantasy | 9 (+ Fourth Wing, The Hobbit) | 0.8077 | 0.4993 | 1.0 |
| ax_63b0bdcc88 | **Mystery, Thriller & Suspense** | 7: Silent Patient, **Children of Time**, **The Martian**, And Then There Were None, Gone Girl, Dragon Tattoo, **Project Hail Mary** | 0.7640 | 0.4767 | 0.832 |
| ax_734f1425f4 | **million copies sold** | 4: Educated, Sapiens, Atomic Habits, Born a Crime | 0.7097 | 0.4374 | 0.832 |

Unplaced: none. The nonfiction axis is kept because own_expected 0.4785 is above far 0.4374.

### Visitor after the same 12 wishes (user 2, own)

Revision `2dd07847242e867f`, calibrated, seeds 38 of 38. Settled **36.7 s** after the last wish
(1 fetch, 3 rankings, 1 embed; nothing failed).

| id | name | works | near | far | strength |
| --- | --- | --- | --- | --- | --- |
| ax_542eb621c3 | World War II | 8: the 6 WW2 wishes + **Sapiens**, All the Light (0.25) | 0.8093 | 0.4138 | 1.0 |
| ax_3746304aba | Science Fiction & Fantasy | 8: Leviathan Wakes, Red Rising, Hyperion + Children of Time, The Martian, Ender's Game, Dune, Project Hail Mary | 0.8396 | 0.4673 | 0.778 |
| ax_ec62a8d100 | Mystery, Thriller & Suspense | 8: the 3 mysteries + Silent Patient, And Then There Were None, Gone Girl, Crawdads, Dragon Tattoo | 0.7798 | 0.4848 | 0.778 |
| ax_1fc2e998d2 | Fiction - Literary | 6 household books | 0.7865 | 0.5899 | 0.459 |
| ax_958682ea2a | Fantasy | 5: Fourth Wing, The Way of Kings, Mistborn ×2, The Hobbit | 0.8040 | 0.4800 | 0.459 |
| ax_734f1425f4 | million copies sold | 3: Educated, Atomic Habits, Born a Crime | 0.7769 | 0.4239 | 0.459 |

## 2. Radar

Library works were asked by `work_id`; the other probes as store titles.

| Book | Sam: HistFic / Fantasy / Mystery / Hard SF | Visitor: WW2 / SF&F / Mystery / Fic-Lit / Fantasy / million |
| --- | --- | --- |
| Project Hail Mary (work) | 0 / 0.120 / 0.311 / **0.866** | 0 / **0.588** / 0.149 / 0 / 0 / 0 |
| The Nightingale | **0.352** / 0 / 0 / 0 | **0.405** / 0 / 0 / 0 / 0 / 0 |
| The Four Winds | **0.307** / 0 / 0 / 0 | 0 / 0 / 0 / 0.018 / 0 / 0 |
| The Hero of Ages | 0 / **1.000** / 0 / 0.191 | 0 / 0.509 / 0 / 0 / **0.981** / 0 |
| The Fellowship of the Ring | 0 / **0.690** / 0 / 0.048 | 0 / 0.317 / 0 / 0 / **0.750** / 0 |
| The Thursday Murder Club | 0 / 0 / **0.476** / 0.082 | 0 / 0 / **0.965** / 0 / 0 / 0 |
| Band of Brothers | 0 / 0 / 0 / 0 | **1.000** / 0 / 0 / 0 / 0 / 0 |
| Educated (work) | 0 / 0 / 0 / 0 | 0.009 / 0 / 0 / 0 / 0 / **0.392** |
| Atomic Habits (work) | 0 / 0 / 0 / 0 | 0 everywhere |

**Repeatability:**
- **Asked twice:** identical scores for every probe, for both members.
- **After another ranking (Sam):** identical, except where the profile revision changed (see §1). Project Hail Mary's Fantasy score went 0.120 → 0.113 and Fellowship's Fantasy 0.690 → 0.699. Everything else was unchanged.

**Latency:** 18–102 ms per call. The first call for a store title is about 35 ms, and repeats are 22–28 ms.

**Atomic Habits** is a member of the visitor's "million copies sold" axis and is measured without itself, which gives 0.000.

## 3. First row of each shelf

**Sam:**

| Shelf | First row |
| --- | --- |
| On the wishlist | Wind and Truth (sim 0.91) |
| Finish these series | The Sunlit Man (no sim) |
| Because you wishlisted The Women | The Great Alone (0.74) |
| Because you wishlisted James | Heartwood (0.71) |
| Because you wishlisted Iron Flame | Threshing Day (0.71) |
| **Similar to your books and wishes** | **A Memory of Light, Robert Jordan, no sim** (narrator search Michael Kramer) |
| **Popular in Thrillers** | **The Lions of Al-Rassan** (a fantasy) |
| Popular in Fantasy | House of Rayne |
| Popular in Crime Fiction & Mysteries | The Killing Time |
| Picked for you on Audible | Preaching to the Choir |
| Picked for you on Chirp | The Hero of Ages (no sim) |
| Picked for you on GraphicAudio | Bastard of the Apocalypse 2 |
| Picked for you on Libro.fm | **Wind and Truth (4 of 5) [Dramatized] – Abridged** |

**Sam's "Similar" top 12 and smaller interests:**
1. Jordan
2. Sanderson (no sim)
3. The Immortalists (0.79)
4. Jordan (no sim)
5. White Oleander – Abridged
6. A Court of Thorns and Roses (no sim)
7. The Black Company
8. Tchaikovsky
9. Middlesex
10. Tchaikovsky
11. The Hours
12. A Trace of Crime (mystery)

His smaller interests do show: Hard SF through two Tchaikovsky titles, historical and literary through four, and mystery at #12.

**Visitor's "Similar" top 11:**
- WW2: Fierce Valor, Easy Company Soldier, Panzer Ace, Masters of the Air.
- Mystery: Classic Cambridge Murder Mysteries, two Matthew Costello titles, Listen for the Lie.
- SF: All Systems Red, The Mercy of Gods, Lords of Uncreation.

All three wish themes are represented. Matthew Costello appears twice.

## 4. Store search, meaning order

- **No model calls for the taste.** I sampled the embedder guest's CPU ticks around each call. The first default-rank search of a query costs 2–5 ticks (the query and the page's short texts). The repeat, the same query as Sam, and `rank=store` each cost **0 ticks**.
- **The taste never moved anything.** For all 8 queries, the visitor's and Sam's default-rank orders are **identical through 20 results**, so taste broke no tie here. Either no two results had equal rank sums, or the results had no stored candidate vector to give a fit.
- The default order differs from `rank=store` as intended.

## 5. Patron scope

**Sam can't be used for this:** his scope never hides books he holds on his own accounts (`WorkScope.owner`).

**Test member:** I created a Member, "Scope tester" (user 3), who holds nothing, with the scope "exclude author Brandon Sanderson". Their household profile is `12c5da053ba6ce3a`, 6 axes.

| Request | Result |
| --- | --- |
| GET The Way of Kings | **404** |
| Radar by `work_id` for The Way of Kings | **404** |
| Radar for The Hero of Ages | Fantasy 1.000, books 7, examples Fourth Wing and The Hobbit. **No hidden title named**, and only 2 examples are shown |
| Radar for The Fellowship of the Ring | Fantasy 0.784, examples Fourth Wing and The Hobbit. No hidden title |

Scores and book counts aren't affected by the scope.

**Oddity:** user 3's `GET /api/library/works` returned **0 items**.

## 6. What reads wrong

1. **Books on an axis of another kind:**
   - Dune and Ender's Game on Fantasy (Sam, household).
   - The Martian, Children of Time and Project Hail Mary on the household's "Mystery, Thriller & Suspense". The axis id `ax_63b0bdcc88` is the same as Sam's "Hard Science Fiction", with another name.
   - Sapiens on the visitor's World War II.
2. **Names:**
   - "million copies sold" (household and visitor) is a marketing phrase.
   - "Fiction - Literary" is a store category path.
3. **"Similar to your books and wishes" leads with no-similarity items:** A Memory of Light and The Alloy of Law (Sam), The Bands of Mourning (household). These come from author and narrator boosts, not from fit.
4. **Shelf contents:**
   - "Popular in Thrillers" leads with a fantasy (The Lions of Al-Rassan).
   - Libro.fm's first row is an abridged dramatized part of Sam's own wish.
   - Abridged editions appear on "Similar".
   - The GraphicAudio first row is unrelated (Archie, Blood and Ash).
5. **Log:** 0 ERROR lines in the daemon log, and no failed jobs.

## 7. Timings

| Measure | Time |
| --- | --- |
| Daemon start to health | 4 s |
| Daemon start to first calibrated profile | 37 s |
| Daemon start to first model-ranked feed | 42 s |
| Visitor sign-in to shelves ready | not measured this run |
| 12 wishes to settled | 36.7 s |
| Radar latency | 18–102 ms |
| Search, first call | 0.9–2.3 s |
