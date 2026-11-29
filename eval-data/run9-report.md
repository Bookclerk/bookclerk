# Taste text formats, run 9 (PR #1431 at cf26e7d)

Measured on Astraeus, 2026-11-29, at `cf26e7de2ef95ee911a388830e9c44590ff47773`
(claude/project-thread-7wx52k: #1431's branch plus the content-and-entity
harness test). This run measures only. No product code was changed or
pushed. The only change was a local patch to `embed_text`, which was never
committed (see §2).

The variants files are next to this file:

- `run9-variants-bekko-a8m.tsv.gz`
- `run9-variants-harrier-270m-q4.tsv.gz`

## 1. Results in brief

These are the profile method, all tastes, on the joined books (§4).

| Model | Format | NDCG@10 | New-author recall@10 | Seed authors in top 10 |
| --- | --- | --- | --- | --- |
| bekko-a8m | A0 (today, format 2) | 0.960 | 0.956 | 0.63 |
| bekko-a8m | A1 (no authors, no series) | 0.963 | 0.955 | 0.58 |
| bekko-a8m | A2 (A1 and no title) | 0.961 | 0.960 | 0.59 |
| bekko-a8m | A1S (A1, authors kept on bare books) | 0.963 | 0.955 | 0.58 |
| harrier-270m-q4 | A0 | 0.978 | 0.969 | 0.64 |
| harrier-270m-q4 | A1 | 0.977 | 0.973 | 0.58 |
| harrier-270m-q4 | A2 | 0.978 | 0.972 | 0.58 |
| harrier-270m-q4 | A1S | 0.977 | 0.973 | 0.58 |

Against the adoption rule in `docs/internals/taste-evaluation.md`:

- **A2** meets all three parts on both models:
  - NDCG@10 is +0.001 (Bekko) and 0.000 (Harrier) against A0.
  - New-author recall rises by 0.004 and 0.003.
  - Seed authors in the top 10 fall by 0.04 and 0.06.
- **A1** meets them on Harrier. On Bekko, new-author recall is 0.001 lower
  than A0 (0.955 against 0.956), so the "rises" part is not met there.
- **A1S gives exactly A1's numbers on this fixture.** That's by construction.
  A1S differs from A1 only for books with neither genres nor a description.
  The run 7 fixture shape keeps only books with a genre line, so none of
  those books are in it. The vectors of every joined book are byte-identical
  between A1 and A1S (821 of 821 rows on Bekko).
  - §7 measures the bare books in a supplementary export.
  - There, A1 and A2 lose NDCG and recall, and A1S does not.

`the_profile` passes for all four formats on Bekko. On Harrier it fails for
all four, on the guard `false_similar < 0.10`. The values are A0 0.119,
A1 0.100, A2 0.127 and A1S 0.100. The printed tables are in §6.

## 2. The local patch

This patch was applied to the worktree and built into the debug binaries.
It was never committed or pushed, and the worktree was removed at the end.

- `BOOKCLERK_EVAL_TEXT_VARIANT` chooses the format.
- The genre line after `KIND_MARK` is unchanged in every format.
- The reference corpus is built through `embed_text` too (title, genres,
  synopsis; no authors). So under A2 its titles are left out as well.

Two additions beyond the brief:

- **Text log.** `BOOKCLERK_EVAL_TEXT_LOG` appends a line for each text:
  `text_hash`, then the book's own title, authors and genre line.
  - `embeddings` keys a candidate text by its hash and a work by
    `works.id` with a `2:<hash>` stamp.
  - The log is how each vector was given its title, authors and genre line.
  - Every work, text and reference vector of the model's space was mapped
    in all eight runs (0 unmapped).
- **Empty A2 texts.** Under A2, a book with neither genres nor a description
  would have an empty text, so it keeps its title instead.
  - Only books with no genre line are affected, so none of them reach the
    variants files.
  - They do reach the supplementary export in §7, where they are A1's
    title-only text.

```diff
diff --git a/crates/bookclerk-discover/src/embed.rs b/crates/bookclerk-discover/src/embed.rs
index 314103caf..558c17afd 100644
--- a/crates/bookclerk-discover/src/embed.rs
+++ b/crates/bookclerk-discover/src/embed.rs
@@ -202,22 +202,60 @@ pub fn embed_text(fields: &EmbedFields<'_>) -> String {
             .filter(|text| !text.is_empty())
             .map(str::to_string)
     };
-    let mut parts = vec![fields.title.trim().to_string()];
-    parts.extend(present(fields.authors));
-    parts.extend(present(fields.series));
-    parts.extend(present(fields.genres));
-    if let Some(description) = fields
+    // RUN9 LOCAL EVAL PATCH (never committed): text format variants.
+    let variant = std::env::var("BOOKCLERK_EVAL_TEXT_VARIANT").unwrap_or_default();
+    let description = fields
         .description
         .map(plain_description)
-        .filter(|text| !text.is_empty())
-    {
+        .filter(|text| !text.is_empty());
+    let bare = present(fields.genres).is_none() && description.is_none();
+    let (keep_title, keep_authors, keep_series) = match variant.as_str() {
+        "A1" => (true, false, false),
+        "A2" => (false, false, false),
+        "A1S" => (true, bare, false),
+        _ => (true, true, true),
+    };
+    let mut parts = Vec::new();
+    if keep_title {
+        parts.push(fields.title.trim().to_string());
+    }
+    if keep_authors {
+        parts.extend(present(fields.authors));
+    }
+    if keep_series {
+        parts.extend(present(fields.series));
+    }
+    parts.extend(present(fields.genres));
+    if let Some(description) = description {
         parts.push(description.chars().take(EMBED_DESCRIPTION_CHARS).collect());
     }
+    if parts.is_empty() {
+        // A2 on a book with neither genres nor description: nothing would
+        // be left, so the title stays.
+        eprintln!("RUN9 A2 empty text; keeping title");
+        parts.push(fields.title.trim().to_string());
+    }
     let text = parts.join("\n");
-    match present(fields.genres) {
+    let text = match present(fields.genres) {
         Some(kind) => format!("{text}{KIND_MARK}{kind}"),
         None => text,
+    };
+    // RUN9 LOCAL EVAL PATCH: log what each text hash was made from.
+    if let Ok(path) = std::env::var("BOOKCLERK_EVAL_TEXT_LOG") {
+        use std::io::Write as _;
+        let clean = |s: Option<&str>| s.unwrap_or("").replace(['\t', '\n', '\r'], " ");
+        let line = format!(
+            "{}\t{}\t{}\t{}\n",
+            text_hash(&text),
+            clean(Some(fields.title.trim())),
+            clean(fields.authors.map(str::trim)),
+            clean(fields.genres.map(str::trim)),
+        );
+        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
+            let _ = file.write_all(line.as_bytes());
+        }
     }
+    text
 }
 
 /// Splits a book's text ([`embed_text`]) from the kind that follows its
```

## 3. Setup

Each model was run once for each format, eight runs in all. Every run
had its own new `BOOKCLERK_FILES_DIR`, deleted after its export. The setup
is the same as run 8:

- A debug build with `CXXFLAGS="-include cstdint"` (and `CONFIG_SITE=/dev/null`
  for the host LAME link).
- The fuller demo seed: `bookclerk-demo-seed`, with Sam, his books, branch and
  wishlist, and the storefronts approved.
- No store accounts, nothing acquired, and `library.auto_acquire = false`.
- The daemon on `127.0.0.1:18797`, with the operator token in its
  environment only.

**Flow of each run:**

1. `cargo install-platform --skip-build`, the demo seed, then (for Harrier)
   `bookclerk plugins config set embedder model harrier-270m-q4` before the
   daemon's first start.
2. The daemon runs its normal flow until the reference corpus (192), the
   library and Sam's feed are embedded on the model. That means a
   `discover_embed` with `serving=true`, a `discover_feed` on model vectors,
   and no pending or running job. I waited at least 180 s.
3. The visitor signs in as in `tools/demo` (bootstrap, then portal redeem)
   and opens their shelves.
4. The visitor makes run 8's 12 wishes: 6 World War II books, Leviathan
   Wakes, Red Rising, Hyperion and 3 mysteries. Each is found through
   `/api/discover/search`, and the hit whose normalized title equals the
   wish is posted to `/api/wishlist` as the Discover page does.
5. The run settles: at least 90 s after the last wish, then quiet. Then I
   export, stop the daemon and delete the files dir.

**Harrier can be selected with the embedder plugin's `model` setting**
(`harrier-270m-q4`).

- Its vectors are 640-dimensional, and Bekko's are 384.
- The model files were downloaded once for each model. Later runs of the
  same model were given the same verified files, as the demo bake does.

| Model | Space revision | Dimensions |
| --- | --- | --- |
| `@embedder/bekko-a8m` | `a5588897d5b08ecc0617e3e29ad9d5c8` | 384 |
| `@embedder/harrier-270m-q4` | `c6113e05f8111326f6f2f59373231666` | 640 |

**Variants files.** Each file has one row for each joined book, in the same
order for every format. Each row is the run 7 fixture row led by the
format's name, seven fields:

- `work` / `candidate`: id, title, authors, genre line, vector.
- `reference`: id `ref-NNN` (corpus line, from 0), title, empty authors,
  genre line, vector.
- `seed`: subject, A0 work id, empty, axis name, weight.

Details:

- The id is always the A0 run's: the work id, or the A0 text hash.
- Vectors are full dimension, one signed byte a value:
  round(v / max|v| × 127), as two's-complement hex.
- Seeds come from each format's own stored profiles, `user:1` (Sam) and
  `user:2` (the visitor after the wishes). Each member gives its axis name.
  Unplaced works get the axis `(unplaced)`.

## 4. Book counts

These counts are books with a genre line (works / candidates). As in the run
7 fixture, books with no genre line are left out.

| Model | A0 | A1 | A2 | A1S | Joined (all four) |
| --- | --- | --- | --- | --- | --- |
| bekko-a8m | 42 / 711 | 42 / 664 | 42 / 675 | 42 / 736 | **42 / 587** |
| harrier-270m-q4 | 42 / 727 | 42 / 706 | 42 / 688 | 42 / 707 | **42 / 583** |

**How books were joined.** Books are joined on kind, normalized title,
normalized first author and genre line.

- Within one format, two candidate texts can share all four and differ only
  in the description. There are 2–3 such pairs in each format, and the first
  is kept.
- Every format also embedded about 900–1000 works with no genre line (store
  listings that are works) and about 170 such candidates. They are not in the
  variants files.

**Seeds.** All are kept in every format of both models: Sam 26 of 26, the
visitor 38 of 38.

| Model | Format | Sam's axes | Visitor's axes |
| --- | --- | --- | --- |
| bekko-a8m | A0 | Historical Fiction (9); Fantasy (7); Mystery (4); Hard Science Fiction (3); unplaced 3 | World War II (8); Mystery, Thriller & Suspense (8); Science Fiction & Fantasy (8); Fiction - Literary (6); Fantasy (5); San Francisco Chronicle (3) |
| bekko-a8m | A1 | Historical Fiction (9); Fantasy (7); Mystery (4); Hard Science Fiction (3); unplaced 3 | World War II (7); Mystery, Thriller & Suspense (8); Science Fiction & Fantasy (8); Fiction - Literary (7); Fantasy (5); San Francisco Chronicle (3) |
| bekko-a8m | A2 | Historical Fiction (9); Fantasy (7); Mystery (4); Hard Science Fiction (3); unplaced 3 | World War II (10); Science Fiction & Fantasy (13); Mystery, Thriller & Suspense (8); Fiction - Literary (7) |
| bekko-a8m | A1S | Historical Fiction (9); Fantasy (7); Mystery (4); Hard Science Fiction (3); unplaced 3 | World War II (7); Mystery, Thriller & Suspense (8); Science Fiction & Fantasy (8); Fiction - Literary (7); Fantasy (5); San Francisco Chronicle (3) |
| harrier-270m-q4 | A0 | Fantasy (7); Genre Fiction (4); Fiction - Literary (5); Perfect for Book Clubs (5); Hard Science Fiction (3); unplaced 2 | World War II (11); Science Fiction & Fantasy (13); Mystery, Thriller & Suspense (8); Fiction - Literary (6) |
| harrier-270m-q4 | A1 | Fantasy (7); Genre Fiction (4); Perfect for Book Clubs (5); Fiction - Literary (5); Hard Science Fiction (3); unplaced 2 | World War II (11); Science Fiction & Fantasy (13); Mystery, Thriller & Suspense (8); Fiction - Literary (6) |
| harrier-270m-q4 | A2 | Fantasy (7); Comedy & Humor (6); Historical Fiction (3); Perfect for Book Clubs (5); Hard Science Fiction (3); unplaced 2 | World War II (8); Science Fiction & Fantasy (11); Mystery, Thriller & Suspense (8); Fiction - Literary (6); San Francisco Chronicle (3); Mistborn (2) |
| harrier-270m-q4 | A1S | Fantasy (7); Genre Fiction (4); Fiction - Literary (5); Perfect for Book Clubs (5); Hard Science Fiction (3); unplaced 2 | World War II (11); Science Fiction & Fantasy (13); Mystery, Thriller & Suspense (8); Fiction - Literary (6) |

## 5. `content_and_entity_affinity_is_measured`

```text
BOOKCLERK_TASTE_EVAL_VARIANTS=<file> cargo test -p bookclerk-discover --lib taste_eval::content_and -- --nocapture
```

The test passed for both models (Bekko 102 s, Harrier 159 s). Bekko had
127 cases and Harrier 128; the cases are drawn from each fixture.

### bekko-a8m

| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors in top 10, ranked with author points | Top 10 kept when author points are added |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A0 | **All** | 127 | one centroid | 0.944 | 0.909 | 0.53 | n/a | 0.94 | 0.36 |
| A0 | **All** | 127 | profile | 0.960 | 0.956 | 0.63 | 0.26 | 0.88 | 0.55 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 0.933 | 0.33 | n/a | 1.00 | 0.20 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.57 | 0.00 | 0.97 | 0.49 |
| A0 | large and small (10 + 2) | 18 | one centroid | 0.961 | 0.933 | 0.61 | n/a | 0.97 | 0.31 |
| A0 | large and small (10 + 2) | 18 | profile | 0.961 | 0.961 | 0.64 | 0.28 | 0.87 | 0.46 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.943 | 0.906 | 0.51 | n/a | 1.00 | 0.28 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.988 | 0.994 | 0.63 | 0.43 | 0.95 | 0.48 |
| A0 | no leaning (1 work of each kind) | 3 | one centroid | 0.865 | 0.833 | 0.30 | n/a | 1.00 | 0.11 |
| A0 | no leaning (1 work of each kind) | 3 | profile | 0.944 | 1.000 | 0.90 | 0.50 | 1.00 | 0.74 |
| A0 | one author's run (6 + 2 others) | 8 | one centroid | 0.992 | 1.000 | 0.55 | n/a | 0.86 | 0.56 |
| A0 | one author's run (6 + 2 others) | 8 | profile | 0.958 | 1.000 | 0.66 | 0.67 | 0.86 | 0.63 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.937 | 0.880 | 0.74 | n/a | 1.00 | 0.33 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.875 | 0.980 | 0.86 | 0.42 | 1.00 | 0.50 |
| A0 | one interest (8 works) | 18 | one centroid | 0.950 | 0.928 | 0.58 | n/a | 0.97 | 0.42 |
| A0 | one interest (8 works) | 18 | profile | 0.943 | 0.939 | 0.64 | 0.26 | 0.87 | 0.58 |
| A0 | three interests (5 + 5 + 5) | 18 | one centroid | 0.914 | 0.878 | 0.46 | n/a | 1.00 | 0.19 |
| A0 | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 0.994 | 0.67 | 0.24 | 1.00 | 0.37 |
| A0 | tiny (2 works) | 18 | one centroid | 0.909 | 0.850 | 0.44 | n/a | 0.66 | 0.66 |
| A0 | tiny (2 works) | 18 | profile | 0.909 | 0.850 | 0.44 | 0.06 | 0.56 | 0.80 |
| A0 | two interests (6 + 6) | 18 | one centroid | 0.971 | 0.933 | 0.56 | n/a | 1.00 | 0.28 |
| A0 | two interests (6 + 6) | 18 | profile | 0.988 | 0.956 | 0.68 | 0.06 | 0.94 | 0.55 |
| A1 | **All** | 127 | one centroid | 0.946 | 0.909 | 0.49 | n/a | 0.93 | 0.32 |
| A1 | **All** | 127 | profile | 0.963 | 0.955 | 0.58 | 0.24 | 0.87 | 0.51 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 0.967 | 0.30 | n/a | 1.00 | 0.18 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.60 | 0.00 | 0.97 | 0.51 |
| A1 | large and small (10 + 2) | 18 | one centroid | 0.959 | 0.928 | 0.57 | n/a | 0.97 | 0.29 |
| A1 | large and small (10 + 2) | 18 | profile | 0.974 | 0.950 | 0.58 | 0.25 | 0.91 | 0.39 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.960 | 0.917 | 0.47 | n/a | 1.00 | 0.24 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.991 | 0.994 | 0.54 | 0.42 | 0.92 | 0.43 |
| A1 | no leaning (1 work of each kind) | 3 | one centroid | 0.884 | 0.833 | 0.20 | n/a | 1.00 | 0.05 |
| A1 | no leaning (1 work of each kind) | 3 | profile | 0.944 | 1.000 | 0.77 | 0.50 | 1.00 | 0.53 |
| A1 | one author's run (6 + 2 others) | 8 | one centroid | 0.992 | 0.988 | 0.45 | n/a | 0.85 | 0.42 |
| A1 | one author's run (6 + 2 others) | 8 | profile | 0.953 | 1.000 | 0.65 | 0.62 | 0.86 | 0.63 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.880 | 0.66 | n/a | 1.00 | 0.27 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.881 | 0.980 | 0.84 | 0.33 | 1.00 | 0.51 |
| A1 | one interest (8 works) | 18 | one centroid | 0.952 | 0.928 | 0.56 | n/a | 0.97 | 0.37 |
| A1 | one interest (8 works) | 18 | profile | 0.951 | 0.939 | 0.58 | 0.25 | 0.84 | 0.53 |
| A1 | three interests (5 + 5 + 5) | 18 | one centroid | 0.917 | 0.883 | 0.40 | n/a | 1.00 | 0.13 |
| A1 | three interests (5 + 5 + 5) | 18 | profile | 0.996 | 0.994 | 0.63 | 0.24 | 1.00 | 0.35 |
| A1 | tiny (2 works) | 18 | one centroid | 0.909 | 0.844 | 0.43 | n/a | 0.64 | 0.68 |
| A1 | tiny (2 works) | 18 | profile | 0.909 | 0.844 | 0.43 | 0.06 | 0.53 | 0.84 |
| A1 | two interests (6 + 6) | 18 | one centroid | 0.964 | 0.928 | 0.54 | n/a | 1.00 | 0.25 |
| A1 | two interests (6 + 6) | 18 | profile | 0.981 | 0.967 | 0.59 | 0.04 | 0.94 | 0.48 |
| A1S | **All** | 127 | one centroid | 0.946 | 0.909 | 0.49 | n/a | 0.93 | 0.32 |
| A1S | **All** | 127 | profile | 0.963 | 0.955 | 0.58 | 0.24 | 0.87 | 0.51 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 0.967 | 0.30 | n/a | 1.00 | 0.18 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.60 | 0.00 | 0.97 | 0.51 |
| A1S | large and small (10 + 2) | 18 | one centroid | 0.959 | 0.928 | 0.57 | n/a | 0.97 | 0.29 |
| A1S | large and small (10 + 2) | 18 | profile | 0.974 | 0.950 | 0.58 | 0.25 | 0.91 | 0.39 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.960 | 0.917 | 0.47 | n/a | 1.00 | 0.24 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.991 | 0.994 | 0.54 | 0.42 | 0.92 | 0.43 |
| A1S | no leaning (1 work of each kind) | 3 | one centroid | 0.884 | 0.833 | 0.20 | n/a | 1.00 | 0.05 |
| A1S | no leaning (1 work of each kind) | 3 | profile | 0.944 | 1.000 | 0.77 | 0.50 | 1.00 | 0.53 |
| A1S | one author's run (6 + 2 others) | 8 | one centroid | 0.992 | 0.988 | 0.45 | n/a | 0.85 | 0.42 |
| A1S | one author's run (6 + 2 others) | 8 | profile | 0.953 | 1.000 | 0.65 | 0.62 | 0.86 | 0.63 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.880 | 0.66 | n/a | 1.00 | 0.27 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.881 | 0.980 | 0.84 | 0.33 | 1.00 | 0.51 |
| A1S | one interest (8 works) | 18 | one centroid | 0.952 | 0.928 | 0.56 | n/a | 0.97 | 0.37 |
| A1S | one interest (8 works) | 18 | profile | 0.951 | 0.939 | 0.58 | 0.25 | 0.84 | 0.53 |
| A1S | three interests (5 + 5 + 5) | 18 | one centroid | 0.917 | 0.883 | 0.40 | n/a | 1.00 | 0.13 |
| A1S | three interests (5 + 5 + 5) | 18 | profile | 0.996 | 0.994 | 0.63 | 0.24 | 1.00 | 0.35 |
| A1S | tiny (2 works) | 18 | one centroid | 0.909 | 0.844 | 0.43 | n/a | 0.64 | 0.68 |
| A1S | tiny (2 works) | 18 | profile | 0.909 | 0.844 | 0.43 | 0.06 | 0.53 | 0.84 |
| A1S | two interests (6 + 6) | 18 | one centroid | 0.964 | 0.928 | 0.54 | n/a | 1.00 | 0.25 |
| A1S | two interests (6 + 6) | 18 | profile | 0.981 | 0.967 | 0.59 | 0.04 | 0.94 | 0.48 |
| A2 | **All** | 127 | one centroid | 0.952 | 0.925 | 0.47 | n/a | 0.93 | 0.32 |
| A2 | **All** | 127 | profile | 0.961 | 0.960 | 0.59 | 0.24 | 0.87 | 0.52 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 1.000 | 0.33 | n/a | 1.00 | 0.20 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.57 | 0.00 | 1.00 | 0.44 |
| A2 | large and small (10 + 2) | 18 | one centroid | 0.957 | 0.950 | 0.56 | n/a | 0.97 | 0.30 |
| A2 | large and small (10 + 2) | 18 | profile | 0.964 | 0.961 | 0.61 | 0.29 | 0.92 | 0.41 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.969 | 0.917 | 0.47 | n/a | 1.00 | 0.24 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.993 | 0.994 | 0.54 | 0.40 | 0.92 | 0.44 |
| A2 | no leaning (1 work of each kind) | 3 | one centroid | 0.945 | 0.933 | 0.27 | n/a | 1.00 | 0.10 |
| A2 | no leaning (1 work of each kind) | 3 | profile | 0.931 | 1.000 | 0.87 | 0.50 | 1.00 | 0.67 |
| A2 | one author's run (6 + 2 others) | 8 | one centroid | 1.000 | 0.988 | 0.45 | n/a | 0.86 | 0.43 |
| A2 | one author's run (6 + 2 others) | 8 | profile | 0.959 | 1.000 | 0.62 | 0.69 | 0.82 | 0.67 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.923 | 0.860 | 0.56 | n/a | 1.00 | 0.26 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.886 | 0.960 | 0.86 | 0.42 | 1.00 | 0.48 |
| A2 | one interest (8 works) | 18 | one centroid | 0.948 | 0.933 | 0.55 | n/a | 0.97 | 0.38 |
| A2 | one interest (8 works) | 18 | profile | 0.945 | 0.928 | 0.58 | 0.18 | 0.84 | 0.55 |
| A2 | three interests (5 + 5 + 5) | 18 | one centroid | 0.930 | 0.911 | 0.36 | n/a | 1.00 | 0.11 |
| A2 | three interests (5 + 5 + 5) | 18 | profile | 0.996 | 1.000 | 0.60 | 0.22 | 1.00 | 0.33 |
| A2 | tiny (2 works) | 18 | one centroid | 0.909 | 0.878 | 0.42 | n/a | 0.63 | 0.67 |
| A2 | tiny (2 works) | 18 | profile | 0.909 | 0.878 | 0.42 | 0.06 | 0.53 | 0.82 |
| A2 | two interests (6 + 6) | 18 | one centroid | 0.980 | 0.939 | 0.51 | n/a | 1.00 | 0.24 |
| A2 | two interests (6 + 6) | 18 | profile | 0.981 | 0.967 | 0.64 | 0.04 | 0.95 | 0.48 |

### harrier-270m-q4

| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors in top 10, ranked with author points | Top 10 kept when author points are added |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A0 | **All** | 128 | one centroid | 0.958 | 0.955 | 0.54 | n/a | 0.96 | 0.35 |
| A0 | **All** | 128 | profile | 0.978 | 0.969 | 0.64 | 0.24 | 0.90 | 0.51 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.979 | 1.000 | 0.20 | n/a | 1.00 | 0.12 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.40 | 0.00 | 1.00 | 0.27 |
| A0 | large and small (10 + 2) | 18 | one centroid | 0.953 | 0.978 | 0.58 | n/a | 1.00 | 0.28 |
| A0 | large and small (10 + 2) | 18 | profile | 0.972 | 0.950 | 0.76 | 0.20 | 0.93 | 0.47 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.945 | 0.917 | 0.53 | n/a | 0.98 | 0.26 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.996 | 0.978 | 0.56 | 0.31 | 0.92 | 0.45 |
| A0 | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.37 | n/a | 1.00 | 0.23 |
| A0 | no leaning (1 work of each kind) | 3 | profile | 0.942 | 1.000 | 0.63 | 0.00 | 0.83 | 0.67 |
| A0 | one author's run (6 + 2 others) | 9 | one centroid | 0.993 | 1.000 | 0.54 | n/a | 0.80 | 0.65 |
| A0 | one author's run (6 + 2 others) | 9 | profile | 0.991 | 0.989 | 0.56 | 0.83 | 0.77 | 0.65 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.980 | 0.78 | n/a | 1.00 | 0.39 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.955 | 0.980 | 0.70 | 0.30 | 1.00 | 0.23 |
| A0 | one interest (8 works) | 18 | one centroid | 0.969 | 0.972 | 0.56 | n/a | 0.96 | 0.33 |
| A0 | one interest (8 works) | 18 | profile | 0.980 | 0.956 | 0.60 | 0.22 | 0.87 | 0.54 |
| A0 | three interests (5 + 5 + 5) | 18 | one centroid | 0.958 | 0.956 | 0.48 | n/a | 1.00 | 0.18 |
| A0 | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 1.000 | 0.73 | 0.16 | 0.98 | 0.40 |
| A0 | tiny (2 works) | 18 | one centroid | 0.930 | 0.911 | 0.52 | n/a | 0.88 | 0.57 |
| A0 | tiny (2 works) | 18 | profile | 0.930 | 0.911 | 0.52 | 0.24 | 0.72 | 0.72 |
| A0 | two interests (6 + 6) | 18 | one centroid | 0.972 | 0.956 | 0.55 | n/a | 1.00 | 0.34 |
| A0 | two interests (6 + 6) | 18 | profile | 1.000 | 0.994 | 0.73 | 0.09 | 0.98 | 0.50 |
| A1 | **All** | 128 | one centroid | 0.955 | 0.954 | 0.49 | n/a | 0.96 | 0.31 |
| A1 | **All** | 128 | profile | 0.977 | 0.973 | 0.58 | 0.24 | 0.87 | 0.49 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.979 | 0.967 | 0.20 | n/a | 1.00 | 0.11 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 0.974 | 1.000 | 0.37 | 0.00 | 0.97 | 0.30 |
| A1 | large and small (10 + 2) | 18 | one centroid | 0.948 | 0.978 | 0.55 | n/a | 1.00 | 0.25 |
| A1 | large and small (10 + 2) | 18 | profile | 0.974 | 0.961 | 0.68 | 0.20 | 0.92 | 0.41 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.940 | 0.911 | 0.49 | n/a | 0.98 | 0.24 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.992 | 0.994 | 0.52 | 0.30 | 0.83 | 0.51 |
| A1 | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.20 | n/a | 1.00 | 0.11 |
| A1 | no leaning (1 work of each kind) | 3 | profile | 0.937 | 1.000 | 0.47 | 0.00 | 0.80 | 0.53 |
| A1 | one author's run (6 + 2 others) | 9 | one centroid | 0.985 | 0.989 | 0.52 | n/a | 0.80 | 0.63 |
| A1 | one author's run (6 + 2 others) | 9 | profile | 0.991 | 0.989 | 0.53 | 0.85 | 0.76 | 0.64 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.980 | 0.72 | n/a | 1.00 | 0.34 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.968 | 1.000 | 0.64 | 0.27 | 0.98 | 0.26 |
| A1 | one interest (8 works) | 18 | one centroid | 0.973 | 0.978 | 0.52 | n/a | 0.96 | 0.30 |
| A1 | one interest (8 works) | 18 | profile | 0.976 | 0.950 | 0.58 | 0.25 | 0.84 | 0.53 |
| A1 | three interests (5 + 5 + 5) | 18 | one centroid | 0.941 | 0.956 | 0.44 | n/a | 1.00 | 0.17 |
| A1 | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 1.000 | 0.67 | 0.16 | 0.98 | 0.38 |
| A1 | tiny (2 works) | 18 | one centroid | 0.930 | 0.911 | 0.44 | n/a | 0.88 | 0.47 |
| A1 | tiny (2 works) | 18 | profile | 0.930 | 0.911 | 0.44 | 0.24 | 0.67 | 0.66 |
| A1 | two interests (6 + 6) | 18 | one centroid | 0.974 | 0.956 | 0.51 | n/a | 1.00 | 0.29 |
| A1 | two interests (6 + 6) | 18 | profile | 1.000 | 0.994 | 0.68 | 0.09 | 0.98 | 0.43 |
| A1S | **All** | 128 | one centroid | 0.955 | 0.954 | 0.49 | n/a | 0.96 | 0.31 |
| A1S | **All** | 128 | profile | 0.977 | 0.973 | 0.58 | 0.24 | 0.87 | 0.49 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.979 | 0.967 | 0.20 | n/a | 1.00 | 0.11 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 0.974 | 1.000 | 0.37 | 0.00 | 0.97 | 0.30 |
| A1S | large and small (10 + 2) | 18 | one centroid | 0.948 | 0.978 | 0.55 | n/a | 1.00 | 0.25 |
| A1S | large and small (10 + 2) | 18 | profile | 0.974 | 0.961 | 0.68 | 0.20 | 0.92 | 0.41 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.940 | 0.911 | 0.49 | n/a | 0.98 | 0.24 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.992 | 0.994 | 0.52 | 0.30 | 0.83 | 0.51 |
| A1S | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.20 | n/a | 1.00 | 0.11 |
| A1S | no leaning (1 work of each kind) | 3 | profile | 0.937 | 1.000 | 0.47 | 0.00 | 0.80 | 0.53 |
| A1S | one author's run (6 + 2 others) | 9 | one centroid | 0.985 | 0.989 | 0.52 | n/a | 0.80 | 0.63 |
| A1S | one author's run (6 + 2 others) | 9 | profile | 0.991 | 0.989 | 0.53 | 0.85 | 0.76 | 0.64 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.980 | 0.72 | n/a | 1.00 | 0.34 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.968 | 1.000 | 0.64 | 0.27 | 0.98 | 0.26 |
| A1S | one interest (8 works) | 18 | one centroid | 0.973 | 0.978 | 0.52 | n/a | 0.96 | 0.30 |
| A1S | one interest (8 works) | 18 | profile | 0.976 | 0.950 | 0.58 | 0.25 | 0.84 | 0.53 |
| A1S | three interests (5 + 5 + 5) | 18 | one centroid | 0.941 | 0.956 | 0.44 | n/a | 1.00 | 0.17 |
| A1S | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 1.000 | 0.67 | 0.16 | 0.98 | 0.38 |
| A1S | tiny (2 works) | 18 | one centroid | 0.930 | 0.911 | 0.44 | n/a | 0.88 | 0.47 |
| A1S | tiny (2 works) | 18 | profile | 0.930 | 0.911 | 0.44 | 0.24 | 0.67 | 0.66 |
| A1S | two interests (6 + 6) | 18 | one centroid | 0.974 | 0.956 | 0.51 | n/a | 1.00 | 0.29 |
| A1S | two interests (6 + 6) | 18 | profile | 1.000 | 0.994 | 0.68 | 0.09 | 0.98 | 0.43 |
| A2 | **All** | 128 | one centroid | 0.961 | 0.958 | 0.47 | n/a | 0.96 | 0.29 |
| A2 | **All** | 128 | profile | 0.978 | 0.972 | 0.58 | 0.24 | 0.88 | 0.49 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.955 | 1.000 | 0.23 | n/a | 1.00 | 0.15 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 0.974 | 1.000 | 0.37 | 0.00 | 1.00 | 0.28 |
| A2 | large and small (10 + 2) | 18 | one centroid | 0.969 | 0.994 | 0.51 | n/a | 1.00 | 0.23 |
| A2 | large and small (10 + 2) | 18 | profile | 0.975 | 0.972 | 0.66 | 0.21 | 0.92 | 0.41 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.947 | 0.917 | 0.49 | n/a | 0.97 | 0.23 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.991 | 0.978 | 0.53 | 0.30 | 0.87 | 0.49 |
| A2 | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.17 | n/a | 1.00 | 0.09 |
| A2 | no leaning (1 work of each kind) | 3 | profile | 0.946 | 1.000 | 0.60 | 0.00 | 0.97 | 0.47 |
| A2 | one author's run (6 + 2 others) | 9 | one centroid | 0.986 | 1.000 | 0.49 | n/a | 0.80 | 0.60 |
| A2 | one author's run (6 + 2 others) | 9 | profile | 0.992 | 1.000 | 0.54 | 0.82 | 0.78 | 0.63 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.937 | 1.000 | 0.72 | n/a | 1.00 | 0.30 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.958 | 1.000 | 0.62 | 0.27 | 1.00 | 0.22 |
| A2 | one interest (8 works) | 18 | one centroid | 0.977 | 0.978 | 0.52 | n/a | 0.95 | 0.32 |
| A2 | one interest (8 works) | 18 | profile | 0.983 | 0.956 | 0.57 | 0.20 | 0.84 | 0.57 |
| A2 | three interests (5 + 5 + 5) | 18 | one centroid | 0.952 | 0.950 | 0.40 | n/a | 1.00 | 0.15 |
| A2 | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 0.994 | 0.64 | 0.18 | 0.99 | 0.35 |
| A2 | tiny (2 works) | 18 | one centroid | 0.929 | 0.906 | 0.43 | n/a | 0.88 | 0.46 |
| A2 | tiny (2 works) | 18 | profile | 0.929 | 0.906 | 0.43 | 0.24 | 0.66 | 0.68 |
| A2 | two interests (6 + 6) | 18 | one centroid | 0.979 | 0.956 | 0.49 | n/a | 1.00 | 0.26 |
| A2 | two interests (6 + 6) | 18 | profile | 1.000 | 0.994 | 0.66 | 0.09 | 0.98 | 0.45 |

## 6. `the_profile_is_evaluated_on_real_vectors`, for each format

Each format's rows, without the leading field, as a 6-field fixture:

```text
BOOKCLERK_TASTE_EVAL_FIXTURE=<file> cargo test -p bookclerk-discover --lib taste_eval::the_profile -- --nocapture
```

| Model | A0 | A1 | A2 | A1S |
| --- | --- | --- | --- | --- |
| bekko-a8m | pass (80 s) | pass (80 s) | pass (80 s) | pass (81 s) |
| harrier-270m-q4 | **fail** `false_similar` 0.119 (125 s) | **fail** 0.100 (124 s) | **fail** 0.127 (125 s) | **fail** 0.100 (126 s) |

The Harrier failures are at `taste_eval.rs:881`, `profile.false_similar < 0.10`
("Similar: other kind"). The guards after it were not evaluated.

<details><summary>bekko-a8m, A0: test result: ok.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.956 | 0.961 | 0.67 | 0.33 | 0.77 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.972 | 0.980 | 0.64 | 0.28 | 0.73 | 0.060 | 0.69 | 0.06 |
| large and small (10 + 2) | 18 | profile | 0.950 | 0.961 | 0.86 | 0.72 | 0.69 | 0.000 | 0.75 | 0.05 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.972 | 0.980 | 0.64 | 0.28 | 0.75 | 0.000 | 0.79 | 0.06 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.950 | 0.964 | 0.81 | 0.61 | 0.70 | 0.000 | 0.77 | 0.05 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.950 | 0.961 | 0.89 | 0.78 | 0.73 | 0.000 | 0.75 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.939 | 0.943 | 0.94 | 0.94 | 0.79 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.978 | 0.985 | 0.92 | 1.00 | 0.87 | 0.062 | 0.70 | 0.03 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.983 | 0.988 | 0.83 | 0.94 | 0.85 | 0.000 | 0.78 | 0.03 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 0.989 | 0.992 | 0.92 | 0.89 | 0.79 | 0.000 | 0.82 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.989 | 0.992 | 0.83 | 0.94 | 0.83 | 0.000 | 0.79 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.978 | 0.984 | 0.94 | 0.94 | 0.79 | 0.000 | 0.78 | 0.03 |
| no leaning (1 work of each kind) | 3 | one centroid | 0.867 | 0.865 | 0.61 | n/a | 0.51 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.833 | 0.851 | 0.78 | n/a | 0.36 | 0.025 | 0.26 | 0.22 |
| no leaning (1 work of each kind) | 3 | profile | 0.933 | 0.944 | 0.39 | n/a | 0.56 | 0.000 | 0.20 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.933 | 0.948 | 0.39 | n/a | 0.55 | 0.000 | 0.20 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.944 | 0.39 | n/a | 0.55 | 0.000 | 0.20 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.933 | 0.944 | 0.39 | n/a | 0.58 | 0.000 | 0.20 | 0.00 |
| one interest (8 works) | 18 | one centroid | 0.939 | 0.950 | 1.00 | n/a | 0.75 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.950 | 0.963 | 1.00 | n/a | 0.72 | 0.064 | 0.84 | 0.04 |
| one interest (8 works) | 18 | profile | 0.917 | 0.943 | 1.00 | n/a | 0.67 | 0.000 | 0.83 | 0.02 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.944 | 0.958 | 1.00 | n/a | 0.72 | 0.000 | 0.87 | 0.03 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.928 | 0.950 | 1.00 | n/a | 0.71 | 0.000 | 0.85 | 0.03 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.928 | 0.949 | 1.00 | n/a | 0.66 | 0.000 | 0.83 | 0.02 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.922 | 0.914 | 0.91 | n/a | 0.69 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 1.000 | 1.000 | 0.81 | n/a | 0.68 | 0.122 | 0.72 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.995 | 0.85 | n/a | 0.67 | 0.000 | 0.86 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.988 | 0.83 | n/a | 0.69 | 0.000 | 0.87 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 0.994 | 0.996 | 0.87 | n/a | 0.68 | 0.000 | 0.86 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.994 | 0.995 | 0.94 | n/a | 0.69 | 0.000 | 0.86 | 0.07 |
| tiny (2 works) | 18 | one centroid | 0.883 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.883 | 0.909 | 1.00 | n/a | 1.00 | 0.030 | 0.51 | 0.01 |
| tiny (2 works) | 18 | profile | 0.883 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.883 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.883 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.883 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| two interests (6 + 6) | 18 | one centroid | 0.967 | 0.971 | 0.94 | n/a | 0.65 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 0.978 | 0.984 | 0.89 | n/a | 0.76 | 0.070 | 0.75 | 0.04 |
| two interests (6 + 6) | 18 | profile | 0.983 | 0.988 | 0.89 | n/a | 0.74 | 0.000 | 0.84 | 0.04 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.978 | 0.985 | 0.89 | n/a | 0.74 | 0.000 | 0.85 | 0.04 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.978 | 0.985 | 0.89 | n/a | 0.77 | 0.000 | 0.85 | 0.04 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 0.983 | 0.988 | 1.00 | n/a | 0.77 | 0.000 | 0.84 | 0.04 |
| **All** | 111 | one centroid | 0.932 | 0.939 | 0.90 | 0.64 | 0.77 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.957 | 0.967 | 0.87 | 0.64 | 0.78 | 0.122 | 0.69 | 0.05 |
| **All** | 111 | profile | 0.951 | 0.963 | 0.89 | 0.83 | 0.76 | 0.000 | 0.76 | 0.04 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.959 | 0.968 | 0.87 | 0.58 | 0.78 | 0.000 | 0.78 | 0.04 |
| **All** | 111 | profile, best + 0.15 of second | 0.953 | 0.965 | 0.89 | 0.78 | 0.78 | 0.000 | 0.77 | 0.04 |
| **All** | 111 | profile, row varied by interest | 0.952 | 0.964 | 0.95 | 0.86 | 0.77 | 0.000 | 0.76 | 0.04 |



