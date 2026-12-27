# Discover's evaluation: Bekko and bookclerk-a8m-1 side by side

One value: the same for both. `a > b`: Bekko, then the new model. Made by `cmp.py`. In the long runs the tables named "Run 7 fixture" use the committed Bekko vectors for both.

## small

### Names in the text (content_and_entity)

| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 | Author-pure axes | Seed authors in top 10, ranked with author points | Share of top 10 kept when author points are added | Seed authors in top 10, uncapped points (before) | Share kept, uncapped points (before) | Wanted kinds in top 10 with points (before) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| committed fixture (format 2) | **All** | 83 | one centroid | 0.953 > 0.977 | 0.924 > 0.963 | 0.35 > 0.40 | n/a | 0.86 > 0.83 | 0.44 > 0.51 | 0.87 > 0.84 | 0.42 > 0.49 | 0.88 (0.88) > 0.89 (0.88) |
| committed fixture (format 2) | **All** | 83 | profile | 0.973 > 0.989 | 0.954 > 0.980 | 0.46 > 0.47 | 0.25 > 0.24 | 0.64 > 0.66 | 0.80 > 0.79 | 0.73 | 0.69 | 0.96 (0.95) > 0.99 (0.97) |
| committed fixture (format 2) | eclectic, no author twice (4 + 4 + 4) | 3 | one centroid | 1.000 | 0.967 > 1.000 | 0.23 > 0.37 | n/a | 0.93 > 0.90 | 0.30 > 0.47 | 0.97 > 0.90 | 0.27 > 0.47 | 0.97 (0.93) > 1.00 (1.00) |
| committed fixture (format 2) | eclectic, no author twice (4 + 4 + 4) | 3 | profile | 1.000 | 0.967 > 1.000 | 0.50 > 0.60 | 0.00 | 0.77 > 0.90 | 0.73 > 0.70 | 0.83 > 0.90 | 0.67 > 0.70 | 1.00 (1.00) |
| committed fixture (format 2) | large and small (10 + 2) | 12 | one centroid | 0.927 > 0.972 | 0.917 > 0.958 | 0.35 > 0.41 | n/a | 0.98 > 0.94 | 0.28 > 0.42 | 0.98 > 0.94 | 0.26 > 0.36 | 0.82 (0.82) > 0.83 (0.83) |
| committed fixture (format 2) | large and small (10 + 2) | 12 | profile | 0.962 > 0.989 | 0.900 > 0.950 | 0.48 > 0.53 | 0.30 > 0.35 | 0.61 > 0.69 | 0.85 > 0.78 | 0.76 > 0.74 | 0.67 > 0.71 | 0.95 (0.92) > 0.98 (0.97) |
| committed fixture (format 2) | library books and wishes (10 light + 3 heavy) | 12 | one centroid | 0.977 > 1.000 | 0.933 > 0.967 | 0.38 > 0.42 | n/a | 0.80 > 0.82 | 0.53 > 0.56 | 0.84 > 0.83 | 0.47 > 0.53 | 0.94 (0.93) > 0.91 (0.91) |
| committed fixture (format 2) | library books and wishes (10 light + 3 heavy) | 12 | profile | 0.988 > 1.000 | 0.975 > 1.000 | 0.47 > 0.49 | 0.28 > 0.27 | 0.61 > 0.60 | 0.87 | 0.66 > 0.68 | 0.78 > 0.74 | 0.97 (0.97) > 1.00 (1.00) |
| committed fixture (format 2) | no leaning (1 work of each kind) | 3 | one centroid | 0.840 > 0.902 | 0.800 > 0.967 | 0.23 > 0.27 | n/a | 0.70 > 0.67 | 0.53 > 0.60 | 0.70 | 0.53 > 0.57 | 0.77 (0.77) > 0.83 (0.83) |
| committed fixture (format 2) | no leaning (1 work of each kind) | 3 | profile | 0.974 > 0.942 | 1.000 > 0.967 | 0.17 > 0.20 | 0.00 | 0.37 > 0.40 | 0.80 | 0.47 > 0.57 | 0.70 > 0.63 | 0.93 (0.90) > 0.90 (0.87) |
| committed fixture (format 2) | one author's run (6 + 2 others) | 5 | one centroid | 1.000 | 1.000 | 0.48 | n/a | 0.76 | 0.68 > 0.66 | 0.76 | 0.68 > 0.66 | 0.94 (0.94) |
| committed fixture (format 2) | one author's run (6 + 2 others) | 5 | profile | 1.000 | 1.000 | 0.44 | 0.77 | 0.54 > 0.58 | 0.82 | 0.74 | 0.54 > 0.56 | 1.00 (0.92) > 1.00 (0.96) |
| committed fixture (format 2) | one author, two kinds (2 + 2, and 3 + 3 by others) | 4 | one centroid | 0.897 > 0.930 | 0.825 > 0.850 | 0.43 | n/a | 1.00 | 0.38 > 0.43 | 1.00 | 0.38 > 0.43 | 0.93 (0.90) > 0.93 (0.93) |
| committed fixture (format 2) | one author, two kinds (2 + 2, and 3 + 3 by others) | 4 | profile | 0.943 > 1.000 | 0.975 > 1.000 | 0.70 > 0.57 | 0.44 > 0.50 | 0.90 > 0.88 | 0.72 > 0.62 | 0.97 | 0.62 > 0.53 | 0.95 (0.93) > 1.00 (0.95) |
| committed fixture (format 2) | one interest (8 works) | 12 | one centroid | 0.953 > 0.984 | 0.942 > 0.975 | 0.42 > 0.48 | n/a | 0.82 > 0.75 | 0.50 > 0.59 | 0.82 > 0.76 | 0.50 > 0.58 | 0.83 (0.83) > 0.88 (0.88) |
| committed fixture (format 2) | one interest (8 works) | 12 | profile | 0.952 > 0.993 | 0.950 > 0.975 | 0.47 > 0.43 | 0.17 > 0.18 | 0.60 > 0.53 | 0.86 > 0.88 | 0.73 > 0.68 | 0.71 > 0.68 | 0.93 (0.87) > 0.99 (0.93) |
| committed fixture (format 2) | three interests (5 + 5 + 5) | 8 | one centroid | 0.935 > 0.964 | 0.912 > 0.950 | 0.10 > 0.19 | n/a | 1.00 > 0.97 | 0.09 > 0.17 | 1.00 | 0.08 > 0.10 | 0.88 (0.86) > 0.89 (0.85) |
| committed fixture (format 2) | three interests (5 + 5 + 5) | 8 | profile | 1.000 | 1.000 | 0.42 > 0.51 | 0.31 > 0.20 | 0.90 > 0.92 | 0.52 > 0.59 | 0.96 > 0.94 | 0.44 > 0.55 | 1.00 (1.00) |
| committed fixture (format 2) | tiny (2 works) | 12 | one centroid | 0.961 > 0.958 | 0.933 > 0.942 | 0.38 | n/a | 0.61 > 0.55 | 0.78 > 0.83 | 0.61 > 0.56 | 0.78 > 0.83 | 0.91 (0.91) |
| committed fixture (format 2) | tiny (2 works) | 12 | profile | 0.961 > 0.958 | 0.933 > 0.942 | 0.38 | 0.17 | 0.39 > 0.41 | 0.99 > 0.97 | 0.44 | 0.94 | 0.95 (0.95) |
| committed fixture (format 2) | two interests (6 + 6) | 12 | one centroid | 0.976 > 1.000 | 0.925 > 0.992 | 0.37 > 0.44 | n/a | 0.99 | 0.31 > 0.36 | 1.00 | 0.27 > 0.33 | 0.88 (0.88) > 0.86 (0.84) |
| committed fixture (format 2) | two interests (6 + 6) | 12 | profile | 0.976 > 1.000 | 0.942 > 1.000 | 0.53 | 0.17 > 0.08 | 0.81 > 0.87 | 0.68 > 0.62 | 0.85 > 0.89 | 0.62 > 0.57 | 0.98 (0.99) > 1.00 (1.00) |

### Harder tastes

| Taste | Cases | Method | Wanted in top 10 | NDCG@10 | Recall@100 | Watched books in top 10 |
| --- | --- | --- | --- | --- | --- | --- |
| large household (34 works of 4 kinds) | 3 | one centroid | 0.90 > 1.00 | 0.928 > 1.000 | 0.27 > 0.25 | 0.13 > 0.10 |
| large household (34 works of 4 kinds) | 3 | profile | 1.00 | 1.000 | 0.32 | 0.00 > 0.20 |
| large household (34 works of 4 kinds) | 3 | profile, row shared by interest | 0.97 > 1.00 | 0.977 > 1.000 | 0.32 | 0.10 |
| large household (34 works of 4 kinds) | 3 | background of the invented corpus | 1.00 | 1.000 | 0.32 | 0.00 > 0.20 |
| low ratings dropped (8 liked) | 12 | one centroid | 0.95 > 0.98 | 0.959 > 0.989 | 0.85 > 0.88 | 0.00 |
| low ratings dropped (8 liked) | 12 | profile | 0.92 > 0.97 | 0.938 > 0.972 | 0.83 > 0.86 | 0.02 |
| low ratings dropped (8 liked) | 12 | profile, row shared by interest | 0.92 > 0.97 | 0.941 > 0.968 | 0.83 > 0.86 | 0.02 |
| low ratings dropped (8 liked) | 12 | background of the invented corpus | 0.98 > 0.97 | 0.985 > 0.983 | 0.83 > 0.87 | 0.02 |
| low ratings kept as held books (8 liked + 4) | 12 | one centroid | 0.94 > 1.00 | 0.955 > 1.000 | 0.85 > 0.88 | 0.01 > 0.02 |
| low ratings kept as held books (8 liked + 4) | 12 | profile | 0.70 > 0.73 | 0.763 > 0.791 | 0.51 > 0.49 | 0.27 > 0.28 |
| low ratings kept as held books (8 liked + 4) | 12 | profile, row shared by interest | 0.62 > 0.63 | 0.700 > 0.703 | 0.51 > 0.49 | 0.37 > 0.38 |
| low ratings kept as held books (8 liked + 4) | 12 | background of the invented corpus | 0.94 > 0.95 | 0.958 > 0.967 | 0.65 > 0.66 | 0.06 > 0.05 |
| wishes only (3 works) | 12 | one centroid | 0.97 > 1.00 | 0.974 > 1.000 | 0.84 > 0.86 | n/a |
| wishes only (3 works) | 12 | profile | 0.97 > 1.00 | 0.974 > 1.000 | 0.84 > 0.86 | n/a |
| wishes only (3 works) | 12 | profile, row shared by interest | 0.97 > 1.00 | 0.974 > 1.000 | 0.84 > 0.86 | n/a |
| wishes only (3 works) | 12 | background of the invented corpus | 0.97 > 1.00 | 0.974 > 1.000 | 0.84 > 0.86 | n/a |
| within a kind (4 works of one narrower label) | 15 | one centroid | 0.82 > 0.79 | 0.861 > 0.837 | 0.96 > 0.97 | 0.26 > 0.29 |
| within a kind (4 works of one narrower label) | 15 | profile | 0.88 > 0.81 | 0.904 > 0.854 | 0.97 | 0.21 > 0.27 |
| within a kind (4 works of one narrower label) | 15 | profile, row shared by interest | 0.88 > 0.81 | 0.902 > 0.857 | 0.97 | 0.21 > 0.27 |
| within a kind (4 works of one narrower label) | 15 | background of the invented corpus | 0.85 > 0.81 | 0.877 > 0.860 | 0.97 | 0.23 > 0.27 |

### Held-out tastes about names

| Text format | Taste | Cases | Method | NDCG@10 | New-author recall@10 | Seed authors in top 10 (semantic / with points / uncapped before) | Seed authors' other kinds in top 10 (semantic / with points / uncapped before) | Wanted kinds in top 10 (with points / uncapped before) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| committed fixture (format 2) | an author's long run (10 + 2 others) | 9 | one centroid | 1.000 | 1.000 | 0.67 / 1.00 / 1.00 > 0.68 / 1.00 / 1.00 | 0.00 / 0.20 / 0.20 > 0.00 / 0.19 / 0.20 | 0.80 / 0.80 > 0.81 / 0.80 |
| committed fixture (format 2) | an author's long run (10 + 2 others) | 9 | profile | 0.979 > 0.989 | 0.989 > 1.000 | 0.59 / 0.77 / 1.00 > 0.61 / 0.76 / 1.00 | 0.02 / 0.03 / 0.21 > 0.01 / 0.03 / 0.23 | 0.97 / 0.79 > 0.97 / 0.77 |
| committed fixture (format 2) | one author's kind, not their other kinds (2 to 3 + 3 others) | 9 | one centroid | 0.904 > 0.922 | 0.856 > 0.867 | 0.42 / 0.96 / 0.96 > 0.44 / 0.83 / 0.91 | 0.06 / 0.39 / 0.42 > 0.03 / 0.28 / 0.37 | 0.61 / 0.58 > 0.72 / 0.63 |
| committed fixture (format 2) | one author's kind, not their other kinds (2 to 3 + 3 others) | 9 | profile | 0.947 > 0.902 | 0.878 > 0.856 | 0.40 / 0.48 / 0.68 > 0.43 / 0.46 / 0.68 | 0.02 / 0.02 / 0.14 > 0.03 / 0.03 / 0.18 | 0.93 / 0.83 > 0.88 / 0.82 |

### Judged search queries

| Queries | Judged | Method | Wanted in top 10 | NDCG@10 | Mean reciprocal rank | Wanted book first |
| --- | --- | --- | --- | --- | --- | --- |
| **All** | 37 | by meaning | 0.80 > 0.88 | 0.796 > 0.861 | 0.86 > 0.91 | 0.81 > 0.86 |
| **All** | 37 | by shared words | 0.31 | 0.302 | 0.40 | 0.27 |
| known item | 9 | by meaning | 0.67 > 0.89 | 0.626 > 0.751 | 0.63 > 0.70 | 0.56 |
| known item | 9 | by shared words | 0.00 | 0.000 | 0.01 | 0.00 |
| label | 7 | by meaning | 1.00 > 0.97 | 1.000 > 0.981 | 1.00 | 1.00 |
| label | 7 | by shared words | 0.67 | 0.638 | 0.64 | 0.43 |
| other language | 7 | by meaning | 0.77 | 0.761 > 0.807 | 0.83 > 1.00 | 0.71 > 1.00 |
| other language | 7 | by shared words | 0.13 | 0.144 | 0.36 | 0.29 |
| paraphrase | 14 | by meaning | 0.80 > 0.89 | 0.822 > 0.899 | 0.95 | 0.93 |
| paraphrase | 14 | by shared words | 0.41 | 0.407 | 0.54 | 0.36 |

### Tastes, the main table

