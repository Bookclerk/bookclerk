# Run 11: search query vectors and new book vectors

This run exports query vectors and new book vectors for the taste and search
harness of PR #1431. It only measures: no product code changed.

- **Head:** `claude/project-thread-xbkxee` at `e54db1d5`, with
  `EMBED_TEXT_FORMAT` 3 and no text-variant patch.
- **Models:** `bekko-a8m` (384 dimensions, revision
  `a5588897d5b08ecc0617e3e29ad9d5c8`) and `harrier-270m-q4` (640 dimensions,
  revision `c6113e05f8111326f6f2f59373231666`).
- **Files:** `run11-bekko-a8m.tsv.gz` and `run11-harrier-270m-q4.tsv.gz`.

## 1. Setup

I followed run 9's procedure (`run9-report.md` §3), with one run for each model:

1. A new `BOOKCLERK_FILES_DIR`, `install-platform`, the fuller demo seed and
   `library.auto_acquire = false`.
   - For Harrier, `bookclerk plugins config set embedder model
     harrier-270m-q4` ran before the daemon's first start.
2. The daemon ran on `127.0.0.1:18802`, with the operator token in its
   environment only.
   - It ran at least 180 s and had no pending or running job.
3. The visitor signed in.
4. The visitor made run 9's 12 wishes through `/api/discover/search` and
   `/api/wishlist`. All 12 matched and returned 200 in both runs.
5. I let it settle for at least 90 s until nothing was running, then exported.

There were no store accounts and nothing was acquired.

## 2. File format

Each file has six tab-separated fields per row, like
`crates/bookclerk-discover/src/taste_eval_run7.tsv`. Rows are grouped in the
order work, candidate, reference, query, seed.

| Row | Field 2 | Field 3 | Field 4 | Field 5 | Field 6 |
| --- | --- | --- | --- | --- | --- |
| `work` | work id | title | authors | genre line | vector |
| `candidate` | text hash (sha256 of the format-3 text) | title | authors | genre line | vector |
| `reference` | `ref-NNN` (corpus line, from 0) | title | empty | genre line | vector |
| `query` | query id | text | family | kind, or the title for a known-item query | vector |
| `seed` | subject (`user:1` Sam, `user:2` visitor) | work id | empty | axis name | weight |

**Vectors** are full dimension, with one signed byte per value:
round(v / max|v| × 127), written as two's-complement hex. Against the float
query vectors, the int8 cosine is at least 0.9999 for every query.

## 3. Counts

| Model | work | candidate | reference | query | seed |
| --- | --- | --- | --- | --- | --- |
| bekko-a8m | 38 | 490 | 192 | 40 | 38 |
| harrier-270m-q4 | 38 | 422 | 192 | 40 | 38 |

**Works and seeds.** Sam's profile has 26 seeds (`seeds.wanted = 26`) and the
visitor's has 12. Every seed has a vector and a genre line, and no work is
unplaced.

- Run 9 had 42 works, because Sam's profile on its head had more seeds.

| Model | Sam's axes | Visitor's axes |
| --- | --- | --- |
| bekko-a8m | Historical Fiction 9, Fantasy 7, Mystery 4, Hard Science Fiction 3, Like Atomic Habits 3 | World War II 6, Science Fiction & Fantasy 3, Mystery, Thriller & Suspense 3 |
| harrier-270m-q4 | Fantasy 7, Genre Fiction 4, Fiction - Literary 5, Perfect for Book Clubs 5, Hard Science Fiction 3, Like Atomic Habits 2 | World War II 6, Mystery, Thriller & Suspense 3, Science Fiction & Fantasy 3 |

**Candidates.** These are the two subjects' stored `discover_candidates` that
have a genre line and a stored text vector in the model's space.

- I rebuilt each candidate's format-3 `candidate_text` and matched its sha256
  to the stored vector.
- Candidates were deduplicated on normalized title, first author and genre
  line, and the first was kept.