</details>

<details><summary>bekko-a8m, A1: test result: ok.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.950 | 0.959 | 0.64 | 0.28 | 0.77 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.978 | 0.983 | 0.58 | 0.17 | 0.74 | 0.061 | 0.71 | 0.06 |
| large and small (10 + 2) | 18 | profile | 0.967 | 0.974 | 0.83 | 0.67 | 0.66 | 0.000 | 0.76 | 0.05 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.972 | 0.979 | 0.58 | 0.17 | 0.72 | 0.000 | 0.80 | 0.06 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.961 | 0.972 | 0.78 | 0.56 | 0.68 | 0.000 | 0.78 | 0.05 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.961 | 0.970 | 0.86 | 0.72 | 0.71 | 0.000 | 0.76 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.956 | 0.960 | 0.97 | 1.00 | 0.78 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.978 | 0.984 | 0.89 | 1.00 | 0.89 | 0.095 | 0.71 | 0.03 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.989 | 0.991 | 0.81 | 0.94 | 0.84 | 0.000 | 0.79 | 0.03 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 1.000 | 1.000 | 0.86 | 0.83 | 0.81 | 0.000 | 0.83 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.989 | 0.992 | 0.81 | 0.89 | 0.82 | 0.000 | 0.80 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.983 | 0.988 | 0.97 | 0.94 | 0.81 | 0.000 | 0.79 | 0.03 |
| no leaning (1 work of each kind) | 3 | one centroid | 0.867 | 0.884 | 0.61 | n/a | 0.53 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.867 | 0.891 | 0.83 | n/a | 0.39 | 0.018 | 0.27 | 0.26 |
| no leaning (1 work of each kind) | 3 | profile | 0.933 | 0.944 | 0.44 | n/a | 0.58 | 0.000 | 0.19 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.933 | 0.947 | 0.44 | n/a | 0.56 | 0.000 | 0.19 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.944 | 0.44 | n/a | 0.58 | 0.000 | 0.19 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.933 | 0.944 | 0.44 | n/a | 0.58 | 0.000 | 0.19 | 0.00 |
| one interest (8 works) | 18 | one centroid | 0.939 | 0.952 | 1.00 | n/a | 0.73 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.939 | 0.957 | 1.00 | n/a | 0.72 | 0.054 | 0.84 | 0.03 |
| one interest (8 works) | 18 | profile | 0.933 | 0.951 | 1.00 | n/a | 0.65 | 0.000 | 0.83 | 0.02 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.939 | 0.954 | 1.00 | n/a | 0.73 | 0.000 | 0.87 | 0.03 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.939 | 0.955 | 1.00 | n/a | 0.69 | 0.000 | 0.85 | 0.03 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.922 | 0.943 | 1.00 | n/a | 0.64 | 0.000 | 0.83 | 0.02 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.917 | 0.917 | 0.85 | n/a | 0.74 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 1.000 | 1.000 | 0.81 | n/a | 0.65 | 0.128 | 0.72 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.996 | 0.85 | n/a | 0.67 | 0.000 | 0.85 | 0.06 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.988 | 0.85 | n/a | 0.68 | 0.000 | 0.87 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 0.994 | 0.996 | 0.89 | n/a | 0.67 | 0.000 | 0.86 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.989 | 0.992 | 0.93 | n/a | 0.70 | 0.000 | 0.85 | 0.06 |
| tiny (2 works) | 18 | one centroid | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.043 | 0.52 | 0.01 |
| tiny (2 works) | 18 | profile | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| two interests (6 + 6) | 18 | one centroid | 0.961 | 0.964 | 0.94 | n/a | 0.65 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 0.983 | 0.989 | 0.94 | n/a | 0.71 | 0.054 | 0.75 | 0.04 |
| two interests (6 + 6) | 18 | profile | 0.972 | 0.981 | 0.92 | n/a | 0.68 | 0.000 | 0.85 | 0.04 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.983 | 0.988 | 0.92 | n/a | 0.68 | 0.000 | 0.86 | 0.04 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.972 | 0.981 | 0.92 | n/a | 0.70 | 0.000 | 0.85 | 0.04 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 0.983 | 0.988 | 1.00 | n/a | 0.75 | 0.000 | 0.85 | 0.04 |
| **All** | 111 | one centroid | 0.933 | 0.942 | 0.89 | 0.64 | 0.77 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.959 | 0.968 | 0.87 | 0.58 | 0.77 | 0.128 | 0.70 | 0.05 |
| **All** | 111 | profile | 0.957 | 0.966 | 0.89 | 0.81 | 0.74 | 0.000 | 0.76 | 0.03 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.962 | 0.969 | 0.86 | 0.50 | 0.76 | 0.000 | 0.79 | 0.04 |
| **All** | 111 | profile, best + 0.15 of second | 0.957 | 0.967 | 0.89 | 0.72 | 0.76 | 0.000 | 0.77 | 0.04 |
| **All** | 111 | profile, row varied by interest | 0.954 | 0.964 | 0.95 | 0.83 | 0.76 | 0.000 | 0.76 | 0.03 |



</details>

<details><summary>bekko-a8m, A2: test result: ok.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.950 | 0.957 | 0.67 | 0.33 | 0.76 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.956 | 0.970 | 0.58 | 0.17 | 0.72 | 0.068 | 0.72 | 0.06 |
| large and small (10 + 2) | 18 | profile | 0.950 | 0.964 | 0.81 | 0.61 | 0.68 | 0.000 | 0.81 | 0.06 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.956 | 0.969 | 0.58 | 0.17 | 0.71 | 0.000 | 0.84 | 0.08 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.961 | 0.974 | 0.78 | 0.56 | 0.68 | 0.000 | 0.82 | 0.07 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.944 | 0.961 | 0.81 | 0.61 | 0.70 | 0.000 | 0.81 | 0.06 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.967 | 0.969 | 0.94 | 0.94 | 0.74 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.978 | 0.985 | 0.83 | 1.00 | 0.90 | 0.072 | 0.72 | 0.03 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.989 | 0.993 | 0.75 | 0.89 | 0.87 | 0.000 | 0.83 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 1.000 | 1.000 | 0.83 | 0.83 | 0.79 | 0.000 | 0.86 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.989 | 0.993 | 0.81 | 0.89 | 0.83 | 0.000 | 0.84 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.983 | 0.989 | 0.94 | 0.94 | 0.85 | 0.000 | 0.83 | 0.04 |
| no leaning (1 work of each kind) | 3 | one centroid | 0.933 | 0.945 | 0.61 | n/a | 0.48 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.900 | 0.919 | 0.83 | n/a | 0.33 | 0.048 | 0.29 | 0.26 |
| no leaning (1 work of each kind) | 3 | profile | 0.900 | 0.931 | 0.44 | n/a | 0.51 | 0.000 | 0.22 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.933 | 0.955 | 0.44 | n/a | 0.51 | 0.000 | 0.23 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.900 | 0.934 | 0.44 | n/a | 0.51 | 0.000 | 0.22 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.967 | 0.976 | 0.44 | n/a | 0.56 | 0.000 | 0.22 | 0.00 |
| one interest (8 works) | 18 | one centroid | 0.933 | 0.948 | 1.00 | n/a | 0.73 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.928 | 0.945 | 1.00 | n/a | 0.71 | 0.085 | 0.85 | 0.03 |
| one interest (8 works) | 18 | profile | 0.928 | 0.945 | 1.00 | n/a | 0.64 | 0.000 | 0.87 | 0.03 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.928 | 0.945 | 1.00 | n/a | 0.72 | 0.000 | 0.90 | 0.04 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.933 | 0.950 | 1.00 | n/a | 0.67 | 0.000 | 0.88 | 0.04 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.928 | 0.945 | 1.00 | n/a | 0.63 | 0.000 | 0.87 | 0.03 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.939 | 0.930 | 0.83 | n/a | 0.79 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 0.994 | 0.996 | 0.83 | n/a | 0.70 | 0.176 | 0.72 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.996 | 0.87 | n/a | 0.68 | 0.000 | 0.88 | 0.09 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.983 | 0.979 | 0.83 | n/a | 0.73 | 0.000 | 0.89 | 0.10 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 1.000 | 1.000 | 0.91 | n/a | 0.69 | 0.000 | 0.88 | 0.09 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.989 | 0.993 | 0.94 | n/a | 0.69 | 0.000 | 0.88 | 0.09 |
| tiny (2 works) | 18 | one centroid | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.053 | 0.54 | 0.01 |
| tiny (2 works) | 18 | profile | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.66 | 0.01 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.66 | 0.01 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.66 | 0.01 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.66 | 0.01 |
| two interests (6 + 6) | 18 | one centroid | 0.972 | 0.980 | 0.97 | n/a | 0.60 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 0.989 | 0.991 | 0.94 | n/a | 0.72 | 0.055 | 0.76 | 0.04 |
| two interests (6 + 6) | 18 | profile | 0.978 | 0.981 | 0.94 | n/a | 0.69 | 0.000 | 0.87 | 0.05 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.989 | 0.983 | 0.94 | n/a | 0.71 | 0.000 | 0.88 | 0.05 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.978 | 0.975 | 0.94 | n/a | 0.70 | 0.000 | 0.87 | 0.05 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 0.972 | 0.977 | 1.00 | n/a | 0.80 | 0.000 | 0.87 | 0.05 |
| **All** | 111 | one centroid | 0.941 | 0.949 | 0.89 | 0.64 | 0.76 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.954 | 0.965 | 0.86 | 0.58 | 0.78 | 0.176 | 0.71 | 0.05 |
| **All** | 111 | profile | 0.953 | 0.964 | 0.88 | 0.75 | 0.75 | 0.000 | 0.80 | 0.05 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.957 | 0.964 | 0.85 | 0.50 | 0.77 | 0.000 | 0.82 | 0.05 |
| **All** | 111 | profile, best + 0.15 of second | 0.957 | 0.966 | 0.89 | 0.72 | 0.76 | 0.000 | 0.81 | 0.05 |
| **All** | 111 | profile, row varied by interest | 0.951 | 0.963 | 0.94 | 0.78 | 0.77 | 0.000 | 0.80 | 0.05 |



</details>

<details><summary>bekko-a8m, A1S: test result: ok.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.950 | 0.959 | 0.64 | 0.28 | 0.77 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.978 | 0.983 | 0.58 | 0.17 | 0.74 | 0.061 | 0.71 | 0.06 |
| large and small (10 + 2) | 18 | profile | 0.967 | 0.974 | 0.83 | 0.67 | 0.66 | 0.000 | 0.76 | 0.05 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.972 | 0.979 | 0.58 | 0.17 | 0.72 | 0.000 | 0.80 | 0.06 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.961 | 0.972 | 0.78 | 0.56 | 0.68 | 0.000 | 0.78 | 0.05 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.961 | 0.970 | 0.86 | 0.72 | 0.71 | 0.000 | 0.76 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.956 | 0.960 | 0.97 | 1.00 | 0.78 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.978 | 0.984 | 0.89 | 1.00 | 0.89 | 0.095 | 0.71 | 0.03 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.989 | 0.991 | 0.81 | 0.94 | 0.84 | 0.000 | 0.79 | 0.03 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 1.000 | 1.000 | 0.86 | 0.83 | 0.81 | 0.000 | 0.83 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.989 | 0.992 | 0.81 | 0.89 | 0.82 | 0.000 | 0.80 | 0.04 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.983 | 0.988 | 0.97 | 0.94 | 0.81 | 0.000 | 0.79 | 0.03 |
| no leaning (1 work of each kind) | 3 | one centroid | 0.867 | 0.884 | 0.61 | n/a | 0.53 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.867 | 0.891 | 0.83 | n/a | 0.39 | 0.018 | 0.27 | 0.26 |
| no leaning (1 work of each kind) | 3 | profile | 0.933 | 0.944 | 0.44 | n/a | 0.58 | 0.000 | 0.19 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.933 | 0.947 | 0.44 | n/a | 0.56 | 0.000 | 0.19 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.944 | 0.44 | n/a | 0.58 | 0.000 | 0.19 | 0.00 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.933 | 0.944 | 0.44 | n/a | 0.58 | 0.000 | 0.19 | 0.00 |
| one interest (8 works) | 18 | one centroid | 0.939 | 0.952 | 1.00 | n/a | 0.73 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.939 | 0.957 | 1.00 | n/a | 0.72 | 0.054 | 0.84 | 0.03 |
| one interest (8 works) | 18 | profile | 0.933 | 0.951 | 1.00 | n/a | 0.65 | 0.000 | 0.83 | 0.02 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.939 | 0.954 | 1.00 | n/a | 0.73 | 0.000 | 0.87 | 0.03 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.939 | 0.955 | 1.00 | n/a | 0.69 | 0.000 | 0.85 | 0.03 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.922 | 0.943 | 1.00 | n/a | 0.64 | 0.000 | 0.83 | 0.02 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.917 | 0.917 | 0.85 | n/a | 0.74 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 1.000 | 1.000 | 0.81 | n/a | 0.65 | 0.128 | 0.72 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.996 | 0.85 | n/a | 0.67 | 0.000 | 0.85 | 0.06 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.988 | 0.85 | n/a | 0.68 | 0.000 | 0.87 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 0.994 | 0.996 | 0.89 | n/a | 0.67 | 0.000 | 0.86 | 0.07 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.989 | 0.992 | 0.93 | n/a | 0.70 | 0.000 | 0.85 | 0.06 |
| tiny (2 works) | 18 | one centroid | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.043 | 0.52 | 0.01 |
| tiny (2 works) | 18 | profile | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.889 | 0.909 | 1.00 | n/a | 1.00 | 0.000 | 0.60 | 0.01 |
| two interests (6 + 6) | 18 | one centroid | 0.961 | 0.964 | 0.94 | n/a | 0.65 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 0.983 | 0.989 | 0.94 | n/a | 0.71 | 0.054 | 0.75 | 0.04 |
| two interests (6 + 6) | 18 | profile | 0.972 | 0.981 | 0.92 | n/a | 0.68 | 0.000 | 0.85 | 0.04 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.983 | 0.988 | 0.92 | n/a | 0.68 | 0.000 | 0.86 | 0.04 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.972 | 0.981 | 0.92 | n/a | 0.70 | 0.000 | 0.85 | 0.04 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 0.983 | 0.988 | 1.00 | n/a | 0.75 | 0.000 | 0.85 | 0.04 |
| **All** | 111 | one centroid | 0.933 | 0.942 | 0.89 | 0.64 | 0.77 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.959 | 0.968 | 0.87 | 0.58 | 0.77 | 0.128 | 0.70 | 0.05 |
| **All** | 111 | profile | 0.957 | 0.966 | 0.89 | 0.81 | 0.74 | 0.000 | 0.76 | 0.03 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.962 | 0.969 | 0.86 | 0.50 | 0.76 | 0.000 | 0.79 | 0.04 |
| **All** | 111 | profile, best + 0.15 of second | 0.957 | 0.967 | 0.89 | 0.72 | 0.76 | 0.000 | 0.77 | 0.04 |
| **All** | 111 | profile, row varied by interest | 0.954 | 0.964 | 0.95 | 0.83 | 0.76 | 0.000 | 0.76 | 0.03 |



