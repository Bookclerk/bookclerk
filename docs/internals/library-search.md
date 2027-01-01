# Library search

The Library has one search box. A search finds books by the words in their
names, by the words of their descriptions and of what is said in them, and,
when the library has an embedding model, by their meaning, and lists all of
them in one order. This page says how a query is read, how each signal scores
a book and how the scores become one.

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
| `genre:"science fiction"` | Look in categories. Also `subject:` for subject headings and `publisher:` for publishers. |
| `language:English media:audio` | Require a language and format on the work. `en`, `eng` and `en-US` are accepted too. |
| `series:"Wheel of Time" position:1` | Require a series name and an ordinal. |
| `"small gods"` | These words side by side. |
| `author:"JK Rowling"` | Both. |
| `-abridged`, `NOT abridged` | Leave out books that hold the word. |
| `tolkien OR herbert` | Books that match either side. |

`OR`, `AND` and `NOT` count only in capitals. A name before a colon that is
no field is a word (`Dune: Messiah`). Name matching uses up to 32 words
and eight sides of `OR`.

**Pasted descriptions** of more than 32 words can still include fields and
exclusions. For instance, put `author:"Frank Herbert"` before a description
or `-abridged` after it. These conditions use the word budget first. The
remaining prose goes to the search by meaning. A condition that cannot fit
in full gives no matches. Quoted reviews, `AND`, `OR`, a dash on its own
and a word between dashes stay in the prose.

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
- Chinese, Japanese, Thai, Lao, Khmer and Burmese runs are indexed in
  overlapping character pairs. For example, `東京旅行` includes `京旅`.

A product id or ISBN is one term, with or without hyphens. A whole
identifier takes priority over an incidental title match.

The metadata belongs to the work as a whole. Search reads every series
position shown for the work and those on counted listings. A position
filter compares the complete label. For example, `position:1` leaves out
`1.5`, `position:12` leaves out `123`, and `-position:1` keeps `1.5`.
Quote a label with spaces, as in `position:"Part A-2"`. A quoted
`series:` filter also tries the name as the library stores it, dropping a
generic final “Series” from names such as “Second Series”. Exclusions
keep the full phrase.