| Taste | Cases | Method | Recall@10 | NDCG@10 | Interests in top 10 | Small interest in top 10 | Stability | Score shift with half the candidates | Similar: own kind | Similar: other kind | Given an axis |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | 12 | one centroid | 0.908 > 0.958 | 0.927 > 0.972 | 0.58 > 0.54 | 0.17 > 0.08 | 0.84 > 0.86 | 0.000 | n/a | n/a | 1.00 |
| large and small (10 + 2) | 12 | previous axes | 0.908 > 0.992 | 0.930 > 0.995 | 0.62 > 0.58 | 0.25 > 0.17 | 0.68 > 0.81 | 0.149 > 0.256 | 0.64 > 0.69 | 0.04 | 1.00 |
| large and small (10 + 2) | 12 | profile | 0.950 > 0.983 | 0.962 > 0.989 | 0.88 | 0.83 > 0.75 | 0.73 | 0.000 | 0.50 > 0.45 | 0.04 > 0.00 | 1.00 |
| large and small (10 + 2) | 12 | profile, fits added (1, 0.5, 0.25) | 0.950 > 0.992 | 0.961 > 0.994 | 0.83 | 0.67 | 0.72 | 0.000 | 0.51 > 0.45 | 0.04 > 0.00 | 1.00 |
| large and small (10 + 2) | 12 | profile, best + 0.15 of second | 0.950 > 0.983 | 0.961 > 0.989 | 0.83 > 0.88 | 0.75 | 0.72 > 0.76 | 0.000 | 0.50 > 0.45 | 0.04 > 0.00 | 1.00 |
| large and small (10 + 2) | 12 | profile, row shared by interest | 0.925 > 0.967 | 0.943 > 0.976 | 1.00 > 0.96 | 1.00 > 0.92 | 0.77 > 0.76 | 0.000 | 0.50 > 0.45 | 0.04 > 0.00 | 1.00 |
| large and small (10 + 2) | 12 | profile, plain cosine to the nearest axis | 0.967 > 1.000 | 0.977 > 1.000 | 0.75 > 0.79 | 0.50 > 0.58 | 0.83 > 0.82 | 0.000 | n/a | n/a | 1.00 |
| large and small (10 + 2) | 12 | background of the invented corpus | 0.958 > 0.992 | 0.971 > 0.994 | 0.75 > 0.83 | 0.50 > 0.67 | 0.75 > 0.77 | 0.000 | 0.69 > 0.74 | 0.04 | 1.00 |
| large and small (10 + 2) | 12 | background of real books, every kind | 0.950 > 1.000 | 0.966 > 1.000 | 0.62 > 0.67 | 0.25 > 0.33 | 0.78 > 0.81 | 0.000 | 0.29 > 0.35 | 0.00 > 0.01 | 1.00 |
| large and small (10 + 2) | 12 | background of real books, the taste's kinds | 0.942 > 0.958 | 0.956 > 0.968 | 0.67 > 0.62 | 0.33 > 0.25 | 0.74 > 0.78 | 0.000 | 0.12 > 0.14 | 0.00 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | one centroid | 0.975 > 1.000 | 0.977 > 1.000 | 0.96 | 1.00 | 0.78 > 0.74 | 0.000 | n/a | n/a | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | previous axes | 0.983 | 0.985 > 0.972 | 0.67 > 0.62 | 1.00 | 0.91 > 0.89 | 0.097 > 0.109 | 0.68 > 0.74 | 0.02 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | profile | 0.983 > 1.000 | 0.988 > 1.000 | 0.75 | 0.92 | 0.87 > 0.86 | 0.000 | 0.47 > 0.44 | 0.00 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | profile, fits added (1, 0.5, 0.25) | 0.992 > 1.000 | 0.993 > 1.000 | 0.88 > 0.79 | 1.00 > 0.92 | 0.79 > 0.80 | 0.000 | 0.48 > 0.44 | 0.00 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | profile, best + 0.15 of second | 0.983 > 1.000 | 0.988 > 1.000 | 0.75 | 0.92 | 0.85 > 0.84 | 0.000 | 0.47 > 0.44 | 0.00 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | profile, row shared by interest | 0.992 > 1.000 | 0.993 > 1.000 | 0.96 | 0.92 | 0.78 > 0.79 | 0.000 | 0.47 > 0.44 | 0.00 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | profile, plain cosine to the nearest axis | 0.942 > 0.975 | 0.952 > 0.975 | 0.54 > 0.62 | 1.00 | 0.99 > 0.97 | 0.000 | n/a | n/a | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | background of the invented corpus | 0.992 | 0.993 > 0.995 | 0.67 > 0.62 | 0.92 | 0.93 > 0.94 | 0.000 | 0.83 > 0.85 | 0.03 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | background of real books, every kind | 0.992 > 1.000 | 0.992 > 1.000 | 0.67 > 0.71 | 0.67 > 0.75 | 0.87 > 0.89 | 0.000 | 0.40 > 0.44 | 0.00 | 1.00 |
| library books and wishes (10 light + 3 heavy) | 12 | background of real books, the taste's kinds | 0.900 > 0.950 | 0.921 > 0.965 | 0.71 > 0.67 | 0.58 | 0.78 > 0.85 | 0.000 | 0.13 > 0.18 | 0.00 | 1.00 |
| no leaning (1 work of each kind) | 3 | one centroid | 0.767 > 0.867 | 0.840 > 0.902 | 0.58 > 0.67 | n/a | 0.44 > 0.35 | 0.000 | n/a | n/a | 1.00 |
| no leaning (1 work of each kind) | 3 | previous axes | 0.933 > 0.867 | 0.940 > 0.884 | 0.83 > 0.75 | n/a | 0.39 > 0.22 | 0.038 > 0.069 | 0.16 > 0.24 | 0.06 > 0.10 | 1.00 |
| no leaning (1 work of each kind) | 3 | profile | 0.967 > 0.933 | 0.974 > 0.942 | 0.75 | n/a | 0.34 > 0.18 | 0.000 | 0.57 > 0.43 | 0.39 > 0.22 | 1.00 |
| no leaning (1 work of each kind) | 3 | profile, fits added (1, 0.5, 0.25) | 0.900 | 0.924 > 0.923 | 0.83 > 0.75 | n/a | 0.43 > 0.22 | 0.000 | 0.58 > 0.45 | 0.40 > 0.22 | 1.00 |
| no leaning (1 work of each kind) | 3 | profile, best + 0.15 of second | 0.933 | 0.953 > 0.942 | 0.83 > 0.75 | n/a | 0.38 > 0.20 | 0.000 | 0.57 > 0.44 | 0.39 > 0.22 | 1.00 |
| no leaning (1 work of each kind) | 3 | profile, row shared by interest | 0.967 > 0.933 | 0.968 > 0.940 | 0.83 > 0.75 | n/a | 0.35 > 0.19 | 0.000 | 0.57 > 0.43 | 0.39 > 0.22 | 1.00 |
| no leaning (1 work of each kind) | 3 | profile, plain cosine to the nearest axis | 0.867 > 0.800 | 0.881 > 0.820 | 0.67 > 0.58 | n/a | 0.41 > 0.26 | 0.000 | n/a | n/a | 1.00 |
| no leaning (1 work of each kind) | 3 | background of the invented corpus | 0.800 > 0.767 | 0.830 > 0.796 | 0.58 > 0.50 | n/a | 0.32 > 0.21 | 0.000 | 0.45 > 0.19 | 0.39 > 0.13 | 0.67 > 1.00 |
| no leaning (1 work of each kind) | 3 | background of real books, every kind | 0.767 > 0.867 | 0.840 > 0.902 | 0.58 > 0.67 | n/a | 0.44 > 0.35 | 0.000 | 1.00 > 0.95 | 1.00 > 0.70 | 0.00 |
| no leaning (1 work of each kind) | 3 | background of real books, the taste's kinds | 0.767 > 0.867 | 0.840 > 0.902 | 0.58 > 0.67 | n/a | 0.44 > 0.35 | 0.000 | 1.00 > 0.95 | 1.00 > 0.70 | 0.00 |
| one interest (8 works) | 12 | one centroid | 0.942 > 0.975 | 0.953 > 0.984 | 1.00 | n/a | 0.78 > 0.80 | 0.000 | n/a | n/a | 1.00 |
| one interest (8 works) | 12 | previous axes | 0.925 > 0.983 | 0.943 > 0.989 | 1.00 | n/a | 0.73 | 0.123 > 0.198 | 0.83 > 0.85 | 0.02 | 1.00 |
| one interest (8 works) | 12 | profile | 0.933 > 0.992 | 0.952 > 0.993 | 1.00 | n/a | 0.73 > 0.70 | 0.000 | 0.44 > 0.41 | 0.01 > 0.00 | 1.00 |
| one interest (8 works) | 12 | profile, fits added (1, 0.5, 0.25) | 0.958 > 0.975 | 0.970 > 0.984 | 1.00 | n/a | 0.76 > 0.71 | 0.000 | 0.44 > 0.41 | 0.01 > 0.00 | 1.00 |
| one interest (8 works) | 12 | profile, best + 0.15 of second | 0.942 > 0.975 | 0.959 > 0.983 | 1.00 | n/a | 0.74 > 0.71 | 0.000 | 0.44 > 0.41 | 0.01 > 0.00 | 1.00 |
| one interest (8 works) | 12 | profile, row shared by interest | 0.933 > 0.975 | 0.950 > 0.982 | 1.00 | n/a | 0.73 > 0.70 | 0.000 | 0.44 > 0.41 | 0.01 > 0.00 | 1.00 |
| one interest (8 works) | 12 | profile, plain cosine to the nearest axis | 0.942 > 0.975 | 0.961 > 0.984 | 1.00 | n/a | 0.77 > 0.83 | 0.000 | n/a | n/a | 1.00 |
| one interest (8 works) | 12 | background of the invented corpus | 0.933 > 0.975 | 0.954 > 0.984 | 1.00 | n/a | 0.74 | 0.000 | 0.82 > 0.86 | 0.03 > 0.02 | 1.00 |
| one interest (8 works) | 12 | background of real books, every kind | 0.942 > 0.975 | 0.961 > 0.984 | 1.00 | n/a | 0.72 > 0.75 | 0.000 | 0.46 > 0.53 | 0.00 | 1.00 |
| one interest (8 works) | 12 | background of real books, the taste's kinds | 0.883 > 0.833 | 0.900 > 0.850 | 1.00 | n/a | 0.70 > 0.65 | 0.000 | 0.31 > 0.17 | 0.23 > 0.01 | 0.75 > 0.92 |
| three interests (5 + 5 + 5) | 8 | one centroid | 0.925 > 0.950 | 0.935 > 0.964 | 0.92 > 0.88 | n/a | 0.66 > 0.70 | 0.000 | n/a | n/a | 1.00 |
| three interests (5 + 5 + 5) | 8 | previous axes | 1.000 | 1.000 | 0.79 | n/a | 0.68 > 0.69 | 0.223 > 0.214 | 0.72 > 0.77 | 0.06 | 1.00 |
| three interests (5 + 5 + 5) | 8 | profile | 1.000 | 1.000 | 0.83 > 0.75 | n/a | 0.68 > 0.63 | 0.000 | 0.67 > 0.59 | 0.05 > 0.00 | 1.00 |
| three interests (5 + 5 + 5) | 8 | profile, fits added (1, 0.5, 0.25) | 1.000 | 1.000 | 0.83 > 0.75 | n/a | 0.67 > 0.60 | 0.000 | 0.67 > 0.59 | 0.05 > 0.00 | 1.00 |
| three interests (5 + 5 + 5) | 8 | profile, best + 0.15 of second | 1.000 | 1.000 | 0.83 > 0.75 | n/a | 0.68 > 0.63 | 0.000 | 0.67 > 0.59 | 0.05 > 0.00 | 1.00 |
| three interests (5 + 5 + 5) | 8 | profile, row shared by interest | 0.988 > 1.000 | 0.991 > 1.000 | 1.00 | n/a | 0.77 > 0.75 | 0.000 | 0.67 > 0.59 | 0.05 > 0.00 | 1.00 |
| three interests (5 + 5 + 5) | 8 | profile, plain cosine to the nearest axis | 1.000 | 1.000 | 0.83 > 0.79 | n/a | 0.78 > 0.71 | 0.000 | n/a | n/a | 1.00 |
| three interests (5 + 5 + 5) | 8 | background of the invented corpus | 1.000 | 1.000 | 0.79 > 0.75 | n/a | 0.71 > 0.65 | 0.000 | 0.86 > 0.89 | 0.09 | 1.00 |
| three interests (5 + 5 + 5) | 8 | background of real books, every kind | 1.000 > 0.975 | 1.000 > 0.982 | 0.71 | n/a | 0.82 > 0.79 | 0.000 | 0.28 > 0.31 | 0.01 | 1.00 |
| three interests (5 + 5 + 5) | 8 | background of real books, the taste's kinds | 0.988 > 0.975 | 0.992 > 0.982 | 0.71 > 0.67 | n/a | 0.80 > 0.83 | 0.000 | 0.16 | 0.00 > 0.01 | 1.00 |
| tiny (2 works) | 12 | one centroid | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a | 1.00 |
| tiny (2 works) | 12 | previous axes | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.034 > 0.082 | 0.53 > 0.59 | 0.01 | 1.00 |
| tiny (2 works) | 12 | profile | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | 0.41 > 0.35 | 0.00 | 1.00 |
| tiny (2 works) | 12 | profile, fits added (1, 0.5, 0.25) | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | 0.41 > 0.35 | 0.00 | 1.00 |
| tiny (2 works) | 12 | profile, best + 0.15 of second | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | 0.41 > 0.35 | 0.00 | 1.00 |
| tiny (2 works) | 12 | profile, row shared by interest | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | 0.41 > 0.35 | 0.00 | 1.00 |
| tiny (2 works) | 12 | profile, plain cosine to the nearest axis | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | n/a | n/a | 1.00 |
| tiny (2 works) | 12 | background of the invented corpus | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | 0.67 > 0.72 | 0.09 > 0.01 | 0.92 > 1.00 |
| tiny (2 works) | 12 | background of real books, every kind | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | 0.56 > 0.66 | 0.27 > 0.16 | 0.67 > 0.58 |
| tiny (2 works) | 12 | background of real books, the taste's kinds | 0.950 | 0.961 > 0.958 | 1.00 | n/a | 1.00 | 0.000 | 0.69 > 0.76 | 0.56 > 0.25 | 0.33 > 0.25 |
| two interests (6 + 6) | 12 | one centroid | 0.967 > 1.000 | 0.976 > 1.000 | 0.92 | n/a | 0.69 > 0.62 | 0.000 | n/a | n/a | 1.00 |
| two interests (6 + 6) | 12 | previous axes | 0.983 > 1.000 | 0.988 > 1.000 | 0.92 > 0.88 | n/a | 0.70 > 0.73 | 0.166 > 0.199 | 0.73 > 0.76 | 0.04 > 0.03 | 1.00 |
| two interests (6 + 6) | 12 | profile | 0.967 > 1.000 | 0.976 > 1.000 | 0.88 > 0.92 | n/a | 0.67 > 0.63 | 0.000 | 0.63 > 0.59 | 0.02 > 0.00 | 1.00 |
| two interests (6 + 6) | 12 | profile, fits added (1, 0.5, 0.25) | 0.967 > 1.000 | 0.977 > 1.000 | 0.83 > 0.92 | n/a | 0.66 > 0.64 | 0.000 | 0.63 > 0.59 | 0.02 > 0.00 | 1.00 |
| two interests (6 + 6) | 12 | profile, best + 0.15 of second | 0.967 > 1.000 | 0.977 > 1.000 | 0.88 > 0.92 | n/a | 0.67 > 0.63 | 0.000 | 0.63 > 0.59 | 0.02 > 0.00 | 1.00 |
| two interests (6 + 6) | 12 | profile, row shared by interest | 1.000 | 1.000 | 1.00 | n/a | 0.70 > 0.68 | 0.000 | 0.63 > 0.59 | 0.02 > 0.00 | 1.00 |
| two interests (6 + 6) | 12 | profile, plain cosine to the nearest axis | 1.000 | 1.000 | 0.92 > 0.88 | n/a | 0.70 > 0.71 | 0.000 | n/a | n/a | 1.00 |
| two interests (6 + 6) | 12 | background of the invented corpus | 0.992 > 1.000 | 0.993 > 1.000 | 0.92 | n/a | 0.67 > 0.66 | 0.000 | 0.87 > 0.89 | 0.05 > 0.03 | 1.00 |
| two interests (6 + 6) | 12 | background of real books, every kind | 0.992 | 0.993 > 0.994 | 0.79 | n/a | 0.72 > 0.67 | 0.000 | 0.34 > 0.39 | 0.00 | 1.00 |
| two interests (6 + 6) | 12 | background of real books, the taste's kinds | 0.992 > 1.000 | 0.994 > 1.000 | 0.71 > 0.62 | n/a | 0.69 > 0.76 | 0.000 | 0.34 > 0.22 | 0.23 > 0.05 | 0.75 > 0.92 |
| **All** | 71 | one centroid | 0.938 > 0.969 | 0.951 > 0.977 | 0.88 > 0.87 | 0.58 > 0.54 | 0.78 > 0.77 | 0.000 | n/a | n/a | 1.00 |
| **All** | 71 | previous axes | 0.955 > 0.979 | 0.965 > 0.981 | 0.84 > 0.81 | 0.62 > 0.58 | 0.77 > 0.79 | 0.223 > 0.256 | 0.66 > 0.71 | 0.03 | 1.00 |
| **All** | 71 | profile | 0.962 > 0.985 | 0.972 > 0.987 | 0.89 > 0.88 | 0.88 > 0.83 | 0.77 > 0.74 | 0.000 | 0.51 > 0.46 | 0.03 > 0.01 | 1.00 |
| **All** | 71 | profile, fits added (1, 0.5, 0.25) | 0.965 > 0.982 | 0.973 > 0.986 | 0.90 > 0.88 | 0.83 > 0.79 | 0.76 > 0.73 | 0.000 | 0.52 > 0.47 | 0.04 > 0.01 | 1.00 |
| **All** | 71 | profile, best + 0.15 of second | 0.962 > 0.982 | 0.972 > 0.986 | 0.88 | 0.83 | 0.77 > 0.75 | 0.000 | 0.52 > 0.46 | 0.03 > 0.01 | 1.00 |
| **All** | 71 | profile, row shared by interest | 0.963 > 0.979 | 0.972 > 0.983 | 0.99 > 0.98 | 0.96 > 0.92 | 0.77 > 0.76 | 0.000 | 0.51 > 0.46 | 0.03 > 0.01 | 1.00 |
| **All** | 71 | profile, plain cosine to the nearest axis | 0.961 > 0.975 | 0.970 > 0.978 | 0.83 > 0.84 | 0.75 > 0.79 | 0.83 > 0.82 | 0.000 | n/a | n/a | 1.00 |
| **All** | 71 | background of the invented corpus | 0.962 > 0.975 | 0.971 > 0.980 | 0.85 | 0.71 > 0.79 | 0.78 | 0.000 | 0.77 > 0.79 | 0.07 > 0.04 | 0.97 > 1.00 |
| **All** | 71 | background of real books, every kind | 0.961 > 0.977 | 0.972 > 0.983 | 0.79 > 0.81 | 0.46 > 0.54 | 0.80 | 0.000 | 0.42 > 0.48 | 0.09 > 0.06 | 0.90 > 0.89 |
| **All** | 71 | background of real books, the taste's kinds | 0.932 > 0.939 | 0.947 > 0.950 | 0.79 > 0.77 | 0.46 > 0.42 | 0.77 > 0.79 | 0.000 | 0.33 > 0.31 | 0.22 > 0.08 | 0.76 > 0.80 |

## grouping_variants