</details>

<details><summary>harrier-270m-q4, A0: test result: FAILED.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.950 | 0.953 | 0.67 | 0.33 | 0.78 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.961 | 0.969 | 0.69 | 0.39 | 0.72 | 0.047 | 0.65 | 0.08 |
| large and small (10 + 2) | 18 | profile | 0.961 | 0.972 | 0.81 | 0.61 | 0.67 | 0.000 | 0.83 | 0.13 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.950 | 0.958 | 0.67 | 0.33 | 0.73 | 0.000 | 0.85 | 0.18 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.956 | 0.969 | 0.78 | 0.56 | 0.68 | 0.000 | 0.84 | 0.15 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.978 | 0.983 | 0.81 | 0.61 | 0.76 | 0.000 | 0.83 | 0.13 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.928 | 0.945 | 0.83 | 0.89 | 0.75 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.967 | 0.971 | 0.78 | 1.00 | 0.90 | 0.074 | 0.65 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.994 | 0.996 | 0.83 | 1.00 | 0.89 | 0.000 | 0.84 | 0.10 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 0.989 | 0.991 | 1.00 | 1.00 | 0.77 | 0.000 | 0.88 | 0.13 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.989 | 0.993 | 0.86 | 1.00 | 0.88 | 0.000 | 0.86 | 0.10 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.983 | 0.989 | 1.00 | 1.00 | 0.75 | 0.000 | 0.84 | 0.10 |
| no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.78 | n/a | 0.39 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.933 | 0.954 | 0.61 | n/a | 0.39 | 0.051 | 0.32 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile | 0.933 | 0.942 | 0.50 | n/a | 0.35 | 0.000 | 0.38 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.967 | 0.963 | 0.56 | n/a | 0.35 | 0.000 | 0.38 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.942 | 0.50 | n/a | 0.35 | 0.000 | 0.38 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.933 | 0.942 | 0.50 | n/a | 0.43 | 0.000 | 0.38 | 0.19 |
| one interest (8 works) | 18 | one centroid | 0.956 | 0.969 | 1.00 | n/a | 0.81 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.961 | 0.973 | 1.00 | n/a | 0.73 | 0.102 | 0.82 | 0.05 |
| one interest (8 works) | 18 | profile | 0.972 | 0.980 | 1.00 | n/a | 0.67 | 0.000 | 0.90 | 0.08 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.967 | 0.976 | 1.00 | n/a | 0.71 | 0.000 | 0.93 | 0.10 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.972 | 0.981 | 1.00 | n/a | 0.66 | 0.000 | 0.91 | 0.08 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.972 | 0.980 | 1.00 | n/a | 0.66 | 0.000 | 0.90 | 0.08 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.956 | 0.958 | 0.81 | n/a | 0.72 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 0.978 | 0.979 | 0.85 | n/a | 0.76 | 0.092 | 0.67 | 0.11 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.995 | 0.87 | n/a | 0.71 | 0.000 | 0.86 | 0.19 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.972 | 0.970 | 0.83 | n/a | 0.71 | 0.000 | 0.88 | 0.21 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 0.978 | 0.977 | 0.85 | n/a | 0.72 | 0.000 | 0.87 | 0.20 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.994 | 0.995 | 0.91 | n/a | 0.72 | 0.000 | 0.86 | 0.19 |
| tiny (2 works) | 18 | one centroid | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.064 | 0.53 | 0.01 |
| tiny (2 works) | 18 | profile | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.70 | 0.08 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.70 | 0.08 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.70 | 0.08 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.70 | 0.08 |
| two interests (6 + 6) | 18 | one centroid | 0.972 | 0.972 | 0.89 | n/a | 0.75 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 1.000 | 1.000 | 0.92 | n/a | 0.80 | 0.047 | 0.71 | 0.08 |
| two interests (6 + 6) | 18 | profile | 1.000 | 1.000 | 0.92 | n/a | 0.77 | 0.000 | 0.87 | 0.13 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.988 | 0.94 | n/a | 0.77 | 0.000 | 0.88 | 0.14 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.994 | 0.996 | 0.89 | n/a | 0.76 | 0.000 | 0.87 | 0.13 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 0.994 | 0.996 | 0.94 | n/a | 0.83 | 0.000 | 0.87 | 0.13 |
| **All** | 111 | one centroid | 0.948 | 0.956 | 0.86 | 0.61 | 0.79 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.963 | 0.970 | 0.87 | 0.69 | 0.81 | 0.102 | 0.66 | 0.07 |
| **All** | 111 | profile | 0.972 | 0.978 | 0.89 | 0.81 | 0.77 | 0.000 | 0.82 | 0.12 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.965 | 0.969 | 0.90 | 0.67 | 0.77 | 0.000 | 0.84 | 0.14 |
| **All** | 111 | profile, best + 0.15 of second | 0.967 | 0.973 | 0.89 | 0.78 | 0.77 | 0.000 | 0.83 | 0.12 |
| **All** | 111 | profile, row varied by interest | 0.972 | 0.978 | 0.93 | 0.81 | 0.78 | 0.000 | 0.82 | 0.12 |

Panicked at `crates/bookclerk-discover/src/taste_eval.rs:881:5:` with `0.11895472293876784`.

</details>

<details><summary>harrier-270m-q4, A1: test result: FAILED.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.944 | 0.948 | 0.67 | 0.33 | 0.79 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.967 | 0.977 | 0.64 | 0.28 | 0.72 | 0.043 | 0.65 | 0.08 |
| large and small (10 + 2) | 18 | profile | 0.967 | 0.974 | 0.81 | 0.61 | 0.65 | 0.000 | 0.80 | 0.11 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.967 | 0.976 | 0.67 | 0.33 | 0.72 | 0.000 | 0.83 | 0.15 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.967 | 0.977 | 0.83 | 0.67 | 0.65 | 0.000 | 0.81 | 0.12 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.989 | 0.990 | 0.81 | 0.61 | 0.73 | 0.000 | 0.80 | 0.11 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.928 | 0.940 | 0.89 | 0.89 | 0.75 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.994 | 0.994 | 0.78 | 1.00 | 0.90 | 0.074 | 0.65 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.989 | 0.992 | 0.78 | 0.94 | 0.89 | 0.000 | 0.79 | 0.07 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.996 | 0.92 | 0.83 | 0.75 | 0.000 | 0.82 | 0.10 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.983 | 0.989 | 0.86 | 0.94 | 0.86 | 0.000 | 0.80 | 0.08 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.983 | 0.989 | 0.97 | 0.94 | 0.75 | 0.000 | 0.79 | 0.07 |
| no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.72 | n/a | 0.37 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.933 | 0.950 | 0.83 | n/a | 0.39 | 0.038 | 0.31 | 0.11 |
| no leaning (1 work of each kind) | 3 | profile | 0.933 | 0.937 | 0.50 | n/a | 0.38 | 0.000 | 0.36 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.933 | 0.937 | 0.56 | n/a | 0.36 | 0.000 | 0.36 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.937 | 0.50 | n/a | 0.38 | 0.000 | 0.36 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.933 | 0.937 | 0.50 | n/a | 0.43 | 0.000 | 0.36 | 0.19 |
| one interest (8 works) | 18 | one centroid | 0.961 | 0.973 | 1.00 | n/a | 0.81 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.961 | 0.974 | 1.00 | n/a | 0.73 | 0.106 | 0.83 | 0.05 |
| one interest (8 works) | 18 | profile | 0.967 | 0.976 | 1.00 | n/a | 0.66 | 0.000 | 0.88 | 0.07 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.967 | 0.977 | 1.00 | n/a | 0.71 | 0.000 | 0.92 | 0.09 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.967 | 0.977 | 1.00 | n/a | 0.65 | 0.000 | 0.90 | 0.07 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.967 | 0.976 | 1.00 | n/a | 0.69 | 0.000 | 0.88 | 0.07 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.939 | 0.941 | 0.81 | n/a | 0.73 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 0.983 | 0.986 | 0.85 | n/a | 0.73 | 0.078 | 0.67 | 0.11 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.995 | 0.85 | n/a | 0.71 | 0.000 | 0.84 | 0.16 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.978 | 0.979 | 0.85 | n/a | 0.71 | 0.000 | 0.85 | 0.17 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 0.983 | 0.986 | 0.89 | n/a | 0.66 | 0.000 | 0.85 | 0.16 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.989 | 0.991 | 0.94 | n/a | 0.70 | 0.000 | 0.84 | 0.16 |
| tiny (2 works) | 18 | one centroid | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.050 | 0.53 | 0.01 |
| tiny (2 works) | 18 | profile | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| two interests (6 + 6) | 18 | one centroid | 0.972 | 0.974 | 0.89 | n/a | 0.71 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 1.000 | 1.000 | 0.94 | n/a | 0.79 | 0.072 | 0.71 | 0.08 |
| two interests (6 + 6) | 18 | profile | 1.000 | 1.000 | 0.94 | n/a | 0.78 | 0.000 | 0.86 | 0.10 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.988 | 0.94 | n/a | 0.76 | 0.000 | 0.87 | 0.12 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.994 | 0.996 | 0.92 | n/a | 0.74 | 0.000 | 0.86 | 0.11 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 1.000 | 1.000 | 0.97 | n/a | 0.83 | 0.000 | 0.86 | 0.10 |
| **All** | 111 | one centroid | 0.945 | 0.952 | 0.87 | 0.61 | 0.79 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.969 | 0.976 | 0.87 | 0.64 | 0.80 | 0.106 | 0.66 | 0.06 |
| **All** | 111 | profile | 0.971 | 0.977 | 0.89 | 0.78 | 0.77 | 0.000 | 0.80 | 0.10 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.968 | 0.973 | 0.89 | 0.58 | 0.76 | 0.000 | 0.82 | 0.12 |
| **All** | 111 | profile, best + 0.15 of second | 0.968 | 0.975 | 0.91 | 0.81 | 0.75 | 0.000 | 0.80 | 0.11 |
| **All** | 111 | profile, row varied by interest | 0.973 | 0.978 | 0.94 | 0.78 | 0.77 | 0.000 | 0.80 | 0.10 |

Panicked at `crates/bookclerk-discover/src/taste_eval.rs:881:5:` with `0.1002684855926865`.

</details>