- Some candidates have no text vector in either space (not even
  `local-hash-v1`) because they were never embedded: 94 for Bekko and 162 for
  Harrier. Many are series follow-ons, such as the Mistborn "(2 of 3)
  [Dramatized Adaptation]" parts. They are left out.

## 4. How each vector was made

**`work` and `candidate`:** the daemon's own stored vectors, read from
`embeddings` in the model's space.

**`reference`:** each line of `testdata/reference_corpus.tsv` is turned into
`embed_text` (format 3) with its title, genre line and synopsis, and no authors
or series.

- It was embedded the way `ModelEmbedder::embed_documents` embeds a book:
  - `KindPlan`: the text before `KIND_MARK` and each distinct genre line are
    embedded once, both as `AiTextRole::Document`.
  - Then `with_kind`: text/‖text‖ + kind/‖kind‖, normalized to unit length.
- The texts were trimmed as `model_text` trims them.
- Embedding used the embedder plugin's own `examples/embed` binary, built from
  the same commit with the run's downloaded model files and pinned ONNX
  Runtime.
- **Check:** I re-embedded three seed works the same way and compared them
  with the daemon's stored vectors:
  - the rebuilt text hashes equal the stored `3:<sha>` stamps;
  - the cosine is 1.000000 for all three, on both models.

**`query`:** each line's `text` column, embedded with role `Query`, one text
each, through the same `examples/embed` binary.

## 5. Query call and prefix

In the daemon, `GET /api/library/works?search=meaning` and the store-search
rerank call `ModelEmbedder::embed_query(text, deadline)`.

- That runs `self.run(&[text], AiTextRole::Query, …)`.
- The plugin maps it to `Role::Query`, and `text.rs` puts the model's
  `query_prefix` from `model.json` before the text.
- `examples/embed` with `"query": true` goes through the same plugin path. The
  revisions it answered with equal the stored spaces.

| Model | `query_prefix` | `document_prefix` | Prefix pieces |
| --- | --- | --- | --- |
| bekko-a8m | empty | empty | `<bos>` |
| harrier-270m-q4 | `Instruct: Retrieve semantically similar text\nQuery:` plus one space | empty | `<bos>` |

Bekko has no query prefix, so a query vector is the vector of the same text
embedded as a document.

## 6. Time to embed one query

The timing is warm and over the 40 queries, through the daemon as Sam:
`GET /api/library/works?q=<text>&search=meaning`.

- **First call:** `embed_query`, then ranking the library.
- **Immediate repeat:** a hit in the daemon's query cache, so ranking only.
- **Embed:** first call minus repeat.
- Five warm-up queries went first, and the embedder guest was already running.

| Model | First call median / p95 | Repeat median / p95 | **Embed median / p95** |
| --- | --- | --- | --- |
| bekko-a8m | 38.1 / 41.3 ms | 35.8 / 39.2 ms | **2.1 / 5.0 ms** |
| harrier-270m-q4 | 66.6 / 71.4 ms | 37.3 / 41.2 ms | **28.5 / 33.7 ms** |

Harrier's embed median by family: label 24.6 ms, paraphrase 28.3 ms, known item
31.0 ms, other language 28.3 ms. Bekko is about 2 ms for every family.

**Cold start (extra, one sample each).** The embedder guest exits after about
a minute idle. The next search then spawns it, loads the model and embeds the
query:

| Model | Cold call | Next new query |
| --- | --- | --- |
| bekko-a8m | 276 ms | 39 ms |
| harrier-270m-q4 | 408 ms | 67 ms |

This is a debug build of the host. The model runs in the pinned ONNX Runtime.

## 7. Ten nearest books for five queries

Cosine of the int8 query row against the int8 `work` and `candidate` rows of
the same file. References are not included. `work` is a book in Sam's library
or wished by the visitor.

### bekko-a8m