### Run 7 fixture, today's cases

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | 12 | 0.976 | 0.975 | 0.88 | 0.75 | 0.55 / 0.07 | 0.74 / 0.14 | 3.8 | 3.8 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | 12 | 0.971 | 0.958 | 0.75 | 1.00 | 0.53 / 0.01 | 0.72 / 0.02 | 3.8 | 3.8 |
| no leaning (1 work of each kind) | G0 six axes | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 | 1.7 | 1.7 |
| one interest (8 works) | G0 six axes | 12 | 0.970 | 0.958 | 1.00 | n/a | 0.48 / 0.01 | 0.65 / 0.03 | 2.5 | 2.5 |
| three interests (5 + 5 + 5) | G0 six axes | 8 | 1.000 | 1.000 | 0.79 | n/a | 0.72 / 0.04 | 0.85 / 0.10 | 3.6 | 3.6 |
| tiny (2 works) | G0 six axes | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 | 1.0 | 1.0 |
| two interests (6 + 6) | G0 six axes | 12 | 0.987 | 0.983 | 0.88 | n/a | 0.73 / 0.02 | 0.86 / 0.06 | 2.2 | 2.2 |
| all | G0 six axes | 71 | 0.966 | 0.956 | 0.89 | 0.88 | 0.57 / 0.05 | 0.74 / 0.10 | 2.7 | 2.7 |
| large and small (10 + 2) | G1 coverage start, k-means over all | 12 | 0.977 | 0.967 | 0.92 | 0.83 | 0.55 / 0.07 | 0.75 / 0.14 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G1 coverage start, k-means over all | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 0.50 / 0.01 | 0.72 / 0.03 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G1 coverage start, k-means over all | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 | 1.7 | 1.7 |
| one interest (8 works) | G1 coverage start, k-means over all | 12 | 0.957 | 0.942 | 1.00 | n/a | 0.41 / 0.00 | 0.59 / 0.02 | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G1 coverage start, k-means over all | 8 | 1.000 | 1.000 | 0.79 | n/a | 0.70 / 0.03 | 0.84 / 0.08 | 4.0 | 4.0 |
| tiny (2 works) | G1 coverage start, k-means over all | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 | 1.0 | 1.0 |
| two interests (6 + 6) | G1 coverage start, k-means over all | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.70 / 0.02 | 0.84 / 0.07 | 2.5 | 2.5 |
| all | G1 coverage start, k-means over all | 71 | 0.965 | 0.954 | 0.91 | 0.92 | 0.55 / 0.05 | 0.73 / 0.10 | 3.1 | 3.1 |
| large and small (10 + 2) | G2 k-means++ over all | 12 | 0.971 | 0.958 | 0.92 | 0.83 | 0.52 / 0.02 | 0.73 / 0.09 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G2 k-means++ over all | 12 | 0.989 | 0.983 | 0.75 | 1.00 | 0.52 / 0.01 | 0.73 / 0.03 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G2 k-means++ over all | 3 | 0.794 | 0.733 | 0.83 | n/a | 0.90 / 0.76 | 0.99 / 0.99 | 1.0 | 1.0 |
| one interest (8 works) | G2 k-means++ over all | 12 | 0.951 | 0.933 | 1.00 | n/a | 0.42 / 0.01 | 0.60 / 0.03 | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G2 k-means++ over all | 8 | 1.000 | 1.000 | 0.79 | n/a | 0.71 / 0.05 | 0.84 / 0.12 | 3.9 | 3.9 |
| tiny (2 works) | G2 k-means++ over all | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 | 1.0 | 1.0 |
| two interests (6 + 6) | G2 k-means++ over all | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.71 / 0.02 | 0.87 / 0.06 | 2.5 | 2.5 |
| all | G2 k-means++ over all | 71 | 0.962 | 0.949 | 0.90 | 0.92 | 0.56 / 0.05 | 0.74 / 0.09 | 3.1 | 3.1 |
| large and small (10 + 2) | G3 warm start | 12 | 0.977 | 0.967 | 0.92 | 0.83 | 0.55 / 0.07 | 0.75 / 0.14 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G3 warm start | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 0.50 / 0.01 | 0.72 / 0.03 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G3 warm start | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 | 1.7 | 1.7 |
| one interest (8 works) | G3 warm start | 12 | 0.957 | 0.942 | 1.00 | n/a | 0.41 / 0.00 | 0.59 / 0.02 | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G3 warm start | 8 | 1.000 | 1.000 | 0.79 | n/a | 0.70 / 0.03 | 0.84 / 0.08 | 4.0 | 4.0 |
| tiny (2 works) | G3 warm start | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 | 1.0 | 1.0 |
| two interests (6 + 6) | G3 warm start | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.70 / 0.02 | 0.84 / 0.07 | 2.5 | 2.5 |
| all | G3 warm start | 71 | 0.965 | 0.954 | 0.91 | 0.92 | 0.55 / 0.05 | 0.73 / 0.10 | 3.1 | 3.1 |
| large and small (10 + 2) | G4 fine interests + broad groups | 12 | 0.977 | 0.967 | 0.92 | 0.83 | 0.55 / 0.07 | 0.75 / 0.14 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 0.50 / 0.01 | 0.72 / 0.03 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 | 1.7 | 1.7 |
| one interest (8 works) | G4 fine interests + broad groups | 12 | 0.957 | 0.942 | 1.00 | n/a | 0.41 / 0.00 | 0.59 / 0.02 | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 8 | 1.000 | 1.000 | 0.83 | n/a | 0.70 / 0.03 | 0.84 / 0.08 | 4.1 | 4.1 |
| tiny (2 works) | G4 fine interests + broad groups | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.70 / 0.02 | 0.84 / 0.07 | 2.5 | 2.5 |
| all | G4 fine interests + broad groups | 71 | 0.965 | 0.954 | 0.91 | 0.92 | 0.55 / 0.05 | 0.73 / 0.10 | 3.1 | 3.1 |
| large and small (10 + 2) | G4R recency weights, new interests | 12 | 0.977 | 0.967 | 0.92 | 0.83 | 0.55 / 0.07 | 0.75 / 0.14 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G4R recency weights, new interests | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 0.50 / 0.01 | 0.72 / 0.03 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G4R recency weights, new interests | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 | 1.7 | 1.7 |
| one interest (8 works) | G4R recency weights, new interests | 12 | 0.957 | 0.942 | 1.00 | n/a | 0.41 / 0.00 | 0.59 / 0.02 | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G4R recency weights, new interests | 8 | 1.000 | 1.000 | 0.83 | n/a | 0.70 / 0.03 | 0.84 / 0.08 | 4.1 | 4.1 |
| tiny (2 works) | G4R recency weights, new interests | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 | 1.0 | 1.0 |
| two interests (6 + 6) | G4R recency weights, new interests | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.70 / 0.02 | 0.84 / 0.07 | 2.5 | 2.5 |
| all | G4R recency weights, new interests | 71 | 0.965 | 0.954 | 0.91 | 0.92 | 0.55 / 0.05 | 0.73 / 0.10 | 3.1 | 3.1 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G0 six axes | 56 | 10 | 0.81 |
| G1 coverage start, k-means over all | 56 | 10 | 0.79 |
| G2 k-means++ over all | 56 | 10 | 0.65 |
| G3 warm start | 56 | 10 | 1.00 |
| G4 fine interests + broad groups | 56 | 10 | 1.00 |
| G4R recency weights, new interests | 56 | 10 | 1.00 |

### Run 7 fixture: where a scale ends

| Family | Grouping | Scale ends | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | other interests | 12 | 0.976 | 0.975 | 0.88 | 0.75 | 0.43 / 0.02 | 0.64 / 0.05 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | other interests | 12 | 0.971 | 0.958 | 0.75 | 1.00 | 0.52 / 0.01 | 0.71 / 0.02 |
| no leaning (1 work of each kind) | G0 six axes | other interests | 3 | 0.799 | 0.767 | 0.92 | n/a | 0.53 / 0.41 | 0.76 / 0.67 |
| one interest (8 works) | G0 six axes | other interests | 12 | 0.983 | 0.975 | 1.00 | n/a | 0.39 / 0.00 | 0.53 / 0.00 |
| three interests (5 + 5 + 5) | G0 six axes | other interests | 8 | 1.000 | 1.000 | 0.79 | n/a | 0.72 / 0.04 | 0.85 / 0.10 |
| tiny (2 works) | G0 six axes | other interests | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 |
| two interests (6 + 6) | G0 six axes | other interests | 12 | 0.987 | 0.983 | 0.88 | n/a | 0.73 / 0.02 | 0.86 / 0.06 |
| all | G0 six axes | other interests | 71 | 0.965 | 0.956 | 0.89 | 0.88 | 0.53 / 0.03 | 0.70 / 0.07 |
| large and small (10 + 2) | G0 six axes | other interests, not siblings | 12 | 0.976 | 0.975 | 0.88 | 0.75 | 0.55 / 0.07 | 0.74 / 0.14 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | other interests, not siblings | 12 | 0.971 | 0.958 | 0.75 | 1.00 | 0.53 / 0.01 | 0.72 / 0.02 |
| no leaning (1 work of each kind) | G0 six axes | other interests, not siblings | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 |
| one interest (8 works) | G0 six axes | other interests, not siblings | 12 | 0.970 | 0.958 | 1.00 | n/a | 0.48 / 0.01 | 0.65 / 0.03 |
| three interests (5 + 5 + 5) | G0 six axes | other interests, not siblings | 8 | 1.000 | 1.000 | 0.79 | n/a | 0.72 / 0.04 | 0.85 / 0.10 |
| tiny (2 works) | G0 six axes | other interests, not siblings | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 |
| two interests (6 + 6) | G0 six axes | other interests, not siblings | 12 | 0.987 | 0.983 | 0.88 | n/a | 0.73 / 0.02 | 0.86 / 0.06 |
| all | G0 six axes | other interests, not siblings | 71 | 0.966 | 0.956 | 0.89 | 0.88 | 0.57 / 0.05 | 0.74 / 0.10 |
| large and small (10 + 2) | G0 six axes | own band | 12 | 0.966 | 0.958 | 0.88 | 0.75 | 0.62 / 0.08 | 0.80 / 0.16 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | own band | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 0.60 / 0.01 | 0.79 / 0.04 |
| no leaning (1 work of each kind) | G0 six axes | own band | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 |
| one interest (8 works) | G0 six axes | own band | 12 | 0.975 | 0.967 | 1.00 | n/a | 0.60 / 0.01 | 0.76 / 0.04 |
| three interests (5 + 5 + 5) | G0 six axes | own band | 8 | 1.000 | 1.000 | 0.79 | n/a | 0.74 / 0.04 | 0.86 / 0.11 |
| tiny (2 works) | G0 six axes | own band | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 |
| two interests (6 + 6) | G0 six axes | own band | 12 | 0.987 | 0.983 | 0.88 | n/a | 0.73 / 0.02 | 0.86 / 0.07 |
| all | G0 six axes | own band | 71 | 0.966 | 0.956 | 0.89 | 0.88 | 0.62 / 0.06 | 0.79 / 0.11 |
| large and small (10 + 2) | G4 fine interests + broad groups | other interests | 12 | 0.977 | 0.967 | 0.88 | 0.75 | 0.42 / 0.01 | 0.63 / 0.05 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | other interests | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 0.48 / 0.01 | 0.68 / 0.02 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | other interests | 3 | 0.799 | 0.767 | 0.92 | n/a | 0.53 / 0.41 | 0.76 / 0.67 |
| one interest (8 works) | G4 fine interests + broad groups | other interests | 12 | 0.958 | 0.942 | 1.00 | n/a | 0.32 / 0.00 | 0.47 / 0.00 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | other interests | 8 | 1.000 | 1.000 | 0.83 | n/a | 0.69 / 0.03 | 0.83 / 0.08 |
| tiny (2 works) | G4 fine interests + broad groups | other interests | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 |
| two interests (6 + 6) | G4 fine interests + broad groups | other interests | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.69 / 0.02 | 0.83 / 0.06 |
| all | G4 fine interests + broad groups | other interests | 71 | 0.962 | 0.951 | 0.90 | 0.88 | 0.50 / 0.03 | 0.68 / 0.06 |
| large and small (10 + 2) | G4 fine interests + broad groups | other interests, not siblings | 12 | 0.977 | 0.967 | 0.92 | 0.83 | 0.55 / 0.07 | 0.75 / 0.14 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | other interests, not siblings | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 0.50 / 0.01 | 0.72 / 0.03 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | other interests, not siblings | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 |
| one interest (8 works) | G4 fine interests + broad groups | other interests, not siblings | 12 | 0.957 | 0.942 | 1.00 | n/a | 0.41 / 0.00 | 0.59 / 0.02 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | other interests, not siblings | 8 | 1.000 | 1.000 | 0.83 | n/a | 0.70 / 0.03 | 0.84 / 0.08 |
| tiny (2 works) | G4 fine interests + broad groups | other interests, not siblings | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 |
| two interests (6 + 6) | G4 fine interests + broad groups | other interests, not siblings | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.70 / 0.02 | 0.84 / 0.07 |
| all | G4 fine interests + broad groups | other interests, not siblings | 71 | 0.965 | 0.954 | 0.91 | 0.92 | 0.55 / 0.05 | 0.73 / 0.10 |
| large and small (10 + 2) | G4 fine interests + broad groups | own band | 12 | 0.982 | 0.975 | 0.88 | 0.75 | 0.61 / 0.08 | 0.80 / 0.16 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | own band | 12 | 0.982 | 0.975 | 0.75 | 1.00 | 0.58 / 0.01 | 0.79 / 0.04 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | own band | 3 | 0.866 | 0.833 | 1.00 | n/a | 0.69 / 0.64 | 0.92 / 0.93 |
| one interest (8 works) | G4 fine interests + broad groups | own band | 12 | 0.975 | 0.967 | 1.00 | n/a | 0.55 / 0.01 | 0.73 / 0.03 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | own band | 8 | 1.000 | 1.000 | 0.83 | n/a | 0.71 / 0.04 | 0.85 / 0.09 |
| tiny (2 works) | G4 fine interests + broad groups | own band | 12 | 0.928 | 0.908 | 1.00 | n/a | 0.45 / 0.01 | 0.64 / 0.03 |
| two interests (6 + 6) | G4 fine interests + broad groups | own band | 12 | 0.987 | 0.983 | 0.92 | n/a | 0.72 / 0.03 | 0.86 / 0.07 |
| all | G4 fine interests + broad groups | own band | 71 | 0.970 | 0.961 | 0.90 | 0.88 | 0.60 / 0.05 | 0.78 / 0.11 |