Publisher, genre, language and format come from counted listings,
trusted editions and enrichment. Language and media filters also require
complete values after normalization. A bare word such as `English`, `eng`
or `en` also matches the English language code. The same rule applies
to exclusions. Searches in titles and other names keep the word as typed.
A language supplied for a recording or text counts even when the store
listing has none. An untrusted listing
cannot add a search alias. The public
[catalog search](../adr/global-catalog.md#search) accepts the same forms.
Its structured edition filters also check that the requested facts can
coexist on one published edition.

## Names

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
| Publishers, genres, subjects, languages, formats and positions | 0.7 |

A title that is the whole query, a leading article aside, earns the last 0.1.
A title that holds the words side by side earns 0.03, and shorter titles go
before longer ones that match as well.

**A misspelling is guessed at only for a word the library does not have**, in
a name or in a description. `dune` never finds *June*, `morlocks` finds the
book whose description names them and not *Warlocks*, and `asimof` finds
Asimov.

**Every word is wanted.** A book must hold every word except the common ones
(*the*, *of*, *and* and twelve more). When no book does, the books that hold
some of the words are listed, the ones that hold the most first.

## Descriptions and spoken words

A book's **text** is its names and its description, indexed by stem. It is a
signal of its own beside the names, so each can be weighed and measured
alone. The names are part of it because people mix the two: `weir astronaut`
is one word of an author and one of a description.

A book's **spoken words** are the words of its
[transcript](../server/media.md#transcripts) and how often each is said. They
are a field of their own, so they too can be weighed and measured alone. A
book nobody listened to has none.

A book's **text share** says how much of the query the two hold, from 0 to 1:

```text
sum over the query's stems of the larger of
    BM25(stem, text)  and  0.5 × BM25(stem, spoken words)
---------------------------------------------------------
the most BM25 could give for all of them
```

- A stem that few books hold is worth more, and so is one the text repeats
  or that stands in a short text. That is plain BM25.
- A stem in both places counts once, by the better of the two. How rare it is
  goes by the books that hold it in *either*: counted for each place alone, a
  word all the recordings say and few descriptions use looks rarer than it is.
- A spoken word is worth half. A book with a transcript has two places to
  hold a word and one without has one, so at full worth the books somebody
  listened to crowd out the others
  ([measured](taste-evaluation.md#what-is-said-in-a-book)).
- BM25 compares the length of a recording with the average over all books,
  those without one counting as empty. While few books have a transcript,
  each looks long and its words count for less, for the same reason.
- A stem that no book holds counts in the whole. One known word in a query of
  ten strange ones, such as a query in another language, is a small share.
- The common words are left out, and only the 32 rarest stems of the query
  are used. More changed nothing, and a pasted description of 200 words
  then costs no more than a sentence.

Neither has phrases, prefixes or guesses at a misspelling. A query with an
`OR` or with nothing but fields asks for names, and no text is read for it.
An excluded word leaves out books that have it in a *name*: a description
that says it in passing does not count.

## Meaning

The free text of the query, without its fields and exclusions, is embedded
with the library's model and compared with every book's vector
([Searching by meaning](discovery.md#searching-by-meaning)). A book's
**standing** is how many standard deviations its similarity lies above the
library's mean. Books with a standing of 1 or more take part.

A book whose transcript has a vector is scored by the mean of two
similarities: the query's to the book's own vector and to its transcript's.
The two vectors are not averaged into one of length 1. Such a vector stands
nearer to every query than either of the two, which would again put the books
nobody listened to behind the others. Similar books, tastes and Discover
read the book's own vector alone.

A node keeps these vectors in memory. At most every five seconds, and less
often where reading them is slow, a search looks whether a transcript's vector
was stored, or a transcript made again or forgotten, and reads them again.

Only the start of a long text is embedded, up to 1,600 characters, about
what the model reads at once.

A query asks for names, and the model is not asked, when it holds only
fields or ids, or has an `OR`.

## The blend

`blend` in `crates/bookclerk-search/src/blend.rs` first says how much a book
is **about** the query. Its text and its meaning count alike:

```text
about  =  0.5 × text share  +  0.5 × min(standing / 8, 1)
```

What the names add depends on whether some book's names hold every word.

| The query | A book's score |
| --- | --- |
| Some book's names hold every word: likely a name | `0.6 × names + 0.4 × min(standing / 4, 1)` |
| No book's names do: likely a description | `about + 0.1 × names²` |

- **A title that is the whole query** gets the full 0.4, whatever the model
  says. A name typed in full always leads.
- **Beside a name, the text only adds books.** Every book whose names hold
  the words has them in its text too, so the text cannot part them. A book
  found by its text or its meaning alone follows, with 0.4 times the better
  of the two.
- **In a description, names count for little.** A word it happens to share
  with a title says little about the book. With no meaning to go by they
  count for 0.5 instead of 0.1.
- Both halves of *about* are measured from 0 to 1 on a scale that does not
  move with the other books found. Adding two scores after giving them the
  same spread, the usual way to weigh them equally, did worse here: for a
  query in another language it made one stray word the best match there is.

Some books are not listed at all:

- **Beside a name**, a book found by its text or its meaning alone needs a
  text share of 0.4 or a standing of 2. What is loosely like a name is noise.
- **For a description**, a book needs a text share of 0.1, a standing of 1 or
  a name score of 0.45. When no meaning stands out, or none was read, every
  book the words found is listed: there is nothing better to show.
- **Against a condition** of the query: an excluded word, another author.

The function takes lists of ids with scores and knows nothing of the library,
so a store search over a catalog with vectors can use it too.

The weights were chosen on the queries of the
[taste evaluation](taste-evaluation.md#finding-a-book-by-its-description).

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

"Its words" are the names, the descriptions and the spoken words together.

The cursor of a page says whether its search was blended or went by words.
Later pages keep to it: a blended search whose model is gone by page two
answers `503`, and one that went by words goes on by words.

## The index

Each node keeps its own index under `search_index_works/` in the files
folder, one document per book the library holds. Descriptions are stored in
it as stems with their counts, without markup and without the text itself, up
to 25,600 characters a book, and spoken words the same way in a field of
their own. The daemon's search consumer writes a book's document again when
the book changes, including new descriptions, subjects, categories,
languages and transcripts
([edition events](../plugins/abi.md#edition-events)).

A transcript is a file on the destination that holds the audio, which another
node may not reach. The `transcribe` job therefore puts its words, each with
its count, into the library's database
([Words of a transcript](../server/media.md#words-of-a-transcript)), and every
node builds its index from there.

A new layout
version of the index makes the daemon build it again at the next start; until
the first build ends a search answers `503`.
