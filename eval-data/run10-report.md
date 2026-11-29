# Taste profile run 10 (PR #1431 at 220508e5)

Measured on Astraeus on 2026-11-29 at `220508e54ef825cf536ebf6155e4990dff9a69b8`
(claude/project-thread-xbkxee). The build is a debug build with `@embedder/bekko-a8m` (revision
a5588897). It uses a throwaway worktree, target dir and files dir, with the fuller demo seed
(22 library books, 4 branch books and Sam's 4 wishes). No store accounts were used and nothing was
acquired.

The only build change was `CXXFLAGS="-include cstdint"`, which GCC 16 needs for
`third_party/sentencepiece-lite`. No product code was changed.

The members are the same as in run 8:

| Member | Role | Taste |
| --- | --- | --- |
| Sam (user 1) | member | His own taste |
| Visitor (user 2) | owner | The same 12 wishes as before: 6 WW2, 3 mystery, 3 SF |
| Scope tester (user 3) | member | Holds nothing; scope "exclude author Brandon Sanderson"; household taste |

Raw answers are in `run10/`.

## Timings

| Measure | Time |
| --- | --- |
| Daemon start to `/health` | 4 s |
| Library embedded (first embed job) | about 10 s |
| Sam's first taste stored (no profile yet, library not embedded) | 18 s |
| Reference corpus: 64 vectors at 36 s, all 192 at 37 s | about 1 s |
| **Sam's first profile, `25615d98874f3617`, calibrated** | **37 s** |
| Household profile `3f15495799d90112`, calibrated | 65 s |
| Taste and profile build | Not logged on its own. It happens inside `discover_candidates`, whose 12 jobs took 1.6 / 10.1 / 23.6 s (min / median / max) including store fetches; the profile appeared about 1 s after the reference corpus |
| Radar | 27–40 ms per call (4 ms for the operator's empty answer) |
| `GET /api/discover/taste` | 38–54 ms |

**Log:** 0 ERROR lines. 12 `slow response` WARN lines, all store-bound: `POST /api/wishlist` 2.0–5.2 s and `GET /api/discover/search` 2.0–5.2 s. No warnings about tastes, profiles or embeddings.

## 3a. `GET /api/discover/taste`

| Subject | State | Revision | up_to_date | Calibrated | library_prior | uses_library | Unplaced | Axes |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Sam | ready | 25615d98874f3617 | true | true | on | false | 3 | 4 |
| Visitor (12 wishes) | ready | 8175f73b2a8742c6 | true | true | on | true | 0 | 6 |
| User 3 | ready | 3f15495799d90112 | true | true | on | true | 0 | 4 |
| Operator | no_taste | – | true | false | on | false | 0 | 0 |

User 3's revision equals the household revision.

### Sam

| Axis | Strength | Confidence | Works (weight) |
| --- | --- | --- | --- |
| ax_90cf238671 Historical Fiction | 0.959 | 0.772 | James, The Women (1.5, wished); Crawdads, The Book Thief, All the Light, Tomorrow and Tomorrow and Tomorrow, Pachinko, Lessons in Chemistry, Midnight Library (0.5, held) |
| ax_efcb24f3ea Fantasy | 1.000 | 0.725 | Iron Flame, Wind and Truth (1.5); Mistborn ×2, **Ender's Game**, **Dune** (also near Hard SF), The Way of Kings (0.5) |
| ax_54f873721a Mystery | 0.798 | 0.667 | Silent Patient, And Then There Were None, Gone Girl, Dragon Tattoo (0.5) |
| ax_4696cfaa8a Hard Science Fiction | 0.798 | 0.600 | The Martian, Children of Time, Project Hail Mary (0.5) |

Unplaced: Atomic Habits, Born a Crime, Sapiens.

### Visitor (12 wishes)

| Axis | Strength | Confidence | Works (weight) |
| --- | --- | --- | --- |
| ax_ab8f8e01e2 World War II | 1.000 | 0.768 | the 6 WW2 wishes (1.5); **Sapiens**, All the Light (0.25) |
| ax_40db19c863 Science Fiction & Fantasy | 0.778 | 0.701 | Leviathan Wakes; Hyperion (also near Fantasy); Red Rising (also near Fantasy) (1.5); The Martian; Ender's Game and Dune (both also near Fantasy); Children of Time; Project Hail Mary (0.25) |
| ax_3a2a6303b6 Mystery, Thriller & Suspense | 0.778 | 0.701 | Orient Express, Thursday Murder Club, No. 1 Ladies' (1.5); Crawdads, Silent Patient, And Then There Were None, Gone Girl, Dragon Tattoo (0.25) |
| ax_cbbf6cc4d5 Fiction - Literary | 0.459 | 0.750 | 6 household books (0.25) |
| ax_7e92f6d22a Fantasy | 0.459 | 0.714 | The Hobbit, Mistborn ×2, Fourth Wing (also near SF&F), The Way of Kings (0.25) |
| ax_152877b8c1 **San Francisco Chronicle** | 0.459 | 0.600 | Atomic Habits, Born a Crime, Educated (0.25) |

### User 3 (household)

| Axis | Strength | Confidence | Works (weight, all `household`) |
| --- | --- | --- | --- |
| ax_90cf238671 Historical Fiction | 0.984 | 0.790 | James, The Women (1.5); 8 library books (0.5) |
| ax_efcb24f3ea Fantasy | 1.000 | 0.772 | Iron Flame, Wind and Truth (1.5); The Hobbit, Mistborn ×2, Fourth Wing, **Ender's Game**, **Dune**, The Way of Kings (0.5) |
| ax_4696cfaa8a **Mystery, Thriller & Suspense** | 0.832 | 0.778 | **The Martian**, Silent Patient, And Then There Were None, Gone Girl, **Children of Time**, **Project Hail Mary**, Dragon Tattoo (0.5) |
| ax_152877b8c1 Biographies & Memoirs | 0.832 | 0.667 | Atomic Habits, Born a Crime, Sapiens, Educated (0.5) |

The scope hides the Sanderson books: the page lists only the visible works, while `books` still counts all of them.

## 3b. "Similar to your books and wishes"

Each title's best axis comes from the radar on the title's own candidate text.

**Sam: the first 10 cover 2 of 4 axes (Fantasy, Mystery).**

| # | Title | Similarity | Best axis (fit) |
| --- | --- | --- | --- |
| 1 | The Alloy of Law (Sanderson) | **none** | Fantasy 0.98 |
| 2 | Elantris | 0.80 | Fantasy 0.95 |
| 3 | The First Five Peter Andrassy Thrillers | | Mystery 0.87 |
| 4 | The Dark Heart | | Mystery 0.83 |
| 5 | **The Girls He Adored – Abridged** | | Mystery 0.82 |
| 6 | The Devil You Know | | Mystery 0.82 |
| 7 | Kate Jones Thrillers Vol. 1 | | Mystery 0.77 |
| 8 | The Girl Who Played with Fire | | Mystery 0.77 |
| 9 | The Ava Martinez Thrillers | | Mystery 0.75 |
| 10 | The Tenant | | Mystery 0.75 |

Then Trust No One and The Sanctuary (Mystery). Historical Fiction and Hard SF don't appear in the top 12.

**Visitor: the first 10 cover 2 of 6 axes (World War II, Mystery).**

| # | Title | Best axis (fit) |
| --- | --- | --- |
| 1 | Fierce Valor | WW2 0.96 |
| 2 | Parachute Infantry | WW2 0.94 |
| 3 | Easy Company Soldier | WW2 0.94 |
| 4 | Classic Cambridge Murder Mysteries | Mystery 1.00 |
| 5 | A Deadly Confession (**Costello**) | Mystery 1.00 |
| 6 | Listen for the Lie | Mystery 0.97 |
| 7 | Snowblind (**Costello**) | Mystery 0.97 |
| 8 | Panzer Ace | WW2 0.81 |
| 9 | The Mysterious Affair at Styles | Mystery 0.90 |
| 10 | Lock Every Door | Mystery 0.87 |

Then Partners in Crime and The Girl Who Played with Fire (Mystery). **The visitor's SF wishes don't appear in the top 12.**

**User 3: the first 10 cover 2 of 4 axes (Historical Fiction, Mystery).**

| # | Title | Best axis (fit) |
| --- | --- | --- |
| 1 | **White Oleander – Abridged** | HistFic 1.00 |
| 2 | The Immortalists | HistFic 1.00 |
| 3 | Middlesex | HistFic 0.95 |
| 4 | The Game You Played | Mystery 0.99 |
| 5 | Trust No One | Mystery 0.97 |
| 6 | A Tree Grows in Brooklyn | HistFic 0.88 |
| 7 | 10 Rules for the Perfect Murder | Mystery 0.95 |
| 8 | Ava Martinez Thrillers | Mystery 0.95 |
| 9 | Lock Every Door | Mystery 0.94 |
| 10 | The Dark | Mystery 0.94 |

Fantasy is absent: the scope hides Sanderson.

## 3c. Radar, by work id

Every book gave identical scores when asked twice, for every subject.

| Book | Sam (HistFic / Fantasy / Mystery / Hard SF) | Visitor (WW2 / SF&F / Mystery / Fic-Lit / Fantasy / SF Chronicle) | User 3 (HistFic / Fantasy / Mystery / Bio) |
| --- | --- | --- | --- |
| Project Hail Mary | 0 / 0.120 / 0.311 / **0.866** | 0 / **0.588** / 0.149 / 0 / 0 / 0 | 0 / 0.123 / **0.984** / 0 |
| Dune | 0 / **0.595** / 0 / 0.430 | 0 / **0.857** / 0 / 0 / 0.489 / 0 | 0 / **0.667** / 0.159 / 0 |
| Ender's Game | 0 / **0.505** / 0 / 0.292 | 0 / **0.734** / 0 / 0 / 0.447 / 0 | 0 / **0.546** / 0 / 0 |

The operator gets state `no_taste` and no axes.

## 3d. Run 8's issues

| Issue | Run 10 |
| --- | --- |
| Dune and Ender's Game on a fantasy axis | **Still** for Sam and user 3 (Fantasy). For Sam, Dune is now marked also near Hard SF. **Fixed for the visitor** (Science Fiction & Fantasy, also near Fantasy) |
| The library's space novels on "Mystery, Thriller & Suspense" | **Still** for the household / user 3 (The Martian, Children of Time, Project Hail Mary). Not for Sam (Hard Science Fiction) |
| Axis named with a sales claim | "million copies sold" is gone. **New:** the visitor's nonfiction axis is named **"San Francisco Chronicle"**, a reviewer. User 3's same group is "Biographies & Memoirs" |
| Similar shelf led by titles with no fit | Sam's #1, The Alloy of Law, shows **no similarity reason**, though its fit is 0.98 on Fantasy. The visitor and user 3 lead with fit |
| Duplicate or abridged editions on one shelf | **Still:** "The Girls He Adored – Abridged" (Sam), "White Oleander – Abridged" (user 3 #1), Matthew Costello ×2 (visitor), and two "Best American SF&F" anthologies (user 3 after step b) |
| `GET /api/library/works` 0 items for user 3 | **Not a product bug.** Run 8's script read `items`, but the list is under `works`. User 3 sees 23 works with every Sanderson book hidden; Sam sees 26 |

## 4. Taste choices (user 3, who has no books of their own)

| Step | Result |
| --- | --- |
| Initial | rev 3f15495799d90112, 4 axes (see 3a) |
| **a.** PATCH Mystery, Thriller & Suspense to importance `more` | 200. **Revision unchanged.** After the next ranking the similar shelf is mystery-led: Listen for the Lie, A Deadly Confession, Classic Cambridge…, Snowblind, Lock Every Door, The Immortalists, …. It had been HistFic-led (White Oleander, The Immortalists, Middlesex, …) |
| **b.** PUT exclusion, Project Hail Mary | 200. `up_to_date` false right after, **true again after 8.7 s**. New rev 3b1a896c75ff915a. Project Hail Mary is on no axis, not unplaced, and listed under `excluded`. **The axis didn't keep its id:** `ax_4696cfaa8a` is gone (its id came from Project Hail Mary, the work at its middle), the mystery group is now `ax_3a2a6303b6`, and **the importance `more` from (a) no longer applies** |
| **c.** PATCH `library_prior` off | 200. up_to_date after 6.5 s. **No axes**, `uses_library` false. Shelves: On the wishlist, Popular in History & Biography / Mystery & Thriller / Romance / Science Fiction / Self-help / Fantasy, and Picked for you on each store (starter genres). No similar shelf |
| **d.** DELETE /api/discover/taste/choices | **403 when sent without an `Origin` header** (the cross-site check on a bodiless DELETE). With `Origin`: 200, then up_to_date and ready after 11.5 s. Exclusion gone, prior on, importance usual. Rev af92c8aa960b16d9 with 6 axes, which is **not the first state's 4 axes** |

**Why (d) differs from the start:** the household changed in between, because the visitor's 12 wishes were added after user 3's first taste. A plain rebuild with no choices gives the same revision, af92c8aa960b16d9, so the reset does return to the choice-free state.

**Side effect of (b):** step (b)'s rebuild was the first to see the visitor's wishes. Its profile already has a "World War II" axis of 10 books for user 3, though only 4 nonfiction library books on it are visible to them.

**Blend weights for members with 1–4 own books:** not measured. The seed has no such member (Sam has 22, user 3 has 0, the visitor's own works are wishes).

## Findings

**What works:**
- Calibrated profiles from the first store at 37 s.
- The reference corpus takes about 1 s.
- Radar answers are identical when repeated, at about 30 ms.
- The My Taste answer is complete, with confidence and the `also near` marks.
- Importance changes the ranking without a new revision.
- An exclusion takes the work out (not unplaced) and the taste is up to date again in about 9 s.
- `library_prior` off falls back to starter-genre shelves.
- A reset equals a choice-free rebuild.
- The patron scope hides Sanderson in the library and on My Taste.

**What is wrong:**
1. **Choices are lost when an axis id changes.** Excluding the work at an axis's middle gives the axis a new id, so its importance (and a rename) stops applying.
2. **A bodiless DELETE needs `Origin`.** `DELETE /api/discover/taste/choices` without an `Origin` header answers 403. The web app likely sends one; plain API clients get a bare 403.
3. **Space novels on mystery:** the household / user 3 still puts The Martian, Children of Time and Project Hail Mary on "Mystery, Thriller & Suspense". Sam and user 3 still have Dune and Ender's Game on Fantasy.
4. **New bad name:** a reviewer's name, "San Francisco Chronicle", names the visitor's nonfiction axis.
5. **Similar shelf coverage:** the first ten cover only 2 axes for every member, so Sam's Historical Fiction and Hard SF and the visitor's SF wishes are missing.
6. **Missing reason:** Sam's #1, The Alloy of Law, has no similarity reason though its fit is 0.98.
7. **Abridged and duplicate editions** still reach the similar shelf.
8. **Stale household tastes:** a member's household taste isn't rebuilt when another member's wishes change it. User 3 only picked up the visitor's wishes at the next rebuild their own choice triggered.

**What differs from run 8:**
- "million copies sold" is gone (now "San Francisco Chronicle" or "Biographies & Memoirs").
- The visitor's Dune and Ender's Game moved to SF&F.
- The `also near` marks are new.
- The run-8 "0 works for user 3" was my script's error.
- The radar latency is about the same (27–40 ms against 18–102 ms).