<details><summary>harrier-270m-q4, A2: test result: FAILED.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.967 | 0.969 | 0.67 | 0.33 | 0.75 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.961 | 0.972 | 0.69 | 0.39 | 0.73 | 0.051 | 0.66 | 0.08 |
| large and small (10 + 2) | 18 | profile | 0.967 | 0.975 | 0.83 | 0.67 | 0.65 | 0.000 | 0.83 | 0.14 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.950 | 0.960 | 0.61 | 0.22 | 0.75 | 0.000 | 0.86 | 0.18 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.972 | 0.980 | 0.83 | 0.67 | 0.70 | 0.000 | 0.84 | 0.15 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.983 | 0.987 | 0.83 | 0.67 | 0.73 | 0.000 | 0.83 | 0.14 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.939 | 0.947 | 0.92 | 0.89 | 0.75 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.989 | 0.988 | 0.72 | 1.00 | 0.90 | 0.090 | 0.67 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.989 | 0.991 | 0.78 | 1.00 | 0.87 | 0.000 | 0.85 | 0.09 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 0.983 | 0.986 | 0.86 | 0.78 | 0.72 | 0.000 | 0.88 | 0.13 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.994 | 0.996 | 0.83 | 1.00 | 0.84 | 0.000 | 0.86 | 0.10 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.978 | 0.984 | 1.00 | 1.00 | 0.78 | 0.000 | 0.85 | 0.09 |
| no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.78 | n/a | 0.36 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.967 | 0.976 | 0.72 | n/a | 0.38 | 0.038 | 0.31 | 0.07 |
| no leaning (1 work of each kind) | 3 | profile | 0.933 | 0.946 | 0.44 | n/a | 0.20 | 0.000 | 0.52 | 0.48 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.933 | 0.946 | 0.44 | n/a | 0.18 | 0.000 | 0.53 | 0.48 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.946 | 0.44 | n/a | 0.20 | 0.000 | 0.53 | 0.48 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.967 | 0.968 | 0.61 | n/a | 0.22 | 0.000 | 0.52 | 0.48 |
| one interest (8 works) | 18 | one centroid | 0.967 | 0.977 | 1.00 | n/a | 0.81 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.967 | 0.977 | 1.00 | n/a | 0.76 | 0.097 | 0.84 | 0.05 |
| one interest (8 works) | 18 | profile | 0.978 | 0.983 | 1.00 | n/a | 0.68 | 0.000 | 0.89 | 0.08 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.967 | 0.977 | 1.00 | n/a | 0.74 | 0.000 | 0.93 | 0.10 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.972 | 0.981 | 1.00 | n/a | 0.68 | 0.000 | 0.91 | 0.09 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.978 | 0.983 | 1.00 | n/a | 0.70 | 0.000 | 0.89 | 0.08 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.956 | 0.952 | 0.81 | n/a | 0.71 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 0.978 | 0.980 | 0.83 | n/a | 0.71 | 0.140 | 0.67 | 0.12 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.995 | 0.83 | n/a | 0.69 | 0.000 | 0.87 | 0.19 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.978 | 0.977 | 0.80 | n/a | 0.71 | 0.000 | 0.87 | 0.21 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 0.983 | 0.985 | 0.87 | n/a | 0.69 | 0.000 | 0.87 | 0.20 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.989 | 0.992 | 0.96 | n/a | 0.72 | 0.000 | 0.87 | 0.19 |
| tiny (2 works) | 18 | one centroid | 0.911 | 0.929 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.911 | 0.929 | 1.00 | n/a | 1.00 | 0.050 | 0.55 | 0.01 |
| tiny (2 works) | 18 | profile | 0.911 | 0.929 | 1.00 | n/a | 1.00 | 0.000 | 0.73 | 0.08 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.911 | 0.929 | 1.00 | n/a | 1.00 | 0.000 | 0.73 | 0.08 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.911 | 0.929 | 1.00 | n/a | 1.00 | 0.000 | 0.73 | 0.08 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.911 | 0.929 | 1.00 | n/a | 1.00 | 0.000 | 0.73 | 0.08 |
| two interests (6 + 6) | 18 | one centroid | 0.978 | 0.979 | 0.89 | n/a | 0.71 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 1.000 | 1.000 | 0.92 | n/a | 0.78 | 0.074 | 0.71 | 0.08 |
| two interests (6 + 6) | 18 | profile | 1.000 | 1.000 | 0.89 | n/a | 0.75 | 0.000 | 0.87 | 0.12 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.994 | 0.92 | n/a | 0.77 | 0.000 | 0.88 | 0.14 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.994 | 0.994 | 0.89 | n/a | 0.74 | 0.000 | 0.87 | 0.13 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 1.000 | 1.000 | 1.00 | n/a | 0.82 | 0.000 | 0.87 | 0.12 |
| **All** | 111 | one centroid | 0.954 | 0.960 | 0.88 | 0.61 | 0.78 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.968 | 0.974 | 0.86 | 0.69 | 0.80 | 0.140 | 0.67 | 0.07 |
| **All** | 111 | profile | 0.972 | 0.978 | 0.88 | 0.83 | 0.76 | 0.000 | 0.83 | 0.13 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.963 | 0.970 | 0.85 | 0.50 | 0.77 | 0.000 | 0.85 | 0.15 |
| **All** | 111 | profile, best + 0.15 of second | 0.970 | 0.977 | 0.89 | 0.83 | 0.76 | 0.000 | 0.84 | 0.13 |
| **All** | 111 | profile, row varied by interest | 0.973 | 0.979 | 0.96 | 0.83 | 0.78 | 0.000 | 0.83 | 0.13 |

Panicked at `crates/bookclerk-discover/src/taste_eval.rs:881:5:` with `0.12710543168202415`.

</details>