**q05** (label): war stories

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.552 | candidate | Parachute Infantry | David Kenyon Webster |
| 2 | 0.545 | work | Band of Brothers | Stephen E. Ambrose |
| 3 | 0.545 | candidate | Band of Brothers | Stephen E. Ambrose |
| 4 | 0.530 | candidate | The Victors | Stephen E. Ambrose |
| 5 | 0.528 | candidate | Midnight in the Pacific | Joseph Wheelan |
| 6 | 0.528 | candidate | Beyond Band of Brothers | Dick Winters, Cole C. Kingseed |
| 7 | 0.524 | work | Citizen Soldiers | Stephen E. Ambrose |
| 8 | 0.524 | candidate | Citizen Soldiers | Stephen E. Ambrose |
| 9 | 0.513 | candidate | Easy Company Soldier | Don Malarkey, Bob Welch |
| 10 | 0.510 | candidate | The Pacific | Hugh Ambrose |

**q10** (paraphrase): astronauts stranded far from Earth

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.359 | work | Children of Time | Adrian Tchaikovsky |
| 2 | 0.336 | work | The Martian | Andy Weir |
| 3 | 0.332 | work | Project Hail Mary | Andy Weir |
| 4 | 0.330 | work | Leviathan Wakes | James S. A. Corey |
| 5 | 0.317 | candidate | Blightfall | Brandon Sanderson, Janci Patterson |
| 6 | 0.292 | candidate | The Sunlit Man | Brandon Sanderson |
| 7 | 0.278 | candidate | The H. G. Wells Classic Science Fiction Collection | H. G. Wells |
| 8 | 0.273 | candidate | Defiant | Brandon Sanderson |
| 9 | 0.265 | candidate | Starsight | Brandon Sanderson |
| 10 | 0.265 | candidate | Nobody's Baby | Olivia Waite |

**q12** (paraphrase): a detective investigates a murder in a small town

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.471 | candidate | Murder Around the Bend | John C. Dalglish |
| 2 | 0.453 | candidate | Mycroft Holmes: Fogbank | J. S. Barnes |
| 3 | 0.444 | candidate | Close to Home: A Yorkshire Murder Mystery (DCI Harry Grimm Crime Thrillers Book 25) | David J. Gatward |
| 4 | 0.425 | candidate | Double Shot: Two John Jordan Mystery Thrillers | Michael Lister |
| 5 | 0.424 | work | Murder on the Orient Express | Agatha Christie |
| 6 | 0.416 | candidate | Sixpenny Holding | Margaret Scutt |
| 7 | 0.414 | work | The Thursday Murder Club | Richard Osman |
| 8 | 0.401 | candidate | City of Prey (An Ava Gold Mystery—Book 1) | Blake Pierce |
| 9 | 0.401 | candidate | The Harbor | Katrine Engberg |
| 10 | 0.400 | work | And Then There Were None | Agatha Christie |

**q27** (known item): a teacher wakes alone on a spaceship with no memory and has to save the sun

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.313 | work | Project Hail Mary | Andy Weir |
| 2 | 0.303 | work | Leviathan Wakes | James S. A. Corey |
| 3 | 0.296 | candidate | Defiant | Brandon Sanderson |
| 4 | 0.282 | candidate | The Best Science Fiction of the Year, Volume 3 | Neil Clarke |
| 5 | 0.267 | candidate | Vintage Science Fiction | Frank Herbert, Gerald Vance |
| 6 | 0.266 | candidate | Artificial Selection: A Near-Future Science Fiction Mystery Novel | Marianne Pickles |
| 7 | 0.263 | candidate | Return (The Invasion Chronicles—Book Four): A Science Fiction Thriller | Morgan Rice |
| 8 | 0.259 | candidate | Nobody's Baby | Olivia Waite |
| 9 | 0.258 | candidate | Starsight | Brandon Sanderson |
| 10 | 0.255 | candidate | The Sunlit Man | Brandon Sanderson |