### Open Library, today's cases (format 3)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.57 > 0.64 | 0.24 > 0.29 | 0.56 / 0.09 > 0.55 / 0.01 | 0.83 / 0.28 > 0.78 / 0.05 | 3.0 | 3.0 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | 21 | 0.997 > 0.993 | 0.995 | 0.76 | 0.86 > 1.00 | 0.61 / 0.03 > 0.66 / 0.00 | 0.86 / 0.19 > 0.87 / 0.03 | 2.6 > 2.3 | 2.6 > 2.3 |
| no leaning (1 work of each kind) | G0 six axes | 3 | 1.000 | 1.000 | 0.43 > 0.52 | n/a | 0.57 / 0.00 > 0.59 / 0.00 | 0.90 / 0.00 > 0.91 / 0.00 | 2.3 | 2.3 |
| one interest (8 works) | G0 six axes | 21 | 0.983 > 1.000 | 0.981 > 1.000 | 1.00 | n/a | 0.61 / 0.02 > 0.60 / 0.00 | 0.90 / 0.12 > 0.85 / 0.01 | 2.7 > 2.8 | 2.7 > 2.8 |
| three interests (5 + 5 + 5) | G0 six axes | 21 | 1.000 | 1.000 | 0.70 > 0.62 | n/a | 0.73 / 0.07 > 0.73 / 0.01 | 0.92 / 0.27 > 0.89 / 0.03 | 3.0 | 3.0 |
| tiny (2 works) | G0 six axes | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G0 six axes | 21 | 1.000 | 1.000 | 0.76 > 0.67 | n/a | 0.84 / 0.09 > 0.80 / 0.01 | 0.96 / 0.29 > 0.93 / 0.04 | 2.0 | 2.0 |
| all | G0 six axes | 129 | 0.993 > 0.999 | 0.992 > 0.999 | 0.79 > 0.78 | 0.55 > 0.64 | 0.60 / 0.05 > 0.62 / 0.01 | 0.87 / 0.19 > 0.84 / 0.03 | 2.4 > 2.3 | 2.4 > 2.3 |
| large and small (10 + 2) | G1 coverage start, k-means over all | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.79 | 0.62 > 0.57 | 0.40 / 0.03 > 0.48 / 0.01 | 0.80 / 0.19 > 0.76 / 0.05 | 4.6 > 4.3 | 4.6 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G1 coverage start, k-means over all | 21 | 0.994 > 0.993 | 0.990 > 0.995 | 0.71 > 0.69 | 0.95 > 1.00 | 0.46 / 0.01 > 0.52 / 0.00 | 0.85 / 0.16 > 0.83 / 0.02 | 4.5 > 4.2 | 4.5 > 4.2 |
| no leaning (1 work of each kind) | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.38 > 0.62 | n/a | 0.62 / 0.00 > 0.56 / 0.00 | 0.94 / 0.00 > 0.91 / 0.00 | 2.3 > 2.7 | 2.3 > 2.7 |
| one interest (8 works) | G1 coverage start, k-means over all | 21 | 0.983 > 1.000 | 0.981 > 1.000 | 1.00 | n/a | 0.53 / 0.01 > 0.54 / 0.00 | 0.88 / 0.10 > 0.83 / 0.01 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G1 coverage start, k-means over all | 21 | 1.000 | 1.000 | 0.56 > 0.60 | n/a | 0.62 / 0.04 > 0.68 / 0.01 | 0.87 / 0.20 > 0.87 / 0.03 | 4.0 > 3.5 | 4.0 > 3.5 |
| tiny (2 works) | G1 coverage start, k-means over all | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G1 coverage start, k-means over all | 21 | 1.000 | 1.000 | 0.71 > 0.64 | n/a | 0.69 / 0.04 > 0.75 / 0.01 | 0.93 / 0.21 > 0.90 / 0.04 | 3.0 > 2.5 | 3.0 > 2.5 |
| all | G1 coverage start, k-means over all | 129 | 0.992 > 0.999 | 0.991 > 0.999 | 0.79 > 0.78 | 0.79 | 0.50 / 0.02 > 0.56 / 0.01 | 0.85 / 0.15 > 0.82 / 0.03 | 3.4 > 3.1 | 3.4 > 3.1 |
| large and small (10 + 2) | G2 k-means++ over all | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.86 > 0.67 | 0.71 > 0.43 | 0.46 / 0.03 > 0.48 / 0.01 | 0.83 / 0.23 > 0.76 / 0.05 | 4.5 > 4.6 | 4.5 > 4.6 |
| library books and wishes (10 light + 3 heavy) | G2 k-means++ over all | 21 | 0.993 | 0.990 > 0.995 | 0.76 > 0.71 | 1.00 > 0.95 | 0.46 / 0.01 > 0.50 / 0.00 | 0.84 / 0.17 > 0.83 / 0.02 | 4.6 > 4.5 | 4.6 > 4.5 |
| no leaning (1 work of each kind) | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.43 > 0.48 | n/a | 0.54 / 0.00 > 0.56 / 0.00 | 0.91 / 0.00 > 0.90 / 0.00 | 2.7 | 2.7 |
| one interest (8 works) | G2 k-means++ over all | 21 | 0.979 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.54 / 0.01 > 0.57 / 0.00 | 0.89 / 0.10 > 0.85 / 0.01 | 3.2 > 3.0 | 3.2 > 3.0 |
| three interests (5 + 5 + 5) | G2 k-means++ over all | 21 | 1.000 | 1.000 | 0.56 > 0.60 | n/a | 0.60 / 0.03 > 0.66 / 0.01 | 0.87 / 0.20 > 0.86 / 0.03 | 4.4 > 3.6 | 4.4 > 3.6 |
| tiny (2 works) | G2 k-means++ over all | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G2 k-means++ over all | 21 | 1.000 | 1.000 | 0.71 > 0.62 | n/a | 0.69 / 0.04 > 0.76 / 0.01 | 0.92 / 0.20 > 0.91 / 0.05 | 3.2 > 2.5 | 3.2 > 2.5 |
| all | G2 k-means++ over all | 129 | 0.992 > 0.999 | 0.992 > 0.999 | 0.81 > 0.76 | 0.86 > 0.69 | 0.51 / 0.02 > 0.56 / 0.01 | 0.85 / 0.15 > 0.82 / 0.03 | 3.5 > 3.2 | 3.5 > 3.2 |
| large and small (10 + 2) | G3 warm start | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.79 | 0.62 > 0.57 | 0.40 / 0.03 > 0.48 / 0.01 | 0.80 / 0.19 > 0.76 / 0.05 | 4.6 > 4.3 | 4.6 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G3 warm start | 21 | 0.994 > 0.993 | 0.990 > 0.995 | 0.71 > 0.69 | 0.95 > 1.00 | 0.46 / 0.01 > 0.52 / 0.00 | 0.85 / 0.16 > 0.83 / 0.02 | 4.5 > 4.2 | 4.5 > 4.2 |
| no leaning (1 work of each kind) | G3 warm start | 3 | 1.000 | 1.000 | 0.38 > 0.62 | n/a | 0.62 / 0.00 > 0.56 / 0.00 | 0.94 / 0.00 > 0.91 / 0.00 | 2.3 > 2.7 | 2.3 > 2.7 |
| one interest (8 works) | G3 warm start | 21 | 0.983 > 1.000 | 0.981 > 1.000 | 1.00 | n/a | 0.53 / 0.01 > 0.54 / 0.00 | 0.88 / 0.10 > 0.83 / 0.01 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G3 warm start | 21 | 1.000 | 1.000 | 0.56 > 0.60 | n/a | 0.62 / 0.04 > 0.68 / 0.01 | 0.87 / 0.20 > 0.87 / 0.03 | 4.0 > 3.5 | 4.0 > 3.5 |
| tiny (2 works) | G3 warm start | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G3 warm start | 21 | 1.000 | 1.000 | 0.71 > 0.64 | n/a | 0.69 / 0.04 > 0.75 / 0.01 | 0.93 / 0.21 > 0.90 / 0.04 | 3.0 > 2.5 | 3.0 > 2.5 |
| all | G3 warm start | 129 | 0.992 > 0.999 | 0.991 > 0.999 | 0.79 > 0.78 | 0.79 | 0.50 / 0.02 > 0.56 / 0.01 | 0.85 / 0.15 > 0.82 / 0.03 | 3.4 > 3.1 | 3.4 > 3.1 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.79 | 0.62 > 0.57 | 0.40 / 0.03 > 0.48 / 0.01 | 0.80 / 0.19 > 0.76 / 0.05 | 4.6 > 4.3 | 4.6 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 0.994 > 0.993 | 0.990 > 0.995 | 0.71 > 0.69 | 0.95 > 1.00 | 0.46 / 0.01 > 0.52 / 0.00 | 0.85 / 0.16 > 0.83 / 0.02 | 4.5 > 4.2 | 4.5 > 4.2 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.38 > 0.62 | n/a | 0.62 / 0.00 > 0.56 / 0.00 | 0.94 / 0.00 > 0.91 / 0.00 | 2.3 > 2.7 | 2.3 > 2.7 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 0.983 > 1.000 | 0.981 > 1.000 | 1.00 | n/a | 0.53 / 0.01 > 0.54 / 0.00 | 0.88 / 0.10 > 0.83 / 0.01 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 0.996 > 1.000 | 0.995 > 1.000 | 0.54 > 0.59 | n/a | 0.61 / 0.03 > 0.67 / 0.00 | 0.88 / 0.20 > 0.87 / 0.02 | 4.2 > 3.7 | 4.1 > 3.7 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.71 > 0.64 | n/a | 0.69 / 0.04 > 0.75 / 0.01 | 0.93 / 0.21 > 0.90 / 0.04 | 3.0 > 2.5 | 3.0 > 2.5 |
| all | G4 fine interests + broad groups | 129 | 0.992 > 0.999 | 0.991 > 0.999 | 0.78 | 0.79 | 0.50 / 0.02 > 0.55 / 0.00 | 0.85 / 0.15 > 0.82 / 0.03 | 3.4 > 3.1 | 3.4 > 3.1 |
| large and small (10 + 2) | G4R recency weights, new interests | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.79 | 0.62 > 0.57 | 0.40 / 0.03 > 0.48 / 0.01 | 0.80 / 0.19 > 0.76 / 0.05 | 4.6 > 4.3 | 4.6 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G4R recency weights, new interests | 21 | 0.994 > 0.993 | 0.990 > 0.995 | 0.71 > 0.69 | 0.95 > 1.00 | 0.46 / 0.01 > 0.52 / 0.00 | 0.85 / 0.16 > 0.83 / 0.02 | 4.5 > 4.2 | 4.5 > 4.2 |
| no leaning (1 work of each kind) | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.38 > 0.62 | n/a | 0.62 / 0.00 > 0.56 / 0.00 | 0.94 / 0.00 > 0.91 / 0.00 | 2.3 > 2.7 | 2.3 > 2.7 |
| one interest (8 works) | G4R recency weights, new interests | 21 | 0.983 > 1.000 | 0.981 > 1.000 | 1.00 | n/a | 0.53 / 0.01 > 0.54 / 0.00 | 0.88 / 0.10 > 0.83 / 0.01 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4R recency weights, new interests | 21 | 0.996 > 1.000 | 0.995 > 1.000 | 0.54 > 0.59 | n/a | 0.61 / 0.03 > 0.67 / 0.00 | 0.88 / 0.20 > 0.87 / 0.02 | 4.2 > 3.7 | 4.1 > 3.7 |
| tiny (2 works) | G4R recency weights, new interests | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G4R recency weights, new interests | 21 | 1.000 | 1.000 | 0.71 > 0.64 | n/a | 0.69 / 0.04 > 0.75 / 0.01 | 0.93 / 0.21 > 0.90 / 0.04 | 3.0 > 2.5 | 3.0 > 2.5 |
| all | G4R recency weights, new interests | 129 | 0.992 > 0.999 | 0.991 > 0.999 | 0.78 | 0.79 | 0.50 / 0.02 > 0.55 / 0.00 | 0.85 / 0.15 > 0.82 / 0.03 | 3.4 > 3.1 | 3.4 > 3.1 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G0 six axes | 105 | 10 | 0.80 > 0.88 |
| G1 coverage start, k-means over all | 105 | 10 | 0.68 > 0.74 |
| G2 k-means++ over all | 105 | 10 | 0.55 > 0.70 |
| G3 warm start | 105 | 10 | 1.00 |
| G4 fine interests + broad groups | 105 | 10 | 1.00 |
| G4R recency weights, new interests | 105 | 10 | 1.00 |

### Groups kept as a taste grows (40 works, then 10 more ten times)

| Grouping | Tastes | Groups kept | Groups at 40 | Works at the end | Groups at the end |
| --- | --- | --- | --- | --- | --- |
| G0 six axes | 7 | 0.98 > 1.00 | 4.0 > 4.6 | 140 | 4.3 > 4.0 |
| G1 coverage start, k-means over all | 7 | 0.98 > 0.99 | 4.4 > 4.6 | 140 | 5.9 > 5.7 |
| G2 k-means++ over all | 7 | 0.91 > 0.92 | 4.9 > 4.4 | 140 | 5.1 > 5.3 |
| G3 warm start | 7 | 1.00 | 4.4 > 4.6 | 140 | 8.0 > 5.7 |
| G4 fine interests + broad groups | 7 | 0.99 > 0.98 | 9.3 > 6.0 | 140 | 20.6 > 12.9 |
| G4R recency weights, new interests | 7 | 0.99 | 9.3 > 5.4 | 140 | 26.0 > 10.6 |

### New interests (40 old works in three kinds, then 3 recent)

| Grouping | Tastes | New kind found | Old groups kept | Found when the 3 are of old kinds |
| --- | --- | --- | --- | --- |
| G0 six axes | 21 | 0.05 > 0.10 | 1.00 | 0.00 |
| G1 coverage start, k-means over all | 21 | 0.29 > 0.19 | 0.97 > 0.99 | 0.00 |
| G2 k-means++ over all | 21 | 0.05 > 0.19 | 0.98 | 0.00 |
| G3 warm start | 21 | 0.10 > 0.14 | 0.98 > 1.00 | 0.00 |
| G4 fine interests + broad groups | 21 | 0.00 > 0.38 | 1.00 > 0.98 | 0.00 |
| G4R recency weights, new interests | 21 | 0.90 > 0.95 | 1.00 > 0.98 | 0.05 |

### Large tastes (held 0.5, 30 finished in two kinds, 5 wishes in a third)

| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes | Build (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 500 | G0 six axes | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.97 / 0.94 > 0.94 / 0.93 | 0.99 / 0.99 | 8.0 | 54 |
| 500 | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.96 / 0.96 > 0.95 / 0.94 | 0.99 / 0.99 | 8.0 | 84 |
| 500 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.96 / 0.95 > 0.95 / 0.95 | 0.99 / 0.99 | 8.3 > 8.0 | 29 > 26 |
| 500 | G3 warm start | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.96 / 0.96 > 0.95 / 0.94 | 0.99 / 0.99 | 8.0 | 84 > 83 |
| 500 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 > 0.44 | 0.00 | 0.94 / 0.92 > 0.91 / 0.90 | 0.99 / 0.99 > 0.98 / 0.98 | 27.0 > 24.0 | 197 > 230 |
| 500 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.33 > 0.44 | 0.00 | 0.94 / 0.92 > 0.91 / 0.90 | 0.99 / 0.99 > 0.98 / 0.98 | 27.0 > 24.0 | 197 > 231 |
| 1000 | G0 six axes | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.97 / 0.95 > 0.95 / 0.92 | 1.00 / 0.99 > 0.99 / 0.98 | 8.3 > 7.7 | 57 > 55 |
| 1000 | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.33 | 0.33 > 0.00 | 0.97 / 0.97 > 0.95 / 0.94 | 1.00 / 1.00 > 0.99 / 0.98 | 7.7 | 121 > 120 |
| 1000 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.97 / 0.96 > 0.95 / 0.94 | 0.99 / 0.99 > 0.99 / 0.98 | 7.3 | 54 > 51 |
| 1000 | G3 warm start | 3 | 1.000 | 1.000 | 0.33 | 0.33 > 0.00 | 0.97 / 0.97 > 0.95 / 0.94 | 1.00 / 1.00 > 0.99 / 0.98 | 7.7 | 121 > 119 |
| 1000 | G4 fine interests + broad groups | 3 | 0.963 > 0.927 | 0.967 | 0.67 > 0.44 | 0.33 > 0.00 | 0.96 / 0.95 > 0.94 / 0.93 | 1.00 / 0.99 > 0.99 / 0.98 | 28.7 > 24.3 | 244 > 286 |
| 1000 | G4R recency weights, new interests | 3 | 0.963 > 0.927 | 0.967 | 0.67 > 0.44 | 0.33 > 0.00 | 0.96 / 0.95 > 0.94 / 0.93 | 1.00 / 0.99 > 0.99 / 0.98 | 28.7 > 24.3 | 245 > 283 |
| 2000 | G0 six axes | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.97 / 0.92 > 0.96 / 0.93 | 1.00 / 0.98 > 0.99 / 0.98 | 7.7 | 58 > 55 |
| 2000 | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.98 / 0.96 > 0.96 / 0.95 | 0.99 / 0.99 > 0.99 / 0.98 | 7.7 > 8.0 | 198 > 196 |
| 2000 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.33 > 0.00 | 0.99 / 0.96 > 0.95 / 0.95 | 1.00 / 0.99 > 0.99 / 0.99 | 8.0 > 7.7 | 155 > 104 |
| 2000 | G3 warm start | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.98 / 0.96 > 0.96 / 0.95 | 0.99 / 0.99 > 0.99 / 0.98 | 7.7 > 8.0 | 198 > 196 |
| 2000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.33 > 0.00 | 0.98 / 0.95 > 0.96 / 0.95 | 1.00 / 0.99 > 0.99 / 0.98 | 29.7 > 27.3 | 392 > 429 |
| 2000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.33 > 0.00 | 0.98 / 0.95 > 0.96 / 0.95 | 1.00 / 0.99 > 0.99 / 0.98 | 29.7 > 27.3 | 394 > 434 |

### Open Library, today's cases (format 3)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.57 > 0.64 | 0.24 > 0.29 | 0.56 / 0.09 > 0.55 / 0.01 | 0.83 / 0.28 > 0.78 / 0.05 | 3.0 | 3.0 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | 21 | 0.997 > 0.993 | 0.995 | 0.76 | 0.86 > 1.00 | 0.61 / 0.03 > 0.66 / 0.00 | 0.86 / 0.19 > 0.87 / 0.03 | 2.6 > 2.3 | 2.6 > 2.3 |
| no leaning (1 work of each kind) | G0 six axes | 3 | 1.000 | 1.000 | 0.43 > 0.52 | n/a | 0.57 / 0.00 > 0.59 / 0.00 | 0.90 / 0.00 > 0.91 / 0.00 | 2.3 | 2.3 |
| one interest (8 works) | G0 six axes | 21 | 0.983 > 1.000 | 0.981 > 1.000 | 1.00 | n/a | 0.61 / 0.02 > 0.60 / 0.00 | 0.90 / 0.12 > 0.85 / 0.01 | 2.7 > 2.8 | 2.7 > 2.8 |
| three interests (5 + 5 + 5) | G0 six axes | 21 | 1.000 | 1.000 | 0.70 > 0.62 | n/a | 0.73 / 0.07 > 0.73 / 0.01 | 0.92 / 0.27 > 0.89 / 0.03 | 3.0 | 3.0 |
| tiny (2 works) | G0 six axes | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G0 six axes | 21 | 1.000 | 1.000 | 0.76 > 0.67 | n/a | 0.84 / 0.09 > 0.80 / 0.01 | 0.96 / 0.29 > 0.93 / 0.04 | 2.0 | 2.0 |
| all | G0 six axes | 129 | 0.993 > 0.999 | 0.992 > 0.999 | 0.79 > 0.78 | 0.55 > 0.64 | 0.60 / 0.05 > 0.62 / 0.01 | 0.87 / 0.19 > 0.84 / 0.03 | 2.4 > 2.3 | 2.4 > 2.3 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.79 | 0.62 > 0.57 | 0.40 / 0.03 > 0.48 / 0.01 | 0.80 / 0.19 > 0.76 / 0.05 | 4.6 > 4.3 | 4.6 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 0.994 > 0.993 | 0.990 > 0.995 | 0.71 > 0.69 | 0.95 > 1.00 | 0.46 / 0.01 > 0.52 / 0.00 | 0.85 / 0.16 > 0.83 / 0.02 | 4.5 > 4.2 | 4.5 > 4.2 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.38 > 0.62 | n/a | 0.62 / 0.00 > 0.56 / 0.00 | 0.94 / 0.00 > 0.91 / 0.00 | 2.3 > 2.7 | 2.3 > 2.7 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 0.983 > 1.000 | 0.981 > 1.000 | 1.00 | n/a | 0.53 / 0.01 > 0.54 / 0.00 | 0.88 / 0.10 > 0.83 / 0.01 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 0.996 > 1.000 | 0.995 > 1.000 | 0.54 > 0.59 | n/a | 0.61 / 0.03 > 0.67 / 0.00 | 0.88 / 0.20 > 0.87 / 0.02 | 4.2 > 3.7 | 4.1 > 3.7 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.71 > 0.64 | n/a | 0.69 / 0.04 > 0.75 / 0.01 | 0.93 / 0.21 > 0.90 / 0.04 | 3.0 > 2.5 | 3.0 > 2.5 |
| all | G4 fine interests + broad groups | 129 | 0.992 > 0.999 | 0.991 > 0.999 | 0.78 | 0.79 | 0.50 / 0.02 > 0.55 / 0.00 | 0.85 / 0.15 > 0.82 / 0.03 | 3.4 > 3.1 | 3.4 > 3.1 |

### Open Library, today's cases (format 4, cut at 512 tokens)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | 21 | 0.993 > 1.000 | 0.990 > 1.000 | 0.60 > 0.67 | 0.29 > 0.33 | 0.56 / 0.09 > 0.55 / 0.01 | 0.83 / 0.28 > 0.78 / 0.05 | 3.1 > 3.0 | 3.1 > 3.0 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | 21 | 0.997 > 0.995 | 0.995 | 0.74 > 0.79 | 0.86 > 0.95 | 0.60 / 0.03 > 0.67 / 0.00 | 0.85 / 0.18 > 0.87 / 0.03 | 2.7 > 2.2 | 2.7 > 2.2 |
| no leaning (1 work of each kind) | G0 six axes | 3 | 1.000 | 1.000 | 0.43 | n/a | 0.57 / 0.00 > 0.66 / 0.00 | 0.90 / 0.00 > 0.91 / 0.00 | 2.3 > 1.7 | 2.3 > 1.7 |
| one interest (8 works) | G0 six axes | 21 | 0.986 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.61 / 0.02 > 0.58 / 0.00 | 0.89 / 0.12 > 0.84 / 0.01 | 2.6 > 2.8 | 2.6 > 2.8 |
| three interests (5 + 5 + 5) | G0 six axes | 21 | 1.000 | 1.000 | 0.68 > 0.62 | n/a | 0.72 / 0.07 > 0.73 / 0.01 | 0.92 / 0.27 > 0.89 / 0.03 | 3.0 | 3.0 |
| tiny (2 works) | G0 six axes | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.68 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G0 six axes | 21 | 1.000 | 1.000 | 0.79 > 0.67 | n/a | 0.84 / 0.11 > 0.80 / 0.01 | 0.96 / 0.31 > 0.93 / 0.04 | 2.0 | 2.0 |
| all | G0 six axes | 129 | 0.993 > 0.999 | 0.993 > 0.999 | 0.79 > 0.78 | 0.57 > 0.64 | 0.60 / 0.05 > 0.62 / 0.01 | 0.87 / 0.19 > 0.83 / 0.03 | 2.4 > 2.3 | 2.4 > 2.3 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 0.989 > 1.000 | 0.986 > 1.000 | 0.76 > 0.79 | 0.62 > 0.57 | 0.42 / 0.03 > 0.47 / 0.01 | 0.80 / 0.20 > 0.76 / 0.04 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 0.994 > 0.995 | 0.990 > 0.995 | 0.71 > 0.74 | 0.95 > 1.00 | 0.46 / 0.01 > 0.52 / 0.00 | 0.85 / 0.16 > 0.83 / 0.02 | 4.5 > 4.2 | 4.5 > 4.2 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.38 > 0.62 | n/a | 0.62 / 0.00 > 0.56 / 0.00 | 0.93 / 0.00 > 0.91 / 0.00 | 2.3 > 2.7 | 2.3 > 2.7 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 0.986 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.52 / 0.01 > 0.54 / 0.00 | 0.87 / 0.10 > 0.83 / 0.01 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 0.996 > 1.000 | 0.995 > 1.000 | 0.52 > 0.59 | n/a | 0.60 / 0.03 > 0.67 / 0.00 | 0.87 / 0.19 > 0.86 / 0.02 | 4.2 > 3.7 | 4.2 > 3.7 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.04 > 0.68 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.71 > 0.64 | n/a | 0.71 / 0.04 > 0.75 / 0.01 | 0.94 / 0.20 > 0.90 / 0.04 | 2.9 > 2.5 | 2.9 > 2.5 |
| all | G4 fine interests + broad groups | 129 | 0.991 > 0.999 | 0.991 > 0.999 | 0.78 > 0.79 | 0.79 | 0.50 / 0.02 > 0.55 / 0.00 | 0.85 / 0.15 > 0.81 / 0.02 | 3.3 > 3.1 | 3.3 > 3.1 |

### Open Library, today's cases (format 4, chunked)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | 21 | 1.000 | 1.000 | 0.57 > 0.64 | 0.24 > 0.29 | 0.56 / 0.09 > 0.57 / 0.01 | 0.84 / 0.28 > 0.79 / 0.05 | 3.0 | 3.0 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | 21 | 0.997 > 0.995 | 0.995 | 0.74 > 0.79 | 0.86 > 0.95 | 0.60 / 0.03 > 0.66 / 0.00 | 0.86 / 0.18 > 0.87 / 0.03 | 2.7 > 2.2 | 2.7 > 2.2 |
| no leaning (1 work of each kind) | G0 six axes | 3 | 1.000 | 1.000 | 0.38 > 0.43 | n/a | 0.58 / 0.00 > 0.67 / 0.00 | 0.90 / 0.00 > 0.91 / 0.00 | 2.3 > 1.7 | 2.3 > 1.7 |
| one interest (8 works) | G0 six axes | 21 | 0.986 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.61 / 0.02 > 0.57 / 0.00 | 0.89 / 0.12 > 0.84 / 0.01 | 2.7 > 2.8 | 2.7 > 2.8 |
| three interests (5 + 5 + 5) | G0 six axes | 21 | 1.000 | 1.000 | 0.70 > 0.62 | n/a | 0.73 / 0.07 > 0.73 / 0.01 | 0.92 / 0.27 > 0.89 / 0.03 | 3.0 | 3.0 |
| tiny (2 works) | G0 six axes | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.05 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G0 six axes | 21 | 1.000 | 1.000 | 0.79 > 0.67 | n/a | 0.84 / 0.09 > 0.80 / 0.01 | 0.96 / 0.29 > 0.93 / 0.04 | 2.0 | 2.0 |
| all | G0 six axes | 129 | 0.994 > 0.999 | 0.995 > 0.999 | 0.79 > 0.78 | 0.55 > 0.62 | 0.60 / 0.05 > 0.62 / 0.01 | 0.87 / 0.19 > 0.84 / 0.03 | 2.4 > 2.3 | 2.4 > 2.3 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 0.989 > 1.000 | 0.986 > 1.000 | 0.74 > 0.79 | 0.57 | 0.42 / 0.04 > 0.48 / 0.01 | 0.80 / 0.22 > 0.76 / 0.04 | 4.4 > 4.3 | 4.4 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 0.994 > 0.995 | 0.990 > 0.995 | 0.71 > 0.74 | 0.95 > 1.00 | 0.46 / 0.01 > 0.52 / 0.00 | 0.85 / 0.16 > 0.83 / 0.02 | 4.6 > 4.2 | 4.6 > 4.2 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 > 0.57 | n/a | 0.63 / 0.00 > 0.57 / 0.00 | 0.94 / 0.00 > 0.91 / 0.00 | 2.3 > 2.7 | 2.3 > 2.7 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 0.986 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.53 / 0.01 > 0.53 / 0.00 | 0.88 / 0.10 > 0.83 / 0.01 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 0.996 > 1.000 | 0.995 > 1.000 | 0.56 > 0.57 | n/a | 0.61 / 0.03 > 0.67 / 0.00 | 0.88 / 0.20 > 0.87 / 0.02 | 4.2 > 3.7 | 4.1 > 3.7 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 0.983 > 1.000 | 0.986 > 1.000 | 1.00 | n/a | 0.29 / 0.00 > 0.35 / 0.00 | 0.73 / 0.05 > 0.69 / 0.01 | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.71 > 0.64 | n/a | 0.71 / 0.04 > 0.75 / 0.01 | 0.94 / 0.21 > 0.90 / 0.04 | 2.9 > 2.4 | 2.9 > 2.4 |
| all | G4 fine interests + broad groups | 129 | 0.991 > 0.999 | 0.991 > 0.999 | 0.78 | 0.76 > 0.79 | 0.51 / 0.02 > 0.55 / 0.00 | 0.85 / 0.15 > 0.82 / 0.02 | 3.3 > 3.1 | 3.3 > 3.1 |

### Text formats, tastes of long descriptions only

| Format | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| format 3 | G0 six axes | 14 | 1.000 | 1.000 | 0.93 > 1.00 | n/a | 0.73 / 0.04 > 0.70 / 0.00 | 0.95 / 0.20 > 0.89 / 0.01 |
| format 3 | G4 fine interests + broad groups | 14 | 1.000 | 1.000 | 0.96 > 1.00 | n/a | 0.57 / 0.02 > 0.65 / 0.00 | 0.89 / 0.14 > 0.87 / 0.01 |
| format 4, cut at 512 tokens | G0 six axes | 14 | 1.000 | 1.000 | 0.93 > 1.00 | n/a | 0.71 / 0.04 > 0.67 / 0.00 | 0.95 / 0.19 > 0.88 / 0.01 |
| format 4, cut at 512 tokens | G4 fine interests + broad groups | 14 | 1.000 | 1.000 | 0.93 > 1.00 | n/a | 0.52 / 0.02 > 0.67 / 0.00 | 0.87 / 0.14 > 0.88 / 0.02 |
| format 4, chunked | G0 six axes | 14 | 1.000 | 1.000 | 0.93 > 1.00 | n/a | 0.71 / 0.03 > 0.67 / 0.00 | 0.94 / 0.18 > 0.87 / 0.01 |
| format 4, chunked | G4 fine interests + broad groups | 14 | 1.000 | 1.000 | 0.96 > 1.00 | n/a | 0.52 / 0.01 > 0.64 / 0.00 | 0.88 / 0.12 > 0.87 / 0.01 |

### Sub-genres, today's cases

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | 60 | 1.000 | 1.000 | 0.56 > 0.53 | 0.13 > 0.08 | 0.74 / 0.03 > 0.79 / 0.03 | 0.92 / 0.10 > 0.93 / 0.07 | 3.0 > 2.7 | 3.0 > 2.7 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | 60 | 1.000 | 1.000 | 0.72 > 0.55 | 1.00 | 0.83 / 0.02 > 0.85 / 0.01 | 0.96 / 0.08 > 0.95 / 0.06 | 2.4 > 2.2 | 2.4 > 2.2 |
| no leaning (1 work of each kind) | G0 six axes | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.87 / 0.00 > 0.90 / 0.00 | 0.97 / 0.00 > 0.98 / 0.00 | 4.7 > 4.3 | 4.7 > 4.3 |
| one interest (8 works) | G0 six axes | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.83 / 0.01 > 0.82 / 0.01 | 0.97 / 0.05 > 0.94 / 0.04 | 2.6 | 2.6 |
| three interests (5 + 5 + 5) | G0 six axes | 60 | 1.000 | 1.000 | 0.72 > 0.65 | n/a | 0.88 / 0.05 > 0.90 / 0.04 | 0.97 / 0.12 > 0.97 / 0.09 | 2.7 | 2.7 |
| tiny (2 works) | G0 six axes | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 | 1.0 | 1.0 |
| two interests (6 + 6) | G0 six axes | 60 | 1.000 | 1.000 | 0.89 > 0.87 | n/a | 0.91 / 0.02 | 0.98 / 0.09 > 0.97 / 0.06 | 2.0 | 2.0 |
| all | G0 six axes | 363 | 1.000 | 1.000 | 0.81 > 0.76 | 0.57 > 0.54 | 0.81 / 0.02 > 0.83 / 0.02 | 0.95 / 0.08 > 0.95 / 0.06 | 2.3 > 2.2 | 2.3 > 2.2 |
| large and small (10 + 2) | G1 coverage start, k-means over all | 60 | 1.000 | 1.000 | 0.67 > 0.64 | 0.42 > 0.35 | 0.68 / 0.01 > 0.72 / 0.02 | 0.91 / 0.07 > 0.91 / 0.05 | 4.5 > 4.3 | 4.5 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G1 coverage start, k-means over all | 60 | 1.000 | 1.000 | 0.69 > 0.55 | 1.00 | 0.74 / 0.01 > 0.77 / 0.01 | 0.95 / 0.06 > 0.93 / 0.05 | 4.2 > 3.8 | 4.2 > 3.8 |
| no leaning (1 work of each kind) | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.18 > 0.17 | n/a | 0.87 / 0.00 > 0.89 / 0.00 | 0.99 / 0.00 > 0.98 / 0.00 | 5.3 > 4.7 | 5.3 > 4.7 |
| one interest (8 works) | G1 coverage start, k-means over all | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.79 / 0.01 | 0.97 / 0.04 > 0.93 / 0.03 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G1 coverage start, k-means over all | 60 | 1.000 | 1.000 | 0.70 > 0.69 | n/a | 0.85 / 0.03 > 0.88 / 0.03 | 0.96 / 0.10 > 0.96 / 0.07 | 3.3 > 3.2 | 3.3 > 3.2 |
| tiny (2 works) | G1 coverage start, k-means over all | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 | 1.0 | 1.0 |
| two interests (6 + 6) | G1 coverage start, k-means over all | 60 | 1.000 | 1.000 | 0.88 | n/a | 0.90 / 0.02 > 0.91 / 0.02 | 0.97 / 0.09 > 0.97 / 0.06 | 2.2 > 2.1 | 2.2 > 2.1 |
| all | G1 coverage start, k-means over all | 363 | 1.000 | 1.000 | 0.82 > 0.79 | 0.71 > 0.68 | 0.77 / 0.01 > 0.80 / 0.01 | 0.95 / 0.06 > 0.94 / 0.05 | 3.1 > 2.9 | 3.1 > 2.9 |
| large and small (10 + 2) | G2 k-means++ over all | 60 | 1.000 | 1.000 | 0.68 > 0.64 | 0.50 > 0.33 | 0.70 / 0.02 > 0.73 / 0.01 | 0.92 / 0.08 > 0.91 / 0.05 | 4.6 > 4.5 | 4.6 > 4.5 |
| library books and wishes (10 light + 3 heavy) | G2 k-means++ over all | 60 | 1.000 | 1.000 | 0.67 > 0.54 | 1.00 | 0.73 / 0.01 > 0.76 / 0.01 | 0.95 / 0.06 > 0.93 / 0.04 | 4.6 > 4.1 | 4.6 > 4.1 |
| no leaning (1 work of each kind) | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.18 > 0.12 | n/a | 0.88 / 0.00 | 0.98 / 0.00 > 0.96 / 0.00 | 5.0 > 5.3 | 5.0 > 5.3 |
| one interest (8 works) | G2 k-means++ over all | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.81 / 0.01 | 0.97 / 0.05 > 0.94 / 0.03 | 3.1 > 3.0 | 3.1 > 3.0 |
| three interests (5 + 5 + 5) | G2 k-means++ over all | 60 | 1.000 | 1.000 | 0.65 > 0.68 | n/a | 0.85 / 0.02 > 0.88 / 0.03 | 0.96 / 0.09 > 0.96 / 0.08 | 3.5 > 3.1 | 3.5 > 3.1 |
| tiny (2 works) | G2 k-means++ over all | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 | 1.0 | 1.0 |
| two interests (6 + 6) | G2 k-means++ over all | 60 | 1.000 | 1.000 | 0.83 > 0.86 | n/a | 0.88 / 0.02 > 0.90 / 0.02 | 0.97 / 0.09 > 0.96 / 0.06 | 2.4 > 2.2 | 2.4 > 2.2 |
| all | G2 k-means++ over all | 363 | 1.000 | 1.000 | 0.80 > 0.78 | 0.75 > 0.67 | 0.77 / 0.01 > 0.80 / 0.01 | 0.95 / 0.06 > 0.94 / 0.05 | 3.2 > 3.0 | 3.2 > 3.0 |
| large and small (10 + 2) | G3 warm start | 60 | 1.000 | 1.000 | 0.67 > 0.64 | 0.42 > 0.35 | 0.68 / 0.01 > 0.72 / 0.02 | 0.91 / 0.07 > 0.91 / 0.05 | 4.5 > 4.3 | 4.5 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G3 warm start | 60 | 1.000 | 1.000 | 0.69 > 0.55 | 1.00 | 0.74 / 0.01 > 0.77 / 0.01 | 0.95 / 0.06 > 0.93 / 0.05 | 4.2 > 3.8 | 4.2 > 3.8 |
| no leaning (1 work of each kind) | G3 warm start | 3 | 1.000 | 1.000 | 0.18 > 0.17 | n/a | 0.87 / 0.00 > 0.89 / 0.00 | 0.99 / 0.00 > 0.98 / 0.00 | 5.3 > 4.7 | 5.3 > 4.7 |
| one interest (8 works) | G3 warm start | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.79 / 0.01 | 0.97 / 0.04 > 0.93 / 0.03 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G3 warm start | 60 | 1.000 | 1.000 | 0.70 > 0.69 | n/a | 0.85 / 0.03 > 0.88 / 0.03 | 0.96 / 0.10 > 0.96 / 0.07 | 3.3 > 3.2 | 3.3 > 3.2 |
| tiny (2 works) | G3 warm start | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 | 1.0 | 1.0 |
| two interests (6 + 6) | G3 warm start | 60 | 1.000 | 1.000 | 0.88 | n/a | 0.90 / 0.02 > 0.91 / 0.02 | 0.97 / 0.09 > 0.97 / 0.06 | 2.2 > 2.1 | 2.2 > 2.1 |
| all | G3 warm start | 363 | 1.000 | 1.000 | 0.82 > 0.79 | 0.71 > 0.68 | 0.77 / 0.01 > 0.80 / 0.01 | 0.95 / 0.06 > 0.94 / 0.05 | 3.1 > 2.9 | 3.1 > 2.9 |
| large and small (10 + 2) | G4 fine interests + broad groups | 60 | 1.000 | 1.000 | 0.67 > 0.64 | 0.42 > 0.35 | 0.68 / 0.01 > 0.72 / 0.02 | 0.91 / 0.07 > 0.91 / 0.05 | 4.5 > 4.3 | 4.5 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 60 | 1.000 | 1.000 | 0.69 > 0.55 | 1.00 | 0.74 / 0.01 > 0.77 / 0.01 | 0.95 / 0.06 > 0.93 / 0.05 | 4.2 > 3.8 | 4.2 > 3.8 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.85 / 0.00 > 0.86 / 0.00 | 0.99 / 0.00 > 0.98 / 0.00 | 5.7 | 5.7 |
| one interest (8 works) | G4 fine interests + broad groups | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.79 / 0.01 | 0.97 / 0.04 > 0.93 / 0.03 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 60 | 1.000 | 1.000 | 0.70 > 0.71 | n/a | 0.85 / 0.03 > 0.87 / 0.03 | 0.96 / 0.10 > 0.96 / 0.07 | 3.3 | 3.3 |
| tiny (2 works) | G4 fine interests + broad groups | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 60 | 1.000 | 1.000 | 0.88 | n/a | 0.90 / 0.02 > 0.91 / 0.02 | 0.97 / 0.09 > 0.97 / 0.06 | 2.2 > 2.1 | 2.2 > 2.1 |
| all | G4 fine interests + broad groups | 363 | 1.000 | 1.000 | 0.82 > 0.79 | 0.71 > 0.68 | 0.77 / 0.01 > 0.80 / 0.01 | 0.95 / 0.06 > 0.94 / 0.05 | 3.1 > 2.9 | 3.1 > 2.9 |
| large and small (10 + 2) | G4R recency weights, new interests | 60 | 1.000 | 1.000 | 0.67 > 0.64 | 0.42 > 0.35 | 0.68 / 0.01 > 0.72 / 0.02 | 0.91 / 0.07 > 0.91 / 0.05 | 4.5 > 4.3 | 4.5 > 4.3 |
| library books and wishes (10 light + 3 heavy) | G4R recency weights, new interests | 60 | 1.000 | 1.000 | 0.69 > 0.55 | 1.00 | 0.74 / 0.01 > 0.77 / 0.01 | 0.95 / 0.06 > 0.93 / 0.05 | 4.2 > 3.8 | 4.2 > 3.8 |
| no leaning (1 work of each kind) | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.85 / 0.00 > 0.86 / 0.00 | 0.99 / 0.00 > 0.98 / 0.00 | 5.7 | 5.7 |
| one interest (8 works) | G4R recency weights, new interests | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.79 / 0.01 | 0.97 / 0.04 > 0.93 / 0.03 | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4R recency weights, new interests | 60 | 1.000 | 1.000 | 0.70 > 0.71 | n/a | 0.85 / 0.03 > 0.87 / 0.03 | 0.96 / 0.10 > 0.96 / 0.07 | 3.3 | 3.3 |
| tiny (2 works) | G4R recency weights, new interests | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 | 1.0 | 1.0 |
| two interests (6 + 6) | G4R recency weights, new interests | 60 | 1.000 | 1.000 | 0.88 | n/a | 0.90 / 0.02 > 0.91 / 0.02 | 0.97 / 0.09 > 0.97 / 0.06 | 2.2 > 2.1 | 2.2 > 2.1 |
| all | G4R recency weights, new interests | 363 | 1.000 | 1.000 | 0.82 > 0.79 | 0.71 > 0.68 | 0.77 / 0.01 > 0.80 / 0.01 | 0.95 / 0.06 > 0.94 / 0.05 | 3.1 > 2.9 | 3.1 > 2.9 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G0 six axes | 303 | 10 | 0.85 > 0.88 |
| G1 coverage start, k-means over all | 303 | 10 | 0.72 > 0.79 |
| G2 k-means++ over all | 303 | 10 | 0.66 > 0.70 |
| G3 warm start | 303 | 10 | 1.00 |
| G4 fine interests + broad groups | 303 | 10 | 1.00 |
| G4R recency weights, new interests | 303 | 10 | 1.00 |

### Sub-genres: where a scale ends

| Family | Grouping | Scale ends | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 six axes | other interests | 60 | 1.000 | 1.000 | 0.57 > 0.53 | 0.18 > 0.08 | 0.60 / 0.01 > 0.68 / 0.01 | 0.81 / 0.05 > 0.82 / 0.05 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | other interests | 60 | 1.000 | 1.000 | 0.72 > 0.55 | 1.00 | 0.79 / 0.01 > 0.83 / 0.01 | 0.92 / 0.07 > 0.93 / 0.06 |
| no leaning (1 work of each kind) | G0 six axes | other interests | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.85 / 0.00 > 0.90 / 0.00 | 0.96 / 0.00 > 0.98 / 0.00 |
| one interest (8 works) | G0 six axes | other interests | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.35 / 0.00 > 0.44 / 0.00 | 0.57 / 0.00 > 0.63 / 0.00 |
| three interests (5 + 5 + 5) | G0 six axes | other interests | 60 | 1.000 | 1.000 | 0.72 > 0.65 | n/a | 0.87 / 0.05 > 0.90 / 0.04 | 0.96 / 0.12 > 0.97 / 0.09 |
| tiny (2 works) | G0 six axes | other interests | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 |
| two interests (6 + 6) | G0 six axes | other interests | 60 | 1.000 | 1.000 | 0.89 > 0.87 | n/a | 0.90 / 0.02 > 0.91 / 0.02 | 0.97 / 0.08 > 0.97 / 0.06 |
| all | G0 six axes | other interests | 363 | 1.000 | 1.000 | 0.81 > 0.76 | 0.59 > 0.54 | 0.70 / 0.02 > 0.75 / 0.02 | 0.86 / 0.06 > 0.87 / 0.05 |
| large and small (10 + 2) | G0 six axes | other interests, not siblings | 60 | 1.000 | 1.000 | 0.56 > 0.53 | 0.13 > 0.08 | 0.74 / 0.03 > 0.79 / 0.03 | 0.92 / 0.10 > 0.93 / 0.07 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | other interests, not siblings | 60 | 1.000 | 1.000 | 0.72 > 0.55 | 1.00 | 0.83 / 0.02 > 0.85 / 0.01 | 0.96 / 0.08 > 0.95 / 0.06 |
| no leaning (1 work of each kind) | G0 six axes | other interests, not siblings | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.87 / 0.00 > 0.90 / 0.00 | 0.97 / 0.00 > 0.98 / 0.00 |
| one interest (8 works) | G0 six axes | other interests, not siblings | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.83 / 0.01 > 0.82 / 0.01 | 0.97 / 0.05 > 0.94 / 0.04 |
| three interests (5 + 5 + 5) | G0 six axes | other interests, not siblings | 60 | 1.000 | 1.000 | 0.72 > 0.65 | n/a | 0.88 / 0.05 > 0.90 / 0.04 | 0.97 / 0.12 > 0.97 / 0.09 |
| tiny (2 works) | G0 six axes | other interests, not siblings | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 |
| two interests (6 + 6) | G0 six axes | other interests, not siblings | 60 | 1.000 | 1.000 | 0.89 > 0.87 | n/a | 0.91 / 0.02 | 0.98 / 0.09 > 0.97 / 0.06 |
| all | G0 six axes | other interests, not siblings | 363 | 1.000 | 1.000 | 0.81 > 0.76 | 0.57 > 0.54 | 0.81 / 0.02 > 0.83 / 0.02 | 0.95 / 0.08 > 0.95 / 0.06 |
| large and small (10 + 2) | G0 six axes | own band | 60 | 1.000 | 1.000 | 0.55 > 0.53 | 0.10 > 0.07 | 0.81 / 0.03 > 0.85 / 0.03 | 0.96 / 0.11 > 0.96 / 0.08 |
| library books and wishes (10 light + 3 heavy) | G0 six axes | own band | 60 | 1.000 | 1.000 | 0.68 > 0.55 | 1.00 | 0.88 / 0.02 > 0.89 / 0.02 | 0.98 / 0.10 > 0.97 / 0.07 |
| no leaning (1 work of each kind) | G0 six axes | own band | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.89 / 0.00 > 0.90 / 0.00 | 0.98 / 0.00 |
| one interest (8 works) | G0 six axes | own band | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.88 / 0.01 > 0.90 / 0.01 | 0.99 / 0.05 > 0.97 / 0.04 |
| three interests (5 + 5 + 5) | G0 six axes | own band | 60 | 1.000 | 1.000 | 0.72 > 0.65 | n/a | 0.93 / 0.05 | 0.99 / 0.14 > 0.98 / 0.10 |
| tiny (2 works) | G0 six axes | own band | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 |
| two interests (6 + 6) | G0 six axes | own band | 60 | 1.000 | 1.000 | 0.89 > 0.87 | n/a | 0.95 / 0.03 > 0.94 / 0.03 | 0.99 / 0.10 > 0.98 / 0.07 |
| all | G0 six axes | own band | 363 | 1.000 | 1.000 | 0.80 > 0.76 | 0.55 > 0.53 | 0.85 / 0.02 > 0.87 / 0.02 | 0.97 / 0.09 > 0.97 / 0.06 |
| large and small (10 + 2) | G4 fine interests + broad groups | other interests | 60 | 1.000 | 1.000 | 0.80 > 0.68 | 0.70 > 0.43 | 0.42 / 0.00 > 0.51 / 0.01 | 0.67 / 0.03 > 0.70 / 0.02 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | other interests | 60 | 1.000 | 1.000 | 0.66 > 0.55 | 1.00 | 0.52 / 0.00 > 0.62 / 0.01 | 0.73 / 0.03 > 0.79 / 0.03 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | other interests | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.83 / 0.00 > 0.86 / 0.00 | 0.98 / 0.00 |
| one interest (8 works) | G4 fine interests + broad groups | other interests | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.28 / 0.00 > 0.37 / 0.00 | 0.53 / 0.00 > 0.57 / 0.00 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | other interests | 60 | 1.000 | 1.000 | 0.69 > 0.71 | n/a | 0.83 / 0.02 > 0.86 / 0.03 | 0.95 / 0.09 > 0.95 / 0.07 |
| tiny (2 works) | G4 fine interests + broad groups | other interests | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 |
| two interests (6 + 6) | G4 fine interests + broad groups | other interests | 60 | 1.000 | 1.000 | 0.88 | n/a | 0.88 / 0.02 > 0.90 / 0.02 | 0.96 / 0.08 > 0.97 / 0.06 |
| all | G4 fine interests + broad groups | other interests | 363 | 1.000 | 1.000 | 0.83 > 0.80 | 0.85 > 0.72 | 0.60 / 0.01 > 0.67 / 0.01 | 0.80 / 0.04 > 0.82 / 0.03 |
| large and small (10 + 2) | G4 fine interests + broad groups | other interests, not siblings | 60 | 1.000 | 1.000 | 0.67 > 0.64 | 0.42 > 0.35 | 0.68 / 0.01 > 0.72 / 0.02 | 0.91 / 0.07 > 0.91 / 0.05 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | other interests, not siblings | 60 | 1.000 | 1.000 | 0.69 > 0.55 | 1.00 | 0.74 / 0.01 > 0.77 / 0.01 | 0.95 / 0.06 > 0.93 / 0.05 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | other interests, not siblings | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.85 / 0.00 > 0.86 / 0.00 | 0.99 / 0.00 > 0.98 / 0.00 |
| one interest (8 works) | G4 fine interests + broad groups | other interests, not siblings | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.79 / 0.01 | 0.97 / 0.04 > 0.93 / 0.03 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | other interests, not siblings | 60 | 1.000 | 1.000 | 0.70 > 0.71 | n/a | 0.85 / 0.03 > 0.87 / 0.03 | 0.96 / 0.10 > 0.96 / 0.07 |
| tiny (2 works) | G4 fine interests + broad groups | other interests, not siblings | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 |
| two interests (6 + 6) | G4 fine interests + broad groups | other interests, not siblings | 60 | 1.000 | 1.000 | 0.88 | n/a | 0.90 / 0.02 > 0.91 / 0.02 | 0.97 / 0.09 > 0.97 / 0.06 |
| all | G4 fine interests + broad groups | other interests, not siblings | 363 | 1.000 | 1.000 | 0.82 > 0.79 | 0.71 > 0.68 | 0.77 / 0.01 > 0.80 / 0.01 | 0.95 / 0.06 > 0.94 / 0.05 |
| large and small (10 + 2) | G4 fine interests + broad groups | own band | 60 | 1.000 | 1.000 | 0.63 > 0.61 | 0.32 > 0.25 | 0.76 / 0.01 > 0.82 / 0.02 | 0.95 / 0.08 > 0.95 / 0.07 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | own band | 60 | 1.000 | 1.000 | 0.64 > 0.55 | 1.00 | 0.82 / 0.01 > 0.85 / 0.01 | 0.98 / 0.08 > 0.97 / 0.06 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | own band | 3 | 1.000 | 1.000 | 0.18 > 0.15 | n/a | 0.85 / 0.00 > 0.87 / 0.00 | 0.99 / 0.00 > 0.98 / 0.00 |
| one interest (8 works) | G4 fine interests + broad groups | own band | 60 | 1.000 | 1.000 | 1.00 | n/a | 0.84 / 0.01 > 0.87 / 0.01 | 0.98 / 0.05 > 0.97 / 0.04 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | own band | 60 | 1.000 | 1.000 | 0.70 > 0.71 | n/a | 0.91 / 0.03 | 0.99 / 0.12 > 0.98 / 0.08 |
| tiny (2 works) | G4 fine interests + broad groups | own band | 60 | 0.999 > 1.000 | 0.998 > 1.000 | 1.00 | n/a | 0.65 / 0.00 > 0.73 / 0.00 | 0.93 / 0.03 > 0.93 / 0.02 |
| two interests (6 + 6) | G4 fine interests + broad groups | own band | 60 | 1.000 | 1.000 | 0.88 | n/a | 0.94 / 0.03 > 0.93 / 0.03 | 0.99 / 0.10 > 0.98 / 0.07 |
| all | G4 fine interests + broad groups | own band | 363 | 1.000 | 1.000 | 0.80 > 0.78 | 0.66 > 0.62 | 0.82 / 0.02 > 0.85 / 0.02 | 0.97 / 0.07 > 0.96 / 0.06 |

### Groups kept as a taste grows (40 works, then 10 more ten times)

| Grouping | Tastes | Groups kept | Groups at 40 | Works at the end | Groups at the end |
| --- | --- | --- | --- | --- | --- |
| G0 six axes | 20 | 1.00 | 4.5 | 140 | 4.5 > 4.8 |
| G1 coverage start, k-means over all | 20 | 0.99 > 1.00 | 4.7 > 4.5 | 140 | 5.3 > 5.8 |
| G2 k-means++ over all | 20 | 0.97 | 4.7 > 4.5 | 140 | 4.8 > 5.5 |
| G3 warm start | 20 | 1.00 | 4.7 > 4.5 | 140 | 5.7 > 5.9 |
| G4 fine interests + broad groups | 20 | 0.99 | 6.5 > 6.3 | 140 | 12.3 > 10.1 |
| G4R recency weights, new interests | 20 | 0.99 | 7.0 > 6.4 | 140 | 12.6 > 11.4 |

### New interests (40 old works in three kinds, then 3 recent)

| Grouping | Tastes | New kind found | Old groups kept | Found when the 3 are of old kinds |
| --- | --- | --- | --- | --- |
| G0 six axes | 60 | 0.27 > 0.28 | 1.00 | 0.00 |
| G1 coverage start, k-means over all | 60 | 0.22 > 0.25 | 1.00 | 0.00 |
| G2 k-means++ over all | 60 | 0.03 > 0.10 | 1.00 > 0.99 | 0.00 |
| G3 warm start | 60 | 0.10 > 0.15 | 1.00 | 0.00 |
| G4 fine interests + broad groups | 60 | 0.35 > 0.37 | 0.99 > 1.00 | 0.03 > 0.02 |
| G4R recency weights, new interests | 60 | 0.98 > 0.95 | 0.98 > 1.00 | 0.05 > 0.02 |

### Large tastes (held 0.5, 30 finished in two kinds, 5 wishes in a third)

| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Axes | Build (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 500 | G0 six axes | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.98 / 0.96 > 0.95 / 0.92 | 1.00 / 0.99 > 0.99 / 0.97 | 12.0 | 57 > 55 |
| 500 | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.00 | 0.98 / 0.96 > 0.96 / 0.92 | 1.00 / 0.99 > 0.99 / 0.98 | 12.0 | 86 > 83 |
| 500 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 1.00 / 0.96 > 0.96 / 0.93 | 1.00 / 0.99 > 0.99 / 0.99 | 10.3 > 11.0 | 26 |
| 500 | G3 warm start | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.00 | 0.98 / 0.96 > 0.96 / 0.92 | 1.00 / 0.99 > 0.99 / 0.98 | 12.0 | 86 > 83 |
| 500 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.96 / 0.96 | 1.00 / 1.00 > 0.99 / 0.99 | 29.7 > 29.3 | 203 > 233 |
| 500 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.96 / 0.96 | 1.00 / 1.00 > 0.99 / 0.99 | 29.7 > 29.3 | 203 > 233 |
| 1000 | G0 six axes | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.00 | 0.97 / 0.97 > 0.95 / 0.91 | 1.00 / 1.00 > 0.98 / 0.98 | 12.0 > 11.7 | 56 > 54 |
| 1000 | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.33 > 0.44 | 0.00 > 0.33 | 0.99 / 0.98 > 0.98 / 0.96 | 1.00 / 1.00 > 1.00 / 0.99 | 12.0 | 124 > 121 |
| 1000 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.33 > 0.44 | 0.00 > 0.33 | 0.99 / 0.98 > 0.98 / 0.96 | 1.00 / 1.00 > 1.00 / 0.99 | 12.0 > 11.3 | 58 > 52 |
| 1000 | G3 warm start | 3 | 1.000 | 1.000 | 0.33 > 0.44 | 0.00 > 0.33 | 0.99 / 0.98 > 0.98 / 0.96 | 1.00 / 1.00 > 1.00 / 0.99 | 12.0 | 124 > 122 |
| 1000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.98 / 0.98 > 0.97 / 0.96 | 1.00 / 1.00 > 0.99 / 0.99 | 30.0 > 29.0 | 249 > 273 |
| 1000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.98 / 0.98 > 0.97 / 0.96 | 1.00 / 1.00 > 0.99 / 0.99 | 30.0 > 29.0 | 252 > 273 |
| 2000 | G0 six axes | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.97 / 0.92 > 0.95 / 0.89 | 0.99 / 0.99 > 0.99 / 0.97 | 11.7 > 12.0 | 59 > 57 |
| 2000 | G1 coverage start, k-means over all | 3 | 0.688 > 1.000 | 0.700 > 1.000 | 0.44 | 0.00 > 0.33 | 1.00 / 0.99 > 0.99 / 0.97 | 1.00 / 1.00 > 1.00 / 0.99 | 12.0 | 204 > 198 |
| 2000 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.44 | 0.00 > 0.33 | 1.00 / 0.99 > 0.99 / 0.97 | 1.00 / 1.00 | 11.7 > 11.0 | 134 > 118 |
| 2000 | G3 warm start | 3 | 0.688 > 1.000 | 0.700 > 1.000 | 0.44 | 0.00 > 0.33 | 1.00 / 0.99 > 0.99 / 0.97 | 1.00 / 1.00 > 1.00 / 0.99 | 12.0 | 203 > 198 |
| 2000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.99 / 0.98 > 0.98 / 0.97 | 1.00 / 1.00 > 1.00 / 0.99 | 29.7 > 30.0 | 375 > 389 |
| 2000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.99 / 0.98 > 0.98 / 0.97 | 1.00 / 1.00 > 1.00 / 0.99 | 29.7 > 30.0 | 369 > 393 |
| 5000 | G0 six axes | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.95 / 0.89 > 0.93 / 0.86 | 0.99 / 0.98 > 0.97 / 0.95 | 12.0 | 63 > 64 |
| 5000 | G1 coverage start, k-means over all | 3 | 0.667 > 0.947 | 0.667 > 0.933 | 0.33 > 0.56 | 0.00 > 0.33 | 0.99 / 1.00 > 0.99 / 0.98 | 1.00 / 1.00 | 12.0 | 436 > 438 |
| 5000 | G2 k-means++ over all | 3 | 1.000 > 0.693 | 1.000 > 0.700 | 0.56 > 0.44 | 0.33 > 0.00 | 0.99 / 0.99 > 0.98 / 0.98 | 1.00 / 1.00 | 12.0 > 11.7 | 350 > 250 |
| 5000 | G3 warm start | 3 | 0.667 > 0.947 | 0.667 > 0.933 | 0.33 > 0.56 | 0.00 > 0.33 | 0.99 / 1.00 > 0.99 / 0.98 | 1.00 / 1.00 | 12.0 | 432 > 430 |
| 5000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.00 | 0.99 / 0.99 > 0.98 / 0.97 | 1.00 / 1.00 > 1.00 / 0.99 | 30.0 > 27.3 | 761 > 857 |
| 5000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.00 | 0.99 / 0.99 > 0.98 / 0.97 | 1.00 / 1.00 > 1.00 / 0.99 | 30.0 > 27.3 | 769 > 866 |

## recency_variants

### New interests (40 old works in three kinds, then 3 recent)

| Grouping | Tastes | New kind found | Old groups kept | Found when the 3 are of old kinds |
| --- | --- | --- | --- | --- |
| G4 fine interests + broad groups | 12 | 0.50 | 0.98 | 0.00 |
| G4R recency weights, new interests | 12 | 1.00 | 0.99 | 0.00 |

### New interests with dated signals (40 old works in three kinds, then 3 newcomers)

| Dates | Grouping | Tastes | New kind found | Badge on it | Old groups kept | Found when the 3 are of old kinds | Badge on another group |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Spread over 3 years | G4 fine interests + broad groups | 12 | 0.58 | 0.58 | 0.99 | 0.00 | 0.00 |
| Spread over 3 years | G4R recency weights, new interests | 12 | 0.92 | 0.92 | 0.99 | 0.00 | 0.00 |
| 6 old works listened to again | G4 fine interests + broad groups | 12 | 0.58 | 0.50 | 0.99 | 0.00 | 0.00 |
| 6 old works listened to again | G4R recency weights, new interests | 12 | 0.92 | 0.83 | 1.00 | 0.08 | 0.00 |
| 30 old works bought on one day | G4 fine interests + broad groups | 12 | 0.58 | 0.58 | 0.99 | 0.08 | 0.00 |
| 30 old works bought on one day | G4R recency weights, new interests | 12 | 0.92 | 0.92 | 0.99 | 0.00 | 0.00 |
| 12 old works undated | G4 fine interests + broad groups | 12 | 0.58 | 0.58 | 0.99 | 0.00 | 0.00 |
| 12 old works undated | G4R recency weights, new interests | 12 | 0.83 | 0.83 | 0.99 | 0.00 | 0.00 |
| Newcomers are wishes | G4 fine interests + broad groups | 12 | 0.58 | 0.58 | 0.99 | 0.00 | 0.00 |
| Newcomers are wishes | G4R recency weights, new interests | 12 | 0.92 | 0.92 | 0.99 | 0.00 | 0.00 |
| Newcomers bought the same day | G4 fine interests + broad groups | 12 | 0.67 | 0.67 | 0.99 | 0.00 | 0.00 |
| Newcomers bought the same day | G4R recency weights, new interests | 12 | 0.83 | 0.83 | 1.00 | 0.00 | 0.00 |
| Newcomers over 6 months, 10 old relistens | G4 fine interests + broad groups | 12 | 0.58 | 0.50 | 0.99 | 0.08 | 0.00 |
| Newcomers over 6 months, 10 old relistens | G4R recency weights, new interests | 12 | 0.92 | 0.83 | 0.98 | 0.08 | 0.00 |

### Large dated tastes (held over 5 years, 30 finished in two kinds, 5 recent wishes in a third)

| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Interests found | Badged |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |

### Groups kept as a taste grows (40 works, then 10 more ten times)

| Grouping | Tastes | Groups kept | Groups at 40 | Works at the end | Groups at the end |
| --- | --- | --- | --- | --- | --- |
| G4 fine interests + broad groups | 4 | 0.99 | 10.2 | 104 | 17.5 |
| G4R recency weights, new interests | 4 | 0.99 | 8.5 | 104 | 15.8 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G4 fine interests + broad groups | 56 | 10 | 1.00 |
| G4R recency weights, new interests | 56 | 10 | 1.00 |

### New interests (40 old works in three kinds, then 3 recent)

| Grouping | Tastes | New kind found | Old groups kept | Found when the 3 are of old kinds |
| --- | --- | --- | --- | --- |
| G4 fine interests + broad groups | 21 | 0.00 > 0.38 | 1.00 > 0.98 | 0.00 |
| G4R recency weights, new interests | 21 | 0.90 > 0.95 | 1.00 > 0.98 | 0.05 |

### New interests with dated signals (40 old works in three kinds, then 3 newcomers)

| Dates | Grouping | Tastes | New kind found | Badge on it | Old groups kept | Found when the 3 are of old kinds | Badge on another group |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Spread over 3 years | G4 fine interests + broad groups | 21 | 0.05 > 0.29 | 0.05 > 0.29 | 1.00 > 0.99 | 0.00 | 0.00 |
| Spread over 3 years | G4R recency weights, new interests | 21 | 0.90 > 0.95 | 0.90 > 0.95 | 1.00 | 0.29 > 0.19 | 0.00 |
| 6 old works listened to again | G4 fine interests + broad groups | 21 | 0.10 > 0.24 | 0.10 > 0.24 | 1.00 > 0.98 | 0.00 | 0.00 |
| 6 old works listened to again | G4R recency weights, new interests | 21 | 0.86 > 0.95 | 0.86 > 0.95 | 1.00 > 0.99 | 0.10 > 0.00 | 0.00 |
| 30 old works bought on one day | G4 fine interests + broad groups | 21 | 0.05 > 0.38 | 0.05 > 0.38 | 1.00 > 0.99 | 0.00 | 0.00 |
| 30 old works bought on one day | G4R recency weights, new interests | 21 | 0.95 > 1.00 | 0.95 > 1.00 | 1.00 > 0.99 | 0.14 > 0.05 | 0.00 |
| 12 old works undated | G4 fine interests + broad groups | 21 | 0.10 > 0.24 | 0.10 > 0.24 | 1.00 > 0.98 | 0.00 | 0.00 |
| 12 old works undated | G4R recency weights, new interests | 21 | 0.90 > 1.00 | 0.90 > 1.00 | 1.00 > 0.99 | 0.10 > 0.00 | 0.00 |
| Newcomers are wishes | G4 fine interests + broad groups | 21 | 0.05 > 0.29 | 0.05 > 0.29 | 1.00 > 0.99 | 0.00 | 0.00 |
| Newcomers are wishes | G4R recency weights, new interests | 21 | 0.90 > 0.95 | 0.90 > 0.95 | 1.00 | 0.29 > 0.19 | 0.00 |
| Newcomers bought the same day | G4 fine interests + broad groups | 21 | 0.05 > 0.33 | 0.05 > 0.33 | 1.00 > 0.99 | 0.00 | 0.00 |
| Newcomers bought the same day | G4R recency weights, new interests | 21 | 0.86 > 1.00 | 0.86 > 1.00 | 1.00 > 0.99 | 0.00 | 0.00 |
| Newcomers over 6 months, 10 old relistens | G4 fine interests + broad groups | 21 | 0.05 > 0.33 | 0.05 > 0.33 | 1.00 > 0.98 | 0.00 | 0.00 |
| Newcomers over 6 months, 10 old relistens | G4R recency weights, new interests | 21 | 0.76 > 0.90 | 0.76 > 0.90 | 1.00 > 0.99 | 0.10 > 0.05 | 0.00 |

### Large dated tastes (held over 5 years, 30 finished in two kinds, 5 recent wishes in a third)

| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Interests found | Badged |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 500 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.95 / 0.92 > 0.93 / 0.90 | 0.99 / 0.99 > 0.98 / 0.98 | 30.0 > 21.7 | 0.0 |
| 500 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.44 | 0.00 | 0.91 / 0.91 > 0.90 / 0.91 | 0.99 / 0.99 > 0.97 / 0.98 | 30.0 > 22.7 | 0.0 |
| 1000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.56 > 0.33 | 0.33 > 0.00 | 0.96 / 0.94 > 0.93 / 0.92 | 0.99 / 0.99 > 0.99 / 0.98 | 29.0 > 23.7 | 0.0 |
| 1000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.44 > 0.56 | 0.33 > 0.00 | 0.96 / 0.95 > 0.93 / 0.93 | 1.00 / 0.99 > 0.99 / 0.98 | 28.0 > 22.7 | 0.0 |
| 2000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.44 > 0.56 | 0.00 > 0.33 | 0.95 / 0.97 > 0.95 / 0.95 | 0.99 / 0.99 | 30.0 > 27.0 | 0.0 |
| 2000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.00 | 0.97 / 0.96 > 0.94 / 0.95 | 0.99 / 0.99 | 30.0 > 25.3 | 0.0 |

### Groups kept as a taste grows (40 works, then 10 more ten times)

| Grouping | Tastes | Groups kept | Groups at 40 | Works at the end | Groups at the end |
| --- | --- | --- | --- | --- | --- |
| G4 fine interests + broad groups | 7 | 0.99 > 0.98 | 9.3 > 6.0 | 140 | 20.6 > 12.9 |
| G4R recency weights, new interests | 7 | 0.99 | 9.3 > 5.4 | 140 | 26.0 > 10.6 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G4 fine interests + broad groups | 105 | 10 | 1.00 |
| G4R recency weights, new interests | 105 | 10 | 1.00 |

### New interests (40 old works in three kinds, then 3 recent)

| Grouping | Tastes | New kind found | Old groups kept | Found when the 3 are of old kinds |
| --- | --- | --- | --- | --- |
| G4 fine interests + broad groups | 60 | 0.35 > 0.37 | 0.99 > 1.00 | 0.03 > 0.02 |
| G4R recency weights, new interests | 60 | 0.98 > 0.95 | 0.98 > 1.00 | 0.05 > 0.02 |

### New interests with dated signals (40 old works in three kinds, then 3 newcomers)

| Dates | Grouping | Tastes | New kind found | Badge on it | Old groups kept | Found when the 3 are of old kinds | Badge on another group |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Spread over 3 years | G4 fine interests + broad groups | 60 | 0.52 > 0.50 | 0.52 > 0.47 | 0.99 | 0.02 | 0.01 |
| Spread over 3 years | G4R recency weights, new interests | 60 | 1.00 > 0.95 | 1.00 > 0.95 | 0.99 > 1.00 | 0.07 > 0.03 | 0.00 |
| 6 old works listened to again | G4 fine interests + broad groups | 60 | 0.53 > 0.52 | 0.52 > 0.48 | 0.98 > 0.99 | 0.00 | 0.01 > 0.02 |
| 6 old works listened to again | G4R recency weights, new interests | 60 | 0.98 > 0.97 | 0.98 > 0.97 | 1.00 > 0.99 | 0.00 > 0.03 | 0.00 |
| 30 old works bought on one day | G4 fine interests + broad groups | 60 | 0.52 | 0.52 > 0.45 | 0.98 > 0.99 | 0.00 > 0.03 | 0.00 |
| 30 old works bought on one day | G4R recency weights, new interests | 60 | 0.97 > 0.95 | 0.97 > 0.93 | 0.98 > 0.99 | 0.02 > 0.03 | 0.00 |
| 12 old works undated | G4 fine interests + broad groups | 60 | 0.53 > 0.52 | 0.52 > 0.47 | 0.98 > 0.99 | 0.00 | 0.01 > 0.02 |
| 12 old works undated | G4R recency weights, new interests | 60 | 0.98 > 0.97 | 0.98 > 0.95 | 0.99 | 0.00 > 0.02 | 0.00 |
| Newcomers are wishes | G4 fine interests + broad groups | 60 | 0.52 > 0.50 | 0.52 > 0.47 | 0.99 | 0.00 > 0.02 | 0.00 > 0.01 |
| Newcomers are wishes | G4R recency weights, new interests | 60 | 1.00 > 0.95 | 1.00 > 0.95 | 0.99 > 1.00 | 0.07 > 0.03 | 0.00 |
| Newcomers bought the same day | G4 fine interests + broad groups | 60 | 0.50 > 0.53 | 0.48 > 0.47 | 0.98 > 0.99 | 0.00 | 0.02 > 0.01 |
| Newcomers bought the same day | G4R recency weights, new interests | 60 | 0.98 > 0.97 | 0.98 > 0.95 | 0.99 > 1.00 | 0.00 | 0.00 |
| Newcomers over 6 months, 10 old relistens | G4 fine interests + broad groups | 60 | 0.52 > 0.50 | 0.52 > 0.43 | 0.99 | 0.00 > 0.03 | 0.01 > 0.02 |
| Newcomers over 6 months, 10 old relistens | G4R recency weights, new interests | 60 | 0.95 > 0.92 | 0.95 > 0.88 | 0.99 > 0.98 | 0.00 > 0.02 | 0.00 |

### Large dated tastes (held over 5 years, 30 finished in two kinds, 5 recent wishes in a third)

| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Similar: own / other | Any fit: own / other | Interests found | Badged |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 500 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.44 > 0.33 | 0.00 | 0.97 / 0.97 > 0.97 / 0.95 | 1.00 / 1.00 > 0.99 / 0.99 | 30.0 > 28.3 | 0.0 |
| 500 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.96 / 0.96 > 0.97 / 0.95 | 1.00 / 1.00 > 0.99 / 0.99 | 29.0 > 27.0 | 0.0 |
| 1000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.99 / 0.98 > 0.97 / 0.96 | 1.00 / 1.00 > 0.99 / 0.99 | 29.3 > 30.0 | 0.0 |
| 1000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.98 / 0.98 > 0.97 / 0.96 | 1.00 / 1.00 > 0.99 / 0.99 | 30.0 > 29.3 | 0.0 |
| 2000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.99 / 0.98 > 0.98 / 0.97 | 1.00 / 1.00 > 0.99 / 0.99 | 30.0 | 0.0 |
| 2000 | G4R recency weights, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 > 0.33 | 0.98 / 0.98 > 0.98 / 0.97 | 1.00 / 1.00 > 0.99 / 0.99 | 30.0 > 29.7 | 0.0 |
| 5000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 0.99 / 0.99 > 0.99 / 0.98 | 1.00 / 1.00 | 30.0 > 28.3 | 0.0 |
| 5000 | G4R recency weights, new interests | 3 | 1.000 > 0.693 | 1.000 > 0.700 | 0.33 | 0.00 | 0.99 / 0.99 > 0.99 / 0.98 | 1.00 / 1.00 | 30.0 > 29.3 | 0.0 |

### Groups kept as a taste grows (40 works, then 10 more ten times)

| Grouping | Tastes | Groups kept | Groups at 40 | Works at the end | Groups at the end |
| --- | --- | --- | --- | --- | --- |
| G4 fine interests + broad groups | 20 | 0.99 | 6.5 > 6.3 | 140 | 12.3 > 10.1 |
| G4R recency weights, new interests | 20 | 0.99 | 7.0 > 6.4 | 140 | 12.6 > 11.4 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G4 fine interests + broad groups | 303 | 10 | 1.00 |
| G4R recency weights, new interests | 303 | 10 | 1.00 |

## row_orders

### Broad kinds

| Works | Order | Own kinds | Largest first | Mix | Kinds shown | Small kinds shown | Interests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | fit and pull | 1.000 | 0.657 > 0.700 | 0.375 > 0.430 | 0.32 > 0.35 | 0.07 > 0.03 | 11.3 > 9.6 |
| 40 | one interest at most half | 1.000 | 0.650 > 0.665 | 0.590 > 0.547 | 0.51 > 0.47 | 0.17 > 0.07 | 11.3 > 9.6 |
| 40 | score times 0.85 to 1 by share | 1.000 | 0.691 > 0.765 | 0.343 > 0.330 | 0.25 > 0.19 | 0.03 > 0.00 | 11.3 > 9.6 |
| 40 | score times the share | 1.000 | 0.696 > 0.765 | 0.317 > 0.330 | 0.21 > 0.19 | 0.00 | 11.3 > 9.6 |
| 40 | shared by weight, from 85% of the fit | 1.000 | 0.637 > 0.667 | 0.707 > 0.833 | 0.63 > 0.70 | 0.40 > 0.33 | 11.3 > 9.6 |
| 40 | shared by weight, from 75% of the fit | 1.000 | 0.645 > 0.650 | 0.795 > 0.893 | 0.72 > 0.85 | 0.53 > 0.87 | 11.3 > 9.6 |
| 40 | shared by weight, from 65% of the fit | 1.000 | 0.635 > 0.644 | 0.842 > 0.938 | 0.83 > 0.95 | 0.87 > 1.00 | 11.3 > 9.6 |
| 40 | shared by weight, from 75% after the pull | 1.000 | 0.645 > 0.650 | 0.795 > 0.893 | 0.72 > 0.85 | 0.53 > 0.87 | 11.3 > 9.6 |
| 40 | shared by root weight, from 75% | 1.000 | 0.633 > 0.618 | 0.795 > 0.862 | 0.73 > 0.85 | 0.53 > 0.87 | 11.3 > 9.6 |
| 120 | fit and pull | 1.000 | 0.609 > 0.564 | 0.388 > 0.398 | 0.36 > 0.40 | 0.33 > 0.30 | 22.1 > 18.7 |
| 120 | one interest at most half | 1.000 | 0.607 > 0.574 | 0.504 > 0.510 | 0.49 > 0.51 | 0.47 > 0.43 | 22.1 > 18.7 |
| 120 | score times 0.85 to 1 by share | 1.000 | 0.622 > 0.645 | 0.262 > 0.260 | 0.18 > 0.17 | 0.00 | 22.1 > 18.7 |
| 120 | score times the share | 1.000 | 0.622 > 0.645 | 0.262 > 0.260 | 0.18 > 0.17 | 0.00 | 22.1 > 18.7 |
| 120 | shared by weight, from 85% of the fit | 1.000 | 0.601 > 0.615 | 0.874 > 0.921 | 0.95 > 0.98 | 1.00 | 22.1 > 18.7 |
| 120 | shared by weight, from 75% of the fit | 1.000 | 0.607 > 0.622 | 0.907 > 0.936 | 0.98 | 1.00 | 22.1 > 18.7 |
| 120 | shared by weight, from 65% of the fit | 0.998 > 1.000 | 0.616 > 0.628 | 0.924 > 0.950 | 0.97 > 0.99 | 1.00 | 22.1 > 18.7 |
| 120 | shared by weight, from 75% after the pull | 1.000 | 0.607 > 0.622 | 0.907 > 0.936 | 0.98 | 1.00 | 22.1 > 18.7 |
| 120 | shared by root weight, from 75% | 1.000 | 0.601 > 0.612 | 0.899 > 0.897 | 0.98 > 0.99 | 1.00 | 22.1 > 18.7 |
| 300 | fit and pull | 1.000 | 0.544 > 0.561 | 0.416 > 0.463 | 0.48 > 0.49 | 0.57 > 0.63 | 24.4 > 21.7 |
| 300 | one interest at most half | 1.000 | 0.535 > 0.556 | 0.491 > 0.538 | 0.56 > 0.58 | 0.70 > 0.73 | 24.4 > 21.7 |
| 300 | score times 0.85 to 1 by share | 1.000 | 0.700 > 0.796 | 0.282 > 0.318 | 0.17 | 0.00 | 24.4 > 21.7 |
| 300 | score times the share | 1.000 | 0.700 > 0.796 | 0.282 > 0.318 | 0.17 | 0.00 | 24.4 > 21.7 |
| 300 | shared by weight, from 85% of the fit | 0.998 > 1.000 | 0.627 > 0.646 | 0.923 > 0.955 | 0.98 > 0.97 | 1.00 | 24.4 > 21.7 |
| 300 | shared by weight, from 75% of the fit | 0.998 > 1.000 | 0.633 > 0.646 | 0.934 > 0.955 | 0.98 > 0.97 | 1.00 | 24.4 > 21.7 |
| 300 | shared by weight, from 65% of the fit | 0.998 > 1.000 | 0.633 > 0.646 | 0.936 > 0.955 | 0.98 > 0.97 | 1.00 | 24.4 > 21.7 |
| 300 | shared by weight, from 75% after the pull | 0.998 > 1.000 | 0.633 > 0.646 | 0.934 > 0.955 | 0.98 > 0.97 | 1.00 | 24.4 > 21.7 |
| 300 | shared by root weight, from 75% | 0.998 > 1.000 | 0.619 > 0.636 | 0.873 > 0.876 | 0.99 > 1.00 | 1.00 | 24.4 > 21.7 |

### Broad kinds, small kinds wished for

| Works | Order | Own kinds | Largest first | Mix | Kinds shown | Small kinds shown | Interests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | fit and pull | 1.000 | 0.625 > 0.661 | 0.344 > 0.408 | 0.36 > 0.45 | 0.43 > 0.47 | 11.3 > 9.6 |
| 40 | one interest at most half | 1.000 | 0.610 > 0.631 | 0.518 > 0.511 | 0.58 > 0.57 | 0.73 > 0.67 | 11.3 > 9.6 |
| 40 | score times 0.85 to 1 by share | 1.000 | 0.638 > 0.720 | 0.310 > 0.307 | 0.29 > 0.27 | 0.33 > 0.20 | 11.3 > 9.6 |
| 40 | score times the share | 1.000 | 0.645 > 0.744 | 0.281 > 0.296 | 0.26 > 0.23 | 0.30 > 0.07 | 11.3 > 9.6 |
| 40 | shared by weight, from 85% of the fit | 1.000 | 0.637 > 0.665 | 0.636 > 0.739 | 0.63 > 0.71 | 0.80 > 0.93 | 11.3 > 9.6 |
| 40 | shared by weight, from 75% of the fit | 1.000 | 0.636 > 0.639 | 0.717 > 0.820 | 0.72 > 0.85 | 0.90 > 1.00 | 11.3 > 9.6 |
| 40 | shared by weight, from 65% of the fit | 1.000 | 0.624 > 0.617 | 0.781 > 0.893 | 0.84 > 0.96 | 0.97 > 1.00 | 11.3 > 9.6 |
| 40 | shared by weight, from 75% after the pull | 1.000 | 0.605 > 0.603 | 0.782 > 0.887 | 0.86 > 0.98 | 0.97 > 1.00 | 11.3 > 9.6 |
| 40 | shared by root weight, from 75% | 1.000 | 0.637 > 0.624 | 0.725 > 0.815 | 0.72 > 0.85 | 0.90 > 1.00 | 11.3 > 9.6 |
| 120 | fit and pull | 1.000 | 0.386 > 0.391 | 0.186 > 0.194 | 0.26 | 0.73 > 0.70 | 22.1 > 18.8 |
| 120 | one interest at most half | 1.000 | 0.394 > 0.387 | 0.273 > 0.258 | 0.36 > 0.34 | 0.83 > 0.90 | 22.1 > 18.8 |
| 120 | score times 0.85 to 1 by share | 1.000 | 0.403 > 0.415 | 0.184 > 0.172 | 0.25 > 0.22 | 0.60 > 0.37 | 22.1 > 18.8 |
| 120 | score times the share | 1.000 | 0.464 > 0.460 | 0.180 > 0.163 | 0.20 > 0.18 | 0.13 | 22.1 > 18.8 |
| 120 | shared by weight, from 85% of the fit | 1.000 | 0.575 > 0.582 | 0.855 > 0.903 | 0.96 > 0.99 | 1.00 | 22.1 > 18.8 |
| 120 | shared by weight, from 75% of the fit | 1.000 | 0.578 > 0.585 | 0.885 > 0.912 | 0.98 > 0.99 | 1.00 | 22.1 > 18.8 |
| 120 | shared by weight, from 65% of the fit | 1.000 | 0.583 > 0.589 | 0.893 > 0.920 | 0.98 > 1.00 | 1.00 | 22.1 > 18.8 |
| 120 | shared by weight, from 75% after the pull | 1.000 | 0.562 > 0.571 | 0.840 > 0.882 | 0.97 > 0.99 | 1.00 | 22.1 > 18.8 |
| 120 | shared by root weight, from 75% | 1.000 | 0.597 > 0.608 | 0.904 > 0.907 | 0.98 > 0.99 | 1.00 | 22.1 > 18.8 |
| 300 | fit and pull | 1.000 | 0.405 > 0.374 | 0.164 > 0.178 | 0.21 > 0.25 | 0.47 > 0.73 | 24.3 > 21.6 |
| 300 | one interest at most half | 1.000 | 0.381 > 0.373 | 0.253 > 0.232 | 0.34 > 0.32 | 1.00 > 0.93 | 24.3 > 21.6 |
| 300 | score times 0.85 to 1 by share | 1.000 | 0.430 > 0.434 | 0.159 > 0.148 | 0.19 > 0.17 | 0.20 > 0.13 | 24.3 > 21.6 |
| 300 | score times the share | 1.000 | 0.547 > 0.607 | 0.182 > 0.206 | 0.17 | 0.03 | 24.3 > 21.6 |
| 300 | shared by weight, from 85% of the fit | 0.998 > 1.000 | 0.599 > 0.611 | 0.908 > 0.941 | 0.99 > 1.00 | 1.00 | 24.3 > 21.6 |
| 300 | shared by weight, from 75% of the fit | 0.998 > 1.000 | 0.600 > 0.611 | 0.910 > 0.941 | 0.99 > 1.00 | 1.00 | 24.3 > 21.6 |
| 300 | shared by weight, from 65% of the fit | 0.998 > 1.000 | 0.600 > 0.610 | 0.911 > 0.940 | 0.99 > 1.00 | 1.00 | 24.3 > 21.6 |
| 300 | shared by weight, from 75% after the pull | 0.998 > 1.000 | 0.596 > 0.611 | 0.903 > 0.940 | 0.99 > 1.00 | 1.00 | 24.3 > 21.6 |
| 300 | shared by root weight, from 75% | 0.998 > 1.000 | 0.623 > 0.646 | 0.866 > 0.888 | 0.99 > 1.00 | 1.00 | 24.3 > 21.6 |

### Sub-genres

| Works | Order | Own kinds | Largest first | Mix | Kinds shown | Small kinds shown | Interests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | fit and pull | 1.000 | 0.732 > 0.768 | 0.597 > 0.585 | 0.46 > 0.44 | 0.00 > 0.03 | 7.7 > 6.8 |
| 40 | one interest at most half | 1.000 | 0.716 > 0.752 | 0.690 > 0.702 | 0.53 > 0.51 | 0.00 > 0.03 | 7.7 > 6.8 |
| 40 | score times 0.85 to 1 by share | 1.000 | 0.705 > 0.700 | 0.330 > 0.313 | 0.20 | 0.00 | 7.7 > 6.8 |
| 40 | score times the share | 1.000 | 0.705 > 0.703 | 0.330 > 0.308 | 0.20 > 0.19 | 0.00 | 7.7 > 6.8 |
| 40 | shared by weight, from 85% of the fit | 1.000 | 0.674 > 0.672 | 0.872 > 0.912 | 0.69 > 0.78 | 0.20 > 0.60 | 7.7 > 6.8 |
| 40 | shared by weight, from 75% of the fit | 1.000 | 0.664 > 0.666 | 0.908 > 0.937 | 0.80 > 0.84 | 0.67 > 0.87 | 7.7 > 6.8 |
| 40 | shared by weight, from 65% of the fit | 1.000 | 0.661 > 0.666 | 0.938 > 0.942 | 0.87 > 0.86 | 0.87 > 0.90 | 7.7 > 6.8 |
| 40 | shared by weight, from 75% after the pull | 1.000 | 0.664 > 0.666 | 0.908 > 0.937 | 0.80 > 0.84 | 0.67 > 0.87 | 7.7 > 6.8 |
| 40 | shared by root weight, from 75% | 0.998 > 1.000 | 0.639 > 0.633 | 0.882 > 0.877 | 0.81 > 0.84 | 0.67 > 0.87 | 7.7 > 6.8 |
| 120 | fit and pull | 1.000 | 0.724 > 0.780 | 0.607 > 0.596 | 0.58 > 0.54 | 0.43 | 16.5 > 14.6 |
| 120 | one interest at most half | 1.000 | 0.720 > 0.758 | 0.622 > 0.643 | 0.59 > 0.58 | 0.47 | 16.5 > 14.6 |
| 120 | score times 0.85 to 1 by share | 1.000 | 0.789 > 0.814 | 0.342 > 0.343 | 0.18 | 0.00 | 16.5 > 14.6 |
| 120 | score times the share | 1.000 | 0.789 > 0.814 | 0.342 > 0.343 | 0.18 | 0.00 | 16.5 > 14.6 |
| 120 | shared by weight, from 85% of the fit | 1.000 | 0.645 > 0.657 | 0.941 > 0.964 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by weight, from 75% of the fit | 1.000 | 0.647 > 0.658 | 0.947 > 0.969 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by weight, from 65% of the fit | 1.000 | 0.648 > 0.659 | 0.951 > 0.971 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by weight, from 75% after the pull | 1.000 | 0.647 > 0.658 | 0.947 > 0.969 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by root weight, from 75% | 1.000 | 0.627 > 0.633 | 0.902 > 0.891 | 1.00 | 1.00 | 16.5 > 14.6 |
| 300 | fit and pull | 1.000 | 0.637 > 0.689 | 0.597 > 0.639 | 0.62 | 0.63 > 0.60 | 21.1 > 19.7 |
| 300 | one interest at most half | 1.000 | 0.637 > 0.691 | 0.615 > 0.663 | 0.63 > 0.64 | 0.63 | 21.1 > 19.7 |
| 300 | score times 0.85 to 1 by share | 1.000 | 0.802 > 0.818 | 0.335 > 0.338 | 0.19 > 0.17 | 0.00 | 21.1 > 19.7 |
| 300 | score times the share | 1.000 | 0.802 > 0.818 | 0.333 > 0.338 | 0.19 > 0.17 | 0.00 | 21.1 > 19.7 |
| 300 | shared by weight, from 85% of the fit | 1.000 | 0.642 > 0.647 | 0.915 > 0.937 | 0.94 > 0.95 | 0.97 | 21.1 > 19.7 |
| 300 | shared by weight, from 75% of the fit | 1.000 | 0.642 > 0.647 | 0.915 > 0.937 | 0.94 > 0.95 | 0.97 | 21.1 > 19.7 |
| 300 | shared by weight, from 65% of the fit | 1.000 | 0.642 > 0.647 | 0.915 > 0.937 | 0.94 > 0.95 | 0.97 | 21.1 > 19.7 |
| 300 | shared by weight, from 75% after the pull | 1.000 | 0.642 > 0.647 | 0.915 > 0.937 | 0.94 > 0.95 | 0.97 | 21.1 > 19.7 |
| 300 | shared by root weight, from 75% | 0.998 > 1.000 | 0.630 > 0.635 | 0.850 > 0.888 | 0.97 > 0.98 | 0.97 | 21.1 > 19.7 |

### Sub-genres, small kinds wished for

| Works | Order | Own kinds | Largest first | Mix | Kinds shown | Small kinds shown | Interests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | fit and pull | 0.998 | 0.547 > 0.418 | 0.394 > 0.272 | 0.43 > 0.38 | 0.47 > 0.77 | 7.7 > 6.8 |
| 40 | one interest at most half | 0.998 > 1.000 | 0.575 > 0.455 | 0.530 > 0.424 | 0.56 > 0.54 | 0.57 > 0.77 | 7.7 > 6.8 |
| 40 | score times 0.85 to 1 by share | 0.998 | 0.514 > 0.416 | 0.267 > 0.237 | 0.29 > 0.32 | 0.33 > 0.73 | 7.7 > 6.8 |
| 40 | score times the share | 0.997 > 0.998 | 0.545 > 0.468 | 0.268 > 0.207 | 0.27 > 0.24 | 0.30 > 0.40 | 7.7 > 6.8 |
| 40 | shared by weight, from 85% of the fit | 0.998 > 1.000 | 0.647 > 0.625 | 0.773 > 0.823 | 0.74 > 0.85 | 0.97 | 7.7 > 6.8 |
| 40 | shared by weight, from 75% of the fit | 0.998 > 1.000 | 0.634 > 0.611 | 0.827 > 0.867 | 0.84 > 0.92 | 1.00 > 0.97 | 7.7 > 6.8 |
| 40 | shared by weight, from 65% of the fit | 0.998 > 1.000 | 0.618 > 0.610 | 0.882 > 0.877 | 0.92 > 0.93 | 1.00 > 0.97 | 7.7 > 6.8 |
| 40 | shared by weight, from 75% after the pull | 0.997 > 1.000 | 0.603 > 0.606 | 0.880 > 0.872 | 0.93 | 1.00 > 0.97 | 7.7 > 6.8 |
| 40 | shared by root weight, from 75% | 0.997 > 1.000 | 0.631 > 0.612 | 0.824 > 0.868 | 0.84 > 0.91 | 1.00 > 0.97 | 7.7 > 6.8 |
| 120 | fit and pull | 1.000 | 0.401 > 0.391 | 0.209 > 0.214 | 0.28 > 0.29 | 0.73 > 0.80 | 16.5 > 14.6 |
| 120 | one interest at most half | 1.000 | 0.384 > 0.380 | 0.258 > 0.250 | 0.35 > 0.33 | 1.00 | 16.5 > 14.6 |
| 120 | score times 0.85 to 1 by share | 1.000 | 0.431 > 0.427 | 0.155 | 0.18 | 0.13 | 16.5 > 14.6 |
| 120 | score times the share | 1.000 | 0.471 > 0.571 | 0.157 > 0.190 | 0.17 | 0.03 | 16.5 > 14.6 |
| 120 | shared by weight, from 85% of the fit | 1.000 | 0.603 > 0.620 | 0.935 > 0.940 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by weight, from 75% of the fit | 1.000 | 0.606 > 0.619 | 0.941 > 0.943 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by weight, from 65% of the fit | 1.000 | 0.606 > 0.619 | 0.942 > 0.943 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by weight, from 75% after the pull | 1.000 | 0.596 > 0.613 | 0.919 > 0.936 | 1.00 | 1.00 | 16.5 > 14.6 |
| 120 | shared by root weight, from 75% | 1.000 | 0.613 > 0.627 | 0.905 > 0.900 | 1.00 | 1.00 | 16.5 > 14.6 |
| 300 | fit and pull | 1.000 | 0.387 > 0.391 | 0.228 > 0.216 | 0.31 > 0.29 | 0.77 | 21.1 > 19.6 |
| 300 | one interest at most half | 1.000 | 0.390 > 0.393 | 0.254 > 0.235 | 0.34 > 0.31 | 0.90 > 0.83 | 21.1 > 19.6 |
| 300 | score times 0.85 to 1 by share | 1.000 | 0.412 > 0.399 | 0.152 > 0.141 | 0.19 > 0.18 | 0.27 > 0.33 | 21.1 > 19.6 |
| 300 | score times the share | 1.000 | 0.602 > 0.559 | 0.227 > 0.196 | 0.20 > 0.18 | 0.27 > 0.20 | 21.1 > 19.6 |
| 300 | shared by weight, from 85% of the fit | 1.000 | 0.613 > 0.615 | 0.908 > 0.919 | 0.98 | 0.97 | 21.1 > 19.6 |
| 300 | shared by weight, from 75% of the fit | 1.000 | 0.613 > 0.615 | 0.910 > 0.919 | 0.98 | 0.97 | 21.1 > 19.6 |
| 300 | shared by weight, from 65% of the fit | 1.000 | 0.612 > 0.615 | 0.910 > 0.919 | 0.98 | 0.97 | 21.1 > 19.6 |
| 300 | shared by weight, from 75% after the pull | 1.000 | 0.613 > 0.615 | 0.910 > 0.919 | 0.98 | 0.97 | 21.1 > 19.6 |
| 300 | shared by root weight, from 75% | 1.000 | 0.642 > 0.637 | 0.868 > 0.889 | 0.97 | 0.97 | 21.1 > 19.6 |