<details><summary>harrier-270m-q4, A1S: test result: FAILED.</summary>

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 18 | one centroid | 0.944 | 0.948 | 0.67 | 0.33 | 0.79 | 0.000 | n/a | n/a |
| large and small (10 + 2) | 18 | previous axes | 0.967 | 0.977 | 0.64 | 0.28 | 0.72 | 0.043 | 0.65 | 0.08 |
| large and small (10 + 2) | 18 | profile | 0.967 | 0.974 | 0.81 | 0.61 | 0.65 | 0.000 | 0.80 | 0.11 |
| large and small (10 + 2) | 18 | profile, fits added (1, 0.5, 0.25) | 0.967 | 0.976 | 0.67 | 0.33 | 0.72 | 0.000 | 0.83 | 0.15 |
| large and small (10 + 2) | 18 | profile, best + 0.15 of second | 0.967 | 0.977 | 0.83 | 0.67 | 0.65 | 0.000 | 0.81 | 0.12 |
| large and small (10 + 2) | 18 | profile, row varied by interest | 0.989 | 0.990 | 0.81 | 0.61 | 0.73 | 0.000 | 0.80 | 0.11 |
| library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.928 | 0.940 | 0.89 | 0.89 | 0.75 | 0.000 | n/a | n/a |
| library books and wishes (10 light + 3 heavy) | 18 | previous axes | 0.994 | 0.994 | 0.78 | 1.00 | 0.90 | 0.074 | 0.65 | 0.05 |
| library books and wishes (10 light + 3 heavy) | 18 | profile | 0.989 | 0.992 | 0.78 | 0.94 | 0.89 | 0.000 | 0.79 | 0.07 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.996 | 0.92 | 0.83 | 0.75 | 0.000 | 0.82 | 0.10 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, best + 0.15 of second | 0.983 | 0.989 | 0.86 | 0.94 | 0.86 | 0.000 | 0.80 | 0.08 |
| library books and wishes (10 light + 3 heavy) | 18 | profile, row varied by interest | 0.983 | 0.989 | 0.97 | 0.94 | 0.75 | 0.000 | 0.79 | 0.07 |
| no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.72 | n/a | 0.37 | 0.000 | n/a | n/a |
| no leaning (1 work of each kind) | 3 | previous axes | 0.933 | 0.950 | 0.83 | n/a | 0.39 | 0.038 | 0.31 | 0.11 |
| no leaning (1 work of each kind) | 3 | profile | 0.933 | 0.937 | 0.50 | n/a | 0.38 | 0.000 | 0.36 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.933 | 0.937 | 0.56 | n/a | 0.36 | 0.000 | 0.36 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.937 | 0.50 | n/a | 0.38 | 0.000 | 0.36 | 0.19 |
| no leaning (1 work of each kind) | 3 | profile, row varied by interest | 0.933 | 0.937 | 0.50 | n/a | 0.43 | 0.000 | 0.36 | 0.19 |
| one interest (8 works) | 18 | one centroid | 0.961 | 0.973 | 1.00 | n/a | 0.81 | 0.000 | n/a | n/a |
| one interest (8 works) | 18 | previous axes | 0.961 | 0.974 | 1.00 | n/a | 0.73 | 0.106 | 0.83 | 0.05 |
| one interest (8 works) | 18 | profile | 0.967 | 0.976 | 1.00 | n/a | 0.66 | 0.000 | 0.88 | 0.07 |
| one interest (8 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.967 | 0.977 | 1.00 | n/a | 0.71 | 0.000 | 0.92 | 0.09 |
| one interest (8 works) | 18 | profile, best + 0.15 of second | 0.967 | 0.977 | 1.00 | n/a | 0.65 | 0.000 | 0.90 | 0.07 |
| one interest (8 works) | 18 | profile, row varied by interest | 0.967 | 0.976 | 1.00 | n/a | 0.69 | 0.000 | 0.88 | 0.07 |
| three interests (5 + 5 + 5) | 18 | one centroid | 0.939 | 0.941 | 0.81 | n/a | 0.73 | 0.000 | n/a | n/a |
| three interests (5 + 5 + 5) | 18 | previous axes | 0.983 | 0.986 | 0.85 | n/a | 0.73 | 0.078 | 0.67 | 0.11 |
| three interests (5 + 5 + 5) | 18 | profile | 0.994 | 0.995 | 0.85 | n/a | 0.71 | 0.000 | 0.84 | 0.16 |
| three interests (5 + 5 + 5) | 18 | profile, fits added (1, 0.5, 0.25) | 0.978 | 0.979 | 0.85 | n/a | 0.71 | 0.000 | 0.85 | 0.17 |
| three interests (5 + 5 + 5) | 18 | profile, best + 0.15 of second | 0.983 | 0.986 | 0.89 | n/a | 0.66 | 0.000 | 0.85 | 0.16 |
| three interests (5 + 5 + 5) | 18 | profile, row varied by interest | 0.989 | 0.991 | 0.94 | n/a | 0.70 | 0.000 | 0.84 | 0.16 |
| tiny (2 works) | 18 | one centroid | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a |
| tiny (2 works) | 18 | previous axes | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.050 | 0.53 | 0.01 |
| tiny (2 works) | 18 | profile | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| tiny (2 works) | 18 | profile, fits added (1, 0.5, 0.25) | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| tiny (2 works) | 18 | profile, best + 0.15 of second | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| tiny (2 works) | 18 | profile, row varied by interest | 0.917 | 0.930 | 1.00 | n/a | 1.00 | 0.000 | 0.68 | 0.07 |
| two interests (6 + 6) | 18 | one centroid | 0.972 | 0.974 | 0.89 | n/a | 0.71 | 0.000 | n/a | n/a |
| two interests (6 + 6) | 18 | previous axes | 1.000 | 1.000 | 0.94 | n/a | 0.79 | 0.072 | 0.71 | 0.08 |
| two interests (6 + 6) | 18 | profile | 1.000 | 1.000 | 0.94 | n/a | 0.78 | 0.000 | 0.86 | 0.10 |
| two interests (6 + 6) | 18 | profile, fits added (1, 0.5, 0.25) | 0.994 | 0.988 | 0.94 | n/a | 0.76 | 0.000 | 0.87 | 0.12 |
| two interests (6 + 6) | 18 | profile, best + 0.15 of second | 0.994 | 0.996 | 0.92 | n/a | 0.74 | 0.000 | 0.86 | 0.11 |
| two interests (6 + 6) | 18 | profile, row varied by interest | 1.000 | 1.000 | 0.97 | n/a | 0.83 | 0.000 | 0.86 | 0.10 |
| **All** | 111 | one centroid | 0.945 | 0.952 | 0.87 | 0.61 | 0.79 | 0.000 | n/a | n/a |
| **All** | 111 | previous axes | 0.969 | 0.976 | 0.87 | 0.64 | 0.80 | 0.106 | 0.66 | 0.06 |
| **All** | 111 | profile | 0.971 | 0.977 | 0.89 | 0.78 | 0.77 | 0.000 | 0.80 | 0.10 |
| **All** | 111 | profile, fits added (1, 0.5, 0.25) | 0.968 | 0.973 | 0.89 | 0.58 | 0.76 | 0.000 | 0.82 | 0.12 |
| **All** | 111 | profile, best + 0.15 of second | 0.968 | 0.975 | 0.91 | 0.81 | 0.75 | 0.000 | 0.80 | 0.11 |
| **All** | 111 | profile, row varied by interest | 0.973 | 0.978 | 0.94 | 0.78 | 0.77 | 0.000 | 0.80 | 0.10 |

Panicked at `crates/bookclerk-discover/src/taste_eval.rs:881:5:` with `0.1002684855926865`.

</details>

## 7. Supplementary: books with no genre line kept

The same join, but books with no genre line are kept too: 880 works and 753
candidates on Bekko, 867 / 740 on Harrier. Under A1 and A2 those books are
embedded as their title alone (A2 falls back to the title, §2). Under A0
and A1S they are title and authors.

- This is not the run 7 fixture shape, and it is not committed.
- It's the only place A1S can differ from A1.

Profile method, all tastes:

| Model | Format | NDCG@10 | New-author recall@10 | Seed authors in top 10 |
| --- | --- | --- | --- | --- |
| bekko-a8m | A0 | 0.960 | 0.955 | 0.63 |
| bekko-a8m | A1 | 0.943 | 0.920 | 0.57 |
| bekko-a8m | A2 | 0.941 | 0.928 | 0.58 |
| bekko-a8m | A1S | 0.963 | 0.955 | 0.58 |
| harrier-270m-q4 | A0 | 0.978 | 0.969 | 0.64 |
| harrier-270m-q4 | A1 | 0.974 | 0.966 | 0.58 |
| harrier-270m-q4 | A2 | 0.966 | 0.960 | 0.57 |
| harrier-270m-q4 | A1S | 0.977 | 0.973 | 0.58 |

With the bare books present as distractors, against A0 in the same export:

- **A1:** Bekko loses 0.017 NDCG and 0.035 recall, Harrier 0.004 and 0.003.
- **A2:** Bekko loses 0.019 NDCG and 0.027 recall, Harrier 0.012 and 0.009.
- **A1S:** gives the same numbers as in §5. Its NDCG is within 0.001 of A0
  and its recall is at or above A0, on both models.

<details><summary>Full tables (supplementary)</summary>

#### bekko-a8m

| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors in top 10, ranked with author points | Top 10 kept when author points are added |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A0 | **All** | 127 | one centroid | 0.944 | 0.909 | 0.53 | n/a | 0.95 | 0.34 |
| A0 | **All** | 127 | profile | 0.960 | 0.955 | 0.63 | 0.26 | 0.88 | 0.53 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 0.933 | 0.33 | n/a | 1.00 | 0.20 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.57 | 0.00 | 0.97 | 0.49 |
| A0 | large and small (10 + 2) | 18 | one centroid | 0.961 | 0.933 | 0.61 | n/a | 0.98 | 0.30 |
| A0 | large and small (10 + 2) | 18 | profile | 0.961 | 0.961 | 0.64 | 0.28 | 0.87 | 0.46 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.943 | 0.906 | 0.51 | n/a | 1.00 | 0.24 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.988 | 0.994 | 0.63 | 0.43 | 0.95 | 0.48 |
| A0 | no leaning (1 work of each kind) | 3 | one centroid | 0.865 | 0.833 | 0.30 | n/a | 1.00 | 0.11 |
| A0 | no leaning (1 work of each kind) | 3 | profile | 0.944 | 1.000 | 0.90 | 0.50 | 1.00 | 0.67 |
| A0 | one author's run (6 + 2 others) | 8 | one centroid | 0.992 | 1.000 | 0.55 | n/a | 0.97 | 0.47 |
| A0 | one author's run (6 + 2 others) | 8 | profile | 0.958 | 1.000 | 0.66 | 0.67 | 0.95 | 0.38 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.937 | 0.880 | 0.74 | n/a | 1.00 | 0.30 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.875 | 0.980 | 0.86 | 0.42 | 1.00 | 0.50 |
| A0 | one interest (8 works) | 18 | one centroid | 0.950 | 0.928 | 0.58 | n/a | 0.99 | 0.41 |
| A0 | one interest (8 works) | 18 | profile | 0.943 | 0.933 | 0.64 | 0.26 | 0.87 | 0.58 |
| A0 | three interests (5 + 5 + 5) | 18 | one centroid | 0.914 | 0.878 | 0.46 | n/a | 1.00 | 0.18 |
| A0 | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 0.994 | 0.67 | 0.24 | 1.00 | 0.37 |
| A0 | tiny (2 works) | 18 | one centroid | 0.909 | 0.850 | 0.44 | n/a | 0.67 | 0.65 |
| A0 | tiny (2 works) | 18 | profile | 0.909 | 0.850 | 0.44 | 0.06 | 0.56 | 0.80 |
| A0 | two interests (6 + 6) | 18 | one centroid | 0.971 | 0.933 | 0.56 | n/a | 1.00 | 0.28 |
| A0 | two interests (6 + 6) | 18 | profile | 0.988 | 0.956 | 0.68 | 0.06 | 0.94 | 0.55 |
| A1 | **All** | 127 | one centroid | 0.936 | 0.899 | 0.48 | n/a | 0.94 | 0.31 |
| A1 | **All** | 127 | profile | 0.943 | 0.920 | 0.57 | 0.24 | 0.87 | 0.50 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 0.967 | 0.30 | n/a | 1.00 | 0.18 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 0.933 | 0.60 | 0.00 | 0.97 | 0.51 |
| A1 | large and small (10 + 2) | 18 | one centroid | 0.952 | 0.917 | 0.56 | n/a | 0.98 | 0.29 |
| A1 | large and small (10 + 2) | 18 | profile | 0.950 | 0.889 | 0.56 | 0.25 | 0.91 | 0.37 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.960 | 0.917 | 0.47 | n/a | 1.00 | 0.23 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.975 | 0.967 | 0.53 | 0.42 | 0.92 | 0.43 |
| A1 | no leaning (1 work of each kind) | 3 | one centroid | 0.884 | 0.833 | 0.20 | n/a | 1.00 | 0.05 |
| A1 | no leaning (1 work of each kind) | 3 | profile | 0.944 | 1.000 | 0.77 | 0.50 | 1.00 | 0.53 |
| A1 | one author's run (6 + 2 others) | 8 | one centroid | 0.992 | 0.988 | 0.45 | n/a | 0.97 | 0.32 |
| A1 | one author's run (6 + 2 others) | 8 | profile | 0.922 | 0.975 | 0.65 | 0.62 | 0.95 | 0.42 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.880 | 0.66 | n/a | 1.00 | 0.27 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.881 | 0.940 | 0.84 | 0.33 | 1.00 | 0.51 |
| A1 | one interest (8 works) | 18 | one centroid | 0.924 | 0.906 | 0.54 | n/a | 0.98 | 0.36 |
| A1 | one interest (8 works) | 18 | profile | 0.922 | 0.894 | 0.58 | 0.25 | 0.83 | 0.55 |
| A1 | three interests (5 + 5 + 5) | 18 | one centroid | 0.917 | 0.883 | 0.40 | n/a | 1.00 | 0.13 |
| A1 | three interests (5 + 5 + 5) | 18 | profile | 0.973 | 0.967 | 0.61 | 0.24 | 1.00 | 0.33 |
| A1 | tiny (2 works) | 18 | one centroid | 0.871 | 0.811 | 0.43 | n/a | 0.64 | 0.68 |
| A1 | tiny (2 works) | 18 | profile | 0.871 | 0.811 | 0.43 | 0.06 | 0.53 | 0.84 |
| A1 | two interests (6 + 6) | 18 | one centroid | 0.964 | 0.928 | 0.54 | n/a | 1.00 | 0.25 |
| A1 | two interests (6 + 6) | 18 | profile | 0.981 | 0.944 | 0.59 | 0.04 | 0.94 | 0.48 |
| A1S | **All** | 127 | one centroid | 0.946 | 0.909 | 0.49 | n/a | 0.94 | 0.31 |
| A1S | **All** | 127 | profile | 0.963 | 0.955 | 0.58 | 0.24 | 0.87 | 0.50 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 0.967 | 0.30 | n/a | 1.00 | 0.18 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.60 | 0.00 | 0.97 | 0.51 |
| A1S | large and small (10 + 2) | 18 | one centroid | 0.959 | 0.928 | 0.57 | n/a | 0.98 | 0.29 |
| A1S | large and small (10 + 2) | 18 | profile | 0.974 | 0.950 | 0.58 | 0.25 | 0.91 | 0.39 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.960 | 0.917 | 0.47 | n/a | 1.00 | 0.21 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.991 | 0.994 | 0.54 | 0.42 | 0.92 | 0.43 |
| A1S | no leaning (1 work of each kind) | 3 | one centroid | 0.884 | 0.833 | 0.20 | n/a | 1.00 | 0.05 |
| A1S | no leaning (1 work of each kind) | 3 | profile | 0.944 | 1.000 | 0.77 | 0.50 | 1.00 | 0.53 |
| A1S | one author's run (6 + 2 others) | 8 | one centroid | 0.992 | 0.988 | 0.45 | n/a | 0.97 | 0.32 |
| A1S | one author's run (6 + 2 others) | 8 | profile | 0.953 | 1.000 | 0.65 | 0.62 | 0.95 | 0.42 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.880 | 0.66 | n/a | 1.00 | 0.24 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.881 | 0.980 | 0.84 | 0.33 | 1.00 | 0.51 |
| A1S | one interest (8 works) | 18 | one centroid | 0.952 | 0.928 | 0.56 | n/a | 0.97 | 0.37 |
| A1S | one interest (8 works) | 18 | profile | 0.951 | 0.939 | 0.58 | 0.25 | 0.84 | 0.53 |
| A1S | three interests (5 + 5 + 5) | 18 | one centroid | 0.917 | 0.883 | 0.40 | n/a | 1.00 | 0.13 |
| A1S | three interests (5 + 5 + 5) | 18 | profile | 0.996 | 0.994 | 0.63 | 0.24 | 1.00 | 0.35 |
| A1S | tiny (2 works) | 18 | one centroid | 0.909 | 0.844 | 0.43 | n/a | 0.65 | 0.67 |
| A1S | tiny (2 works) | 18 | profile | 0.909 | 0.844 | 0.43 | 0.06 | 0.53 | 0.84 |
| A1S | two interests (6 + 6) | 18 | one centroid | 0.964 | 0.928 | 0.54 | n/a | 1.00 | 0.25 |
| A1S | two interests (6 + 6) | 18 | profile | 0.981 | 0.967 | 0.59 | 0.04 | 0.94 | 0.48 |
| A2 | **All** | 127 | one centroid | 0.945 | 0.917 | 0.47 | n/a | 0.94 | 0.31 |
| A2 | **All** | 127 | profile | 0.941 | 0.928 | 0.58 | 0.24 | 0.87 | 0.50 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 1.000 | 0.33 | n/a | 1.00 | 0.20 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.57 | 0.00 | 1.00 | 0.44 |
| A2 | large and small (10 + 2) | 18 | one centroid | 0.957 | 0.939 | 0.56 | n/a | 0.97 | 0.30 |
| A2 | large and small (10 + 2) | 18 | profile | 0.924 | 0.894 | 0.59 | 0.29 | 0.91 | 0.42 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.969 | 0.917 | 0.47 | n/a | 1.00 | 0.24 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.975 | 0.972 | 0.53 | 0.40 | 0.92 | 0.44 |
| A2 | no leaning (1 work of each kind) | 3 | one centroid | 0.945 | 0.933 | 0.27 | n/a | 1.00 | 0.10 |
| A2 | no leaning (1 work of each kind) | 3 | profile | 0.931 | 1.000 | 0.87 | 0.50 | 1.00 | 0.67 |
| A2 | one author's run (6 + 2 others) | 8 | one centroid | 1.000 | 0.988 | 0.45 | n/a | 0.97 | 0.34 |
| A2 | one author's run (6 + 2 others) | 8 | profile | 0.930 | 0.975 | 0.61 | 0.69 | 0.92 | 0.45 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.923 | 0.860 | 0.56 | n/a | 1.00 | 0.26 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.835 | 0.920 | 0.82 | 0.42 | 1.00 | 0.44 |
| A2 | one interest (8 works) | 18 | one centroid | 0.929 | 0.917 | 0.55 | n/a | 0.97 | 0.38 |
| A2 | one interest (8 works) | 18 | profile | 0.929 | 0.900 | 0.57 | 0.18 | 0.83 | 0.55 |
| A2 | three interests (5 + 5 + 5) | 18 | one centroid | 0.930 | 0.911 | 0.36 | n/a | 1.00 | 0.11 |
| A2 | three interests (5 + 5 + 5) | 18 | profile | 0.993 | 0.972 | 0.60 | 0.22 | 1.00 | 0.33 |
| A2 | tiny (2 works) | 18 | one centroid | 0.874 | 0.844 | 0.42 | n/a | 0.63 | 0.67 |
| A2 | tiny (2 works) | 18 | profile | 0.874 | 0.844 | 0.42 | 0.06 | 0.53 | 0.82 |
| A2 | two interests (6 + 6) | 18 | one centroid | 0.980 | 0.939 | 0.51 | n/a | 1.00 | 0.24 |
| A2 | two interests (6 + 6) | 18 | profile | 0.981 | 0.944 | 0.64 | 0.04 | 0.95 | 0.48 |

#### harrier-270m-q4

| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors in top 10, ranked with author points | Top 10 kept when author points are added |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A0 | **All** | 128 | one centroid | 0.958 | 0.955 | 0.54 | n/a | 0.97 | 0.32 |
| A0 | **All** | 128 | profile | 0.978 | 0.969 | 0.64 | 0.24 | 0.91 | 0.49 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.979 | 1.000 | 0.20 | n/a | 1.00 | 0.12 |
| A0 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 1.000 | 0.40 | 0.00 | 1.00 | 0.27 |
| A0 | large and small (10 + 2) | 18 | one centroid | 0.953 | 0.978 | 0.58 | n/a | 1.00 | 0.26 |
| A0 | large and small (10 + 2) | 18 | profile | 0.972 | 0.950 | 0.76 | 0.20 | 0.93 | 0.47 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.945 | 0.917 | 0.53 | n/a | 0.98 | 0.25 |
| A0 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.996 | 0.978 | 0.56 | 0.31 | 0.92 | 0.45 |
| A0 | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.37 | n/a | 1.00 | 0.23 |
| A0 | no leaning (1 work of each kind) | 3 | profile | 0.942 | 1.000 | 0.63 | 0.00 | 0.83 | 0.67 |
| A0 | one author's run (6 + 2 others) | 9 | one centroid | 0.993 | 1.000 | 0.54 | n/a | 0.94 | 0.47 |
| A0 | one author's run (6 + 2 others) | 9 | profile | 0.991 | 0.989 | 0.56 | 0.83 | 0.93 | 0.44 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.980 | 0.78 | n/a | 1.00 | 0.37 |
| A0 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.955 | 0.980 | 0.70 | 0.30 | 1.00 | 0.23 |
| A0 | one interest (8 works) | 18 | one centroid | 0.969 | 0.972 | 0.56 | n/a | 0.97 | 0.32 |
| A0 | one interest (8 works) | 18 | profile | 0.980 | 0.956 | 0.60 | 0.22 | 0.87 | 0.54 |
| A0 | three interests (5 + 5 + 5) | 18 | one centroid | 0.958 | 0.956 | 0.48 | n/a | 1.00 | 0.18 |
| A0 | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 1.000 | 0.73 | 0.16 | 0.98 | 0.40 |
| A0 | tiny (2 works) | 18 | one centroid | 0.930 | 0.911 | 0.52 | n/a | 0.89 | 0.56 |
| A0 | tiny (2 works) | 18 | profile | 0.930 | 0.911 | 0.52 | 0.24 | 0.72 | 0.71 |
| A0 | two interests (6 + 6) | 18 | one centroid | 0.972 | 0.956 | 0.55 | n/a | 1.00 | 0.34 |
| A0 | two interests (6 + 6) | 18 | profile | 1.000 | 0.994 | 0.73 | 0.09 | 0.98 | 0.50 |
| A1 | **All** | 128 | one centroid | 0.953 | 0.952 | 0.49 | n/a | 0.97 | 0.29 |
| A1 | **All** | 128 | profile | 0.974 | 0.966 | 0.58 | 0.24 | 0.88 | 0.47 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.979 | 0.967 | 0.20 | n/a | 1.00 | 0.11 |
| A1 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 0.974 | 1.000 | 0.37 | 0.00 | 0.97 | 0.30 |
| A1 | large and small (10 + 2) | 18 | one centroid | 0.948 | 0.978 | 0.55 | n/a | 1.00 | 0.24 |
| A1 | large and small (10 + 2) | 18 | profile | 0.974 | 0.950 | 0.68 | 0.20 | 0.92 | 0.41 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.940 | 0.911 | 0.49 | n/a | 0.98 | 0.22 |
| A1 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.992 | 0.994 | 0.52 | 0.30 | 0.83 | 0.51 |
| A1 | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.20 | n/a | 1.00 | 0.11 |
| A1 | no leaning (1 work of each kind) | 3 | profile | 0.937 | 1.000 | 0.47 | 0.00 | 0.80 | 0.53 |
| A1 | one author's run (6 + 2 others) | 9 | one centroid | 0.985 | 0.989 | 0.52 | n/a | 0.94 | 0.44 |
| A1 | one author's run (6 + 2 others) | 9 | profile | 0.975 | 0.967 | 0.52 | 0.85 | 0.93 | 0.42 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.980 | 0.72 | n/a | 1.00 | 0.32 |
| A1 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.968 | 1.000 | 0.64 | 0.27 | 0.98 | 0.26 |
| A1 | one interest (8 works) | 18 | one centroid | 0.973 | 0.978 | 0.52 | n/a | 0.97 | 0.29 |
| A1 | one interest (8 works) | 18 | profile | 0.976 | 0.950 | 0.58 | 0.25 | 0.84 | 0.53 |
| A1 | three interests (5 + 5 + 5) | 18 | one centroid | 0.941 | 0.956 | 0.44 | n/a | 1.00 | 0.17 |
| A1 | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 1.000 | 0.67 | 0.16 | 0.98 | 0.38 |
| A1 | tiny (2 works) | 18 | one centroid | 0.916 | 0.894 | 0.44 | n/a | 0.89 | 0.46 |
| A1 | tiny (2 works) | 18 | profile | 0.916 | 0.894 | 0.44 | 0.24 | 0.67 | 0.67 |
| A1 | two interests (6 + 6) | 18 | one centroid | 0.974 | 0.956 | 0.51 | n/a | 1.00 | 0.29 |
| A1 | two interests (6 + 6) | 18 | profile | 1.000 | 0.983 | 0.68 | 0.09 | 0.98 | 0.43 |
| A1S | **All** | 128 | one centroid | 0.955 | 0.954 | 0.49 | n/a | 0.97 | 0.29 |
| A1S | **All** | 128 | profile | 0.977 | 0.973 | 0.58 | 0.24 | 0.88 | 0.47 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.979 | 0.967 | 0.20 | n/a | 1.00 | 0.11 |
| A1S | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 0.974 | 1.000 | 0.37 | 0.00 | 0.97 | 0.30 |
| A1S | large and small (10 + 2) | 18 | one centroid | 0.948 | 0.978 | 0.55 | n/a | 1.00 | 0.24 |
| A1S | large and small (10 + 2) | 18 | profile | 0.974 | 0.961 | 0.68 | 0.20 | 0.92 | 0.41 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.940 | 0.911 | 0.49 | n/a | 0.98 | 0.22 |
| A1S | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.992 | 0.994 | 0.52 | 0.30 | 0.83 | 0.51 |
| A1S | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.20 | n/a | 1.00 | 0.11 |
| A1S | no leaning (1 work of each kind) | 3 | profile | 0.937 | 1.000 | 0.47 | 0.00 | 0.80 | 0.53 |
| A1S | one author's run (6 + 2 others) | 9 | one centroid | 0.985 | 0.989 | 0.52 | n/a | 0.94 | 0.44 |
| A1S | one author's run (6 + 2 others) | 9 | profile | 0.991 | 0.989 | 0.53 | 0.85 | 0.93 | 0.43 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.934 | 0.980 | 0.72 | n/a | 1.00 | 0.32 |
| A1S | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.968 | 1.000 | 0.64 | 0.27 | 0.98 | 0.26 |
| A1S | one interest (8 works) | 18 | one centroid | 0.973 | 0.978 | 0.52 | n/a | 0.97 | 0.29 |
| A1S | one interest (8 works) | 18 | profile | 0.976 | 0.950 | 0.58 | 0.25 | 0.84 | 0.53 |
| A1S | three interests (5 + 5 + 5) | 18 | one centroid | 0.941 | 0.956 | 0.44 | n/a | 1.00 | 0.17 |
| A1S | three interests (5 + 5 + 5) | 18 | profile | 0.995 | 1.000 | 0.67 | 0.16 | 0.98 | 0.38 |
| A1S | tiny (2 works) | 18 | one centroid | 0.930 | 0.911 | 0.44 | n/a | 0.89 | 0.46 |
| A1S | tiny (2 works) | 18 | profile | 0.930 | 0.911 | 0.44 | 0.24 | 0.67 | 0.66 |
| A1S | two interests (6 + 6) | 18 | one centroid | 0.974 | 0.956 | 0.51 | n/a | 1.00 | 0.29 |
| A1S | two interests (6 + 6) | 18 | profile | 1.000 | 0.994 | 0.68 | 0.09 | 0.98 | 0.43 |
| A2 | **All** | 128 | one centroid | 0.958 | 0.955 | 0.47 | n/a | 0.97 | 0.27 |
| A2 | **All** | 128 | profile | 0.966 | 0.960 | 0.57 | 0.24 | 0.89 | 0.47 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 0.955 | 1.000 | 0.23 | n/a | 1.00 | 0.15 |
| A2 | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 0.974 | 1.000 | 0.37 | 0.00 | 1.00 | 0.28 |
| A2 | large and small (10 + 2) | 18 | one centroid | 0.969 | 0.994 | 0.51 | n/a | 1.00 | 0.22 |
| A2 | large and small (10 + 2) | 18 | profile | 0.965 | 0.950 | 0.66 | 0.21 | 0.92 | 0.41 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | one centroid | 0.947 | 0.917 | 0.49 | n/a | 0.98 | 0.22 |
| A2 | library books and wishes (10 light + 3 heavy) | 18 | profile | 0.991 | 0.978 | 0.53 | 0.30 | 0.87 | 0.49 |
| A2 | no leaning (1 work of each kind) | 3 | one centroid | 1.000 | 1.000 | 0.17 | n/a | 1.00 | 0.09 |
| A2 | no leaning (1 work of each kind) | 3 | profile | 0.946 | 1.000 | 0.60 | 0.00 | 0.97 | 0.47 |
| A2 | one author's run (6 + 2 others) | 9 | one centroid | 0.986 | 1.000 | 0.49 | n/a | 0.94 | 0.41 |
| A2 | one author's run (6 + 2 others) | 9 | profile | 0.952 | 0.978 | 0.54 | 0.82 | 0.93 | 0.43 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | one centroid | 0.937 | 1.000 | 0.72 | n/a | 1.00 | 0.28 |
| A2 | one author, two kinds (2 + 2, and 3 + 3 by others) | 5 | profile | 0.958 | 1.000 | 0.62 | 0.27 | 1.00 | 0.22 |
| A2 | one interest (8 works) | 18 | one centroid | 0.977 | 0.978 | 0.52 | n/a | 0.97 | 0.30 |
| A2 | one interest (8 works) | 18 | profile | 0.983 | 0.950 | 0.57 | 0.20 | 0.84 | 0.57 |
| A2 | three interests (5 + 5 + 5) | 18 | one centroid | 0.952 | 0.950 | 0.40 | n/a | 1.00 | 0.15 |
| A2 | three interests (5 + 5 + 5) | 18 | profile | 0.975 | 0.983 | 0.64 | 0.18 | 0.99 | 0.35 |
| A2 | tiny (2 works) | 18 | one centroid | 0.912 | 0.883 | 0.43 | n/a | 0.88 | 0.45 |
| A2 | tiny (2 works) | 18 | profile | 0.912 | 0.883 | 0.43 | 0.24 | 0.66 | 0.67 |
| A2 | two interests (6 + 6) | 18 | one centroid | 0.979 | 0.956 | 0.49 | n/a | 1.00 | 0.26 |
| A2 | two interests (6 + 6) | 18 | profile | 0.980 | 0.983 | 0.65 | 0.09 | 0.98 | 0.44 |

</details>

## 8. Timings

These are the times of each run. The waits in §3 set lower bounds:

- Phase 1 waited at least 180 s, so the first calibrated profile wasn't
  timed this run.
- "Wishes settled" waited at least 90 s.

| Model | Format | Install + seed | Start to health | Start to phase 1 settled | Visitor shelves settled | Last wish to settled | Daemon total |
| --- | --- | --- | --- | --- | --- | --- | --- |
| bekko-a8m | A0 | 14.6 s | 3.5 s | 184.0 s | 24.1 s | 101.0 s | 417.3 s |
| bekko-a8m | A1 | 15.9 s | 3.5 s | 184.2 s | 28.2 s | 100.9 s | 418.3 s |
| bekko-a8m | A2 | 15.6 s | 3.5 s | 184.0 s | 28.2 s | 101.0 s | 419.5 s |
| bekko-a8m | A1S | 15.3 s | 3.5 s | 184.0 s | 28.2 s | 101.0 s | 414.3 s |
| harrier-270m-q4 | A0 | 15.0 s | 3.5 s | 184.0 s | 62.2 s | 100.9 s | 459.9 s |
| harrier-270m-q4 | A1 | 14.9 s | 3.5 s | 183.9 s | 58.2 s | 100.9 s | 454.1 s |
| harrier-270m-q4 | A2 | 17.6 s | 3.5 s | 184.0 s | 62.2 s | 100.9 s | 458.2 s |
| harrier-270m-q4 | A1S | 16.8 s | 3.5 s | 184.0 s | 60.2 s | 182.1 s | 537.8 s |

Other timings:

- The debug build took 306 s, on target artifacts reflinked from the main
  checkout.
- Each wish search took 4–15 s.
- The visitor's shelves settled in 24–28 s on Bekko and 58–62 s on Harrier.

## 9. Anything odd

1. **Search order follows the taste, so two wishes landed on other editions
   in the first attempts.**
   - In the first Bekko A0 run, "Murder on the Orient Express" took the
     `[Movie Tie-in]` edition. Its genre line is "Literature & Fiction;
     Anthologies & Short Stories; …".
   - In the first Harrier A1S run, "Hyperion" took "Hyperion & Endymion 1".
   - The driver then preferred an exact title match, and both runs were
     repeated. All eight runs in the files wished the same 12 editions.
2. **Harrier A1S needed a third run.** In its second run the visitor's
   candidates were only partly embedded when the jobs went quiet: 702 model
   text vectors against 882 stand-in ones. Only 404 candidates joined, too few
   for four kinds, and the harness refused ("the fixture has books of four
   kinds").
   - The third run waited until the model had caught up (881 against 883).
   - Bekko A1 also ended slightly behind (838 against 862). It was not
     repeated.
3. **Identical texts share a hash.**
   - Under A1 and A2, "Mistborn 1: The Final Empire 1 of 3" and "2 of 3"
     have the same text, so the text log named both works after the first.
   - The join gives each work of such a group its own logged fields. Their
     vectors are identical, so nothing is lost: 12–14 relabelled works for
     each format, the rest of them books with no genre line.
   - Under A2, the same goes for candidates. Store editions with the same
     genre line and description collapse into one vector.
4. **The visitor's profile changes shape with the format** (§4):
   - On Bekko A2 the visitor has 4 axes, and the Fantasy and "San Francisco
     Chronicle" axes are gone. On Harrier A2 the visitor has 6 axes, with a
     2-book "Mistborn" axis.
   - On Harrier, Sam's axes are "Genre Fiction", "Perfect for Book Clubs",
     "Fiction - Literary" and, on A2, "Comedy & Humor". There is no Mystery
     axis.
   - Bekko's visitor names an axis "San Francisco Chronicle", a marketing
     phrase like run 8's "million copies sold".
5. **Harrier fails the `false_similar` guard on every format, A0 included.**
   That guard was set on Bekko.
6. **The harness cost lines** in `the_exported_tastes…` assume 384
   dimensions, but Harrier has 640. Not run here; noted for anyone reading
   the cost numbers.
7. **Logs:** no ERROR line in any of the 11 daemon logs. The usual WARN lines
   appeared: an unwrapped `master.key`, no session cgroup, and "slow
   response" from the storefronts.
8. **Clean-up:** every files dir was deleted after its export. At the end the
   worktree, its `target/` and the run directory were removed. No Docker was
   used.