**q39** (other language): 第二次世界大戦の前線にいた兵士たち

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.497 | work | Band of Brothers | Stephen E. Ambrose |
| 2 | 0.497 | candidate | Band of Brothers | Stephen E. Ambrose |
| 3 | 0.439 | candidate | Midnight in the Pacific | Joseph Wheelan |
| 4 | 0.425 | candidate | Easy Company Soldier | Don Malarkey, Bob Welch |
| 5 | 0.423 | candidate | Double Cross | Ben Macintyre |
| 6 | 0.416 | candidate | Beyond Band of Brothers | Dick Winters, Cole C. Kingseed |
| 7 | 0.406 | candidate | Fierce Valor | Jared Frederick, Erik Dorr |
| 8 | 0.406 | candidate | Every Man a Hero | Ray Lambert, Jim DeFelice |
| 9 | 0.405 | candidate | We Were Soldiers Once... and Young | Harold G. Moore, Joseph L. Galloway |
| 10 | 0.401 | work | Citizen Soldiers | Stephen E. Ambrose |

### harrier-270m-q4

**q05** (label): war stories

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.602 | candidate | Stephen Ambrose: The Wild Blue | PBS NewsHour |
| 2 | 0.599 | candidate | American Heritage History of World War II | C. L. Sulzberger, Stephen E. Ambrose |
| 3 | 0.593 | candidate | Fantasyland | Kurt Andersen |
| 4 | 0.588 | candidate | Women of War | Louise Morrish |
| 5 | 0.587 | candidate | Summary Bundle: Biography & History / Readtrepreneur Publishing: Includes Summary of Killing Reagan & Summary of Killing the Rising Sun | Readtrepreneur Publishing |
| 6 | 0.584 | candidate | D-Day (Abridged) | Stephen E. Ambrose |
| 7 | 0.583 | candidate | Liesel’s War | Corin Burnside |
| 8 | 0.582 | candidate | Ernest Hemingway: A short biography | Collected Authors |
| 9 | 0.582 | candidate | Midnight in the Pacific | Joseph Wheelan |
| 10 | 0.580 | candidate | Air Force Blue | Patrick Bishop |

**q10** (paraphrase): astronauts stranded far from Earth

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.492 | work | Project Hail Mary | Andy Weir |
| 2 | 0.486 | candidate | The Sunlit Man | Brandon Sanderson |
| 3 | 0.484 | work | Leviathan Wakes | James S. A. Corey |
| 4 | 0.483 | work | Hyperion | Dan Simmons |
| 5 | 0.481 | candidate | Defiant | Brandon Sanderson |
| 6 | 0.481 | work | The Martian | Andy Weir |
| 7 | 0.469 | candidate | The Best Science Fiction and Fantasy of the Year Volume 13 | Jonathan Strahan |
| 8 | 0.469 | candidate | Hammajang Luck | Makana Yamamoto |
| 9 | 0.467 | candidate | The Best Science Fiction of the Year, Volume 3 | Neil Clarke |
| 10 | 0.467 | work | Children of Time | Adrian Tchaikovsky |

**q12** (paraphrase): a detective investigates a murder in a small town

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.560 | work | Murder on the Orient Express | Agatha Christie |
| 2 | 0.553 | candidate | Dead Man’s Grave (DS Max Craigie Scottish Crime Thrillers, Book 1) | Neil Lancaster |
| 3 | 0.552 | candidate | Double Shot: Two John Jordan Mystery Thrillers | Michael Lister |
| 4 | 0.549 | candidate | Panic: An Alexander Gregory Thriller (The Alexander Gregory Thrillers Book 5) | LJ Ross |
| 5 | 0.548 | work | The Thursday Murder Club | Richard Osman |
| 6 | 0.546 | candidate | Malice Aforethought | Avree Kelly Clark |
| 7 | 0.542 | candidate | The Seaside Murders | Helena Dixon |
| 8 | 0.540 | candidate | Sixpenny Holding | Margaret Scutt |
| 9 | 0.540 | candidate | The Night Watch (DS Max Craigie Scottish Crime Thrillers, Book 3) | Neil Lancaster |
| 10 | 0.540 | candidate | The Devil You Know (DS Max Craigie Scottish Crime Thrillers, Book 5) | Neil Lancaster |

