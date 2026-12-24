# Library search

The Library has one search box. A search finds books by the words in their
names and, when the library has an embedding model, by what they are about,
and lists both in one order. This page says how a query is read, how each half
scores a book and how the two scores become one.

`GET /api/library/works?q=…` answers it. The player API's search
(`/player`) uses the same order. `bookclerk library search` uses the words
alone, since the command line runs no model.

## What a query may say

No text is refused. A title pasted from anywhere is only words, whatever
punctuation it carries. A few forms mean more
(`crates/bookclerk-search/src/query.rs`):

| Form | Meaning |
| --- | --- |
| `author:herbert` | Look among the authors only. Also `narrator:`, `series:`, `title:`, `asin:` and `isbn:`. |
| `"small gods"` | These words side by side. |
| `author:"JK Rowling"` | Both. |
| `-abridged`, `NOT abridged` | Leave out books that hold the word. |
| `tolkien OR herbert` | Books that match either side. |

`OR`, `AND` and `NOT` count only in capitals. A name before a colon that is
no field is a word (`Dune: Messiah`). A query is searched by its first 32
words and 8 sides of `OR`; the rest is ignored.

## Words

The index and the query turn a name into words with the same code
(`crates/bookclerk-search/src/text.rs`), so what is stored and what is asked
for meet:

- Case and accents do not count: `Misérables` is `miserables`.
- Apostrophes are dropped: `Sorcerer's` is `sorcerers`. The word after a
  short elision is also indexed alone, so `L'Étranger` is found by
  `etranger`.
- Initials are one word: `J.K.`, `J. K.` and `JK` are all `jk`.
- The parts of a compound are also indexed as one word: `Spider-Man` is
  found by `spiderman`.
- Each word is also indexed by its English stem, so `dragons` finds
  `dragon`.

A product id or ISBN is one term, with or without hyphens.

## How words are scored

A score says how much of the query a book holds. It does not depend on how
large the library is, so it can be added to a score of another kind.

Each word of the query is worth a share of 0.9, more when fewer books hold
it. A book earns that share times how it holds the word and where:

| How | Worth |
| --- | --- |
| As typed | 1 |
| By its stem | 0.95 |
| As the start of a longer word | 0.8 |
| With one letter wrong (words of 4 letters or more) or two (8 or more) | 0.6 |

| Where | Worth |
| --- | --- |
| Title, authors, store ids | 1 |
| Series | 0.95 |
| Narrators | 0.85 |
| Subtitles, other editions' titles and episode titles | 0.8 |

A title that is the whole query, a leading article aside, earns the last 0.1.
A title that holds the words side by side earns 0.03, and shorter titles go
before longer ones that match as well.

**A misspelling is guessed at only for a word the library does not have.**
`dune` never finds *June*, and `asimof` finds Asimov.

**Every word is wanted.** A book must hold every word except the common ones
(*the*, *of*, *and* and twelve more). When no book does, the books that hold
some of the words are listed, the ones that hold the most first.

## Meaning

The free text of the query, without its fields and exclusions, is embedded
with the library's model and compared with every book's vector
([Searching by meaning](discovery.md#searching-by-meaning)). A book's
**standing** is how many standard deviations its similarity lies above the
library's mean. Books with a standing of 1 or more take part.

A query asks for names, and the model is not asked, when it holds only
fields or ids, or has an `OR`.

## The blend

`blend` in `crates/bookclerk-search/src/blend.rs` adds the two:

```text
0.6 × words  +  0.4 × min(standing / 4, 1)
```

Two rules adjust it:

- **A title that is the whole query** gets the full 0.4 for its meaning,
  whatever the model says. A name typed in full always leads.
- **When no book holds every word**, a book's word score is multiplied by
  itself. The text is then likely a description, and a word it happens to
  share with a title says little.

So a name is led by its words and a description by its meaning. A book that
does both comes before a book that does one.

Some books are not listed at all:

- **Found by meaning alone**, when some book holds every word and this one's
  standing is under 2. The query is then likely a name, and what is loosely
  like a name is noise.
- **Found by a few of the words alone**, when no book holds them all and this
  one's word score is under 0.45.
- **Found by meaning but against a condition** of the query: an excluded
  word, another author.

The function takes two lists of ids with scores and knows nothing of the
library, so a store search over a catalog with vectors can use it too.

The weights were chosen on the judged queries of the
[taste evaluation](taste-evaluation.md#the-librarys-blended-search).

## Waiting for the model

The page is ordered before it is sent, so nothing moves after it shows.

| Case | The search |
| --- | --- |
| No model on this node, or the library is not embedded with it yet | Goes by its words, and queues the embedding when a model is there |
| Some book holds every word | Waits up to 1 second for the meaning, then goes by its words |
| No book holds every word | Waits up to 15 seconds, which covers a sleeping plugin loading its model |
| The model fails or runs out of time | Goes by its words |

The model works for a search in a task of its own that holds one of two
slots, shared with store search. A search that stopped waiting leaves the
query's vector for the next one.

The cursor of a page says whether its search was blended or went by words.
Later pages keep to it: a blended search whose model is gone by page two
answers `503`, and one that went by words goes on by words.

## The index

Each node keeps its own index under `search_index_works/` in the files
folder, one document per book the library holds. The daemon's search
consumer writes a book's document again when the book changes. A new layout
version of the index makes the daemon build it again at the next start; until
the first build ends a search answers `503`.