**q27** (known item): a teacher wakes alone on a spaceship with no memory and has to save the sun

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.509 | candidate | The Sunlit Man | Brandon Sanderson |
| 2 | 0.501 | work | Project Hail Mary | Andy Weir |
| 3 | 0.501 | work | Leviathan Wakes | James S. A. Corey |
| 4 | 0.483 | candidate | Defiant | Brandon Sanderson |
| 5 | 0.479 | work | The Martian | Andy Weir |
| 6 | 0.475 | candidate | Gemini's Crossing: A LitRPG Gamelit Fantasy Adventure | Arlo Adams |
| 7 | 0.473 | work | Hyperion | Dan Simmons |
| 8 | 0.471 | candidate | The Frugal Wizard’s Handbook for Surviving Medieval England | Brandon Sanderson |
| 9 | 0.468 | candidate | The Best Science Fiction of the Year, Volume 3 | Neil Clarke |
| 10 | 0.468 | candidate | The Best Science Fiction of the Year, Volume 6 | Neil Clarke |

**q39** (other language): 第二次世界大戦の前線にいた兵士たち

| # | Cosine | Row | Title | Authors |
| --- | --- | --- | --- | --- |
| 1 | 0.576 | work | Band of Brothers | Stephen E. Ambrose |
| 2 | 0.576 | candidate | Band of Brothers | Stephen E. Ambrose |
| 3 | 0.564 | candidate | Easy Company Soldier | Don Malarkey, Bob Welch |
| 4 | 0.563 | candidate | Every Man a Hero | Ray Lambert, Jim DeFelice |
| 5 | 0.561 | candidate | Panzer Ace | Richard Freiherr von Rosen, Robert Forczyk - Foreword |
| 6 | 0.551 | candidate | Beyond Band of Brothers | Dick Winters, Cole C. Kingseed |
| 7 | 0.550 | candidate | The Wild Blue | Stephen E. Ambrose |
| 8 | 0.548 | candidate | Midnight in the Pacific | Joseph Wheelan |
| 9 | 0.547 | candidate | Fierce Valor | Jared Frederick, Erik Dorr |
| 10 | 0.544 | candidate | The Wild Blue | Stephen E. Ambrose, Stephen E. Ambrose — Introduction |

## 8. What stands out

**Specific queries do well on both models.**

- Project Hail Mary is first or second for its known-item text (q27).
- Band of Brothers is first for the Japanese front-line query (q39).
- The two library mysteries are in the top 5 for q12.

**Harrier is weaker on the short label query.** For "war stories" (q05), its
top 10 includes *Fantasyland*, a short Hemingway biography and a
summary bundle. Bekko's top 10 for the same query is all World War II
soldiers' histories.

**Harrier's cosines are compressed.** Its top 10 spans only about 0.02–0.04,
compared with Bekko's 0.05–0.10. A fixed threshold would behave differently
on each model.

**Brandon Sanderson's science fiction candidates** (*The Sunlit Man*,
*Defiant*, *Starsight*) rank high for the stranded-astronaut queries on both
models. They are science fiction, so this is not a kind error. On Harrier,
*The Frugal Wizard's Handbook* and a LitRPG title also reach q27's top 10.

## 9. Differences from the brief

- **Seeds:** 38 works and 38 seed rows, not run 9's 42. This is the stored
  profiles at this head: Sam 26 seeds, the visitor 12, none unplaced.
- **Candidates:** only those with a stored text vector in the model's space
  are included. The rest were never embedded (§3).
- **How references and queries were embedded:** with the plugin's
  `examples/embed` binary, outside the daemon. This uses the same plugin code,
  model files, role and prefix, but not the daemon's AI router.
  - The book path was checked against stored vectors (cosine 1.0).
  - The query path cannot be read back from the daemon, so it relies on the
    same `Role::Query` code.
- **Query timing:** taken end to end over HTTP, as the first call minus its
  cached repeat. It is not a timer inside `embed_query`. The cold-start row is
  an extra.

No Docker volumes or images were made. The worktree, files dirs and
scratch data were removed after the export.
