## Grouping variants

### Run 7 fixture, today's cases

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 today | 12 | 0.976 | 0.975 | 0.88 | 0.75 | 3.8 | 3.8 |
| library books and wishes (10 light + 3 heavy) | G0 today | 12 | 0.971 | 0.958 | 0.75 | 1.00 | 3.8 | 3.8 |
| no leaning (1 work of each kind) | G0 today | 3 | 0.799 | 0.767 | 0.92 | n/a | 1.7 | 1.7 |
| one interest (8 works) | G0 today | 12 | 0.983 | 0.975 | 1.00 | n/a | 2.5 | 2.5 |
| three interests (5 + 5 + 5) | G0 today | 8 | 1.000 | 1.000 | 0.79 | n/a | 3.6 | 3.6 |
| tiny (2 works) | G0 today | 12 | 0.928 | 0.908 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G0 today | 12 | 0.987 | 0.983 | 0.88 | n/a | 2.2 | 2.2 |
| all | G0 today | 71 | 0.965 | 0.956 | 0.89 | 0.88 | 2.7 | 2.7 |
| large and small (10 + 2) | G1 coverage start, k-means over all | 12 | 0.977 | 0.967 | 0.88 | 0.75 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G1 coverage start, k-means over all | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G1 coverage start, k-means over all | 3 | 0.799 | 0.767 | 0.92 | n/a | 1.7 | 1.7 |
| one interest (8 works) | G1 coverage start, k-means over all | 12 | 0.958 | 0.942 | 1.00 | n/a | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G1 coverage start, k-means over all | 8 | 1.000 | 1.000 | 0.79 | n/a | 4.0 | 4.0 |
| tiny (2 works) | G1 coverage start, k-means over all | 12 | 0.928 | 0.908 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G1 coverage start, k-means over all | 12 | 0.987 | 0.983 | 0.92 | n/a | 2.5 | 2.5 |
| all | G1 coverage start, k-means over all | 71 | 0.962 | 0.951 | 0.90 | 0.88 | 3.1 | 3.1 |
| large and small (10 + 2) | G2 k-means++ over all | 12 | 0.983 | 0.975 | 0.88 | 0.75 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G2 k-means++ over all | 12 | 0.983 | 0.975 | 0.75 | 1.00 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G2 k-means++ over all | 3 | 0.794 | 0.733 | 0.83 | n/a | 1.0 | 1.0 |
| one interest (8 works) | G2 k-means++ over all | 12 | 0.964 | 0.950 | 1.00 | n/a | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G2 k-means++ over all | 8 | 1.000 | 1.000 | 0.79 | n/a | 3.9 | 3.9 |
| tiny (2 works) | G2 k-means++ over all | 12 | 0.928 | 0.908 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G2 k-means++ over all | 12 | 0.987 | 0.983 | 0.92 | n/a | 2.5 | 2.5 |
| all | G2 k-means++ over all | 71 | 0.965 | 0.954 | 0.89 | 0.88 | 3.1 | 3.1 |
| large and small (10 + 2) | G3 warm start | 12 | 0.977 | 0.967 | 0.88 | 0.75 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G3 warm start | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G3 warm start | 3 | 0.799 | 0.767 | 0.92 | n/a | 1.7 | 1.7 |
| one interest (8 works) | G3 warm start | 12 | 0.958 | 0.942 | 1.00 | n/a | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G3 warm start | 8 | 1.000 | 1.000 | 0.79 | n/a | 4.0 | 4.0 |
| tiny (2 works) | G3 warm start | 12 | 0.928 | 0.908 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G3 warm start | 12 | 0.987 | 0.983 | 0.92 | n/a | 2.5 | 2.5 |
| all | G3 warm start | 71 | 0.962 | 0.951 | 0.90 | 0.88 | 3.1 | 3.1 |
| large and small (10 + 2) | G4 fine interests + broad groups | 12 | 0.977 | 0.967 | 0.88 | 0.75 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 0.799 | 0.767 | 0.92 | n/a | 1.7 | 1.7 |
| one interest (8 works) | G4 fine interests + broad groups | 12 | 0.958 | 0.942 | 1.00 | n/a | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 8 | 1.000 | 1.000 | 0.83 | n/a | 4.1 | 4.1 |
| tiny (2 works) | G4 fine interests + broad groups | 12 | 0.928 | 0.908 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 12 | 0.987 | 0.983 | 0.92 | n/a | 2.5 | 2.5 |
| all | G4 fine interests + broad groups | 71 | 0.962 | 0.951 | 0.90 | 0.88 | 3.1 | 3.1 |
| large and small (10 + 2) | G4E dated, new interests | 12 | 0.977 | 0.967 | 0.88 | 0.75 | 4.2 | 4.2 |
| library books and wishes (10 light + 3 heavy) | G4E dated, new interests | 12 | 0.977 | 0.967 | 0.75 | 1.00 | 4.5 | 4.5 |
| no leaning (1 work of each kind) | G4E dated, new interests | 3 | 0.799 | 0.767 | 0.92 | n/a | 1.7 | 1.7 |
| one interest (8 works) | G4E dated, new interests | 12 | 0.958 | 0.942 | 1.00 | n/a | 2.9 | 2.9 |
| three interests (5 + 5 + 5) | G4E dated, new interests | 8 | 1.000 | 1.000 | 0.83 | n/a | 4.1 | 4.1 |
| tiny (2 works) | G4E dated, new interests | 12 | 0.928 | 0.908 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G4E dated, new interests | 12 | 0.987 | 0.983 | 0.92 | n/a | 2.5 | 2.5 |
| all | G4E dated, new interests | 71 | 0.962 | 0.951 | 0.90 | 0.88 | 3.1 | 3.1 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G0 today | 56 | 10 | 0.81 |
| G1 coverage start, k-means over all | 56 | 10 | 0.80 |
| G2 k-means++ over all | 56 | 10 | 0.65 |
| G3 warm start | 56 | 10 | 1.00 |
| G4 fine interests + broad groups | 56 | 10 | 1.00 |
| G4E dated, new interests | 56 | 10 | 1.00 |

### Open Library, today's cases (format 3)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 today | 21 | 1.000 | 1.000 | 0.60 | 0.33 | 3.3 | 3.3 |
| library books and wishes (10 light + 3 heavy) | G0 today | 21 | 1.000 | 1.000 | 0.67 | 0.81 | 2.5 | 2.5 |
| no leaning (1 work of each kind) | G0 today | 3 | 1.000 | 1.000 | 0.43 | n/a | 2.0 | 2.0 |
| one interest (8 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 2.7 | 2.7 |
| three interests (5 + 5 + 5) | G0 today | 21 | 1.000 | 1.000 | 0.73 | n/a | 3.0 | 3.0 |
| tiny (2 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G0 today | 21 | 1.000 | 1.000 | 0.76 | n/a | 2.0 | 2.0 |
| all | G0 today | 129 | 1.000 | 1.000 | 0.78 | 0.57 | 2.4 | 2.4 |
| large and small (10 + 2) | G1 coverage start, k-means over all | 21 | 0.997 | 0.995 | 0.81 | 0.71 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G1 coverage start, k-means over all | 21 | 1.000 | 1.000 | 0.64 | 1.00 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.29 | n/a | 2.3 | 2.3 |
| one interest (8 works) | G1 coverage start, k-means over all | 21 | 1.000 | 1.000 | 1.00 | n/a | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G1 coverage start, k-means over all | 21 | 1.000 | 1.000 | 0.59 | n/a | 4.0 | 4.0 |
| tiny (2 works) | G1 coverage start, k-means over all | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G1 coverage start, k-means over all | 21 | 1.000 | 1.000 | 0.69 | n/a | 2.9 | 2.9 |
| all | G1 coverage start, k-means over all | 129 | 0.999 | 0.999 | 0.78 | 0.86 | 3.3 | 3.3 |
| large and small (10 + 2) | G2 k-means++ over all | 21 | 0.997 | 0.995 | 0.81 | 0.81 | 4.6 | 4.6 |
| library books and wishes (10 light + 3 heavy) | G2 k-means++ over all | 21 | 0.995 | 0.995 | 0.71 | 1.00 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.48 | n/a | 2.7 | 2.7 |
| one interest (8 works) | G2 k-means++ over all | 21 | 0.990 | 0.986 | 1.00 | n/a | 3.2 | 3.2 |
| three interests (5 + 5 + 5) | G2 k-means++ over all | 21 | 1.000 | 1.000 | 0.60 | n/a | 4.2 | 4.2 |
| tiny (2 works) | G2 k-means++ over all | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G2 k-means++ over all | 21 | 0.986 | 0.981 | 0.79 | n/a | 3.3 | 3.3 |
| all | G2 k-means++ over all | 129 | 0.995 | 0.993 | 0.81 | 0.90 | 3.4 | 3.4 |
| large and small (10 + 2) | G3 warm start | 21 | 0.997 | 0.995 | 0.81 | 0.71 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G3 warm start | 21 | 1.000 | 1.000 | 0.64 | 1.00 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G3 warm start | 3 | 1.000 | 1.000 | 0.29 | n/a | 2.3 | 2.3 |
| one interest (8 works) | G3 warm start | 21 | 1.000 | 1.000 | 1.00 | n/a | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G3 warm start | 21 | 1.000 | 1.000 | 0.59 | n/a | 4.0 | 4.0 |
| tiny (2 works) | G3 warm start | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G3 warm start | 21 | 1.000 | 1.000 | 0.69 | n/a | 2.9 | 2.9 |
| all | G3 warm start | 129 | 0.999 | 0.999 | 0.78 | 0.86 | 3.3 | 3.3 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 0.997 | 0.995 | 0.81 | 0.71 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.64 | 1.00 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.29 | n/a | 2.3 | 2.3 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 1.00 | n/a | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.59 | n/a | 4.2 | 4.2 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.69 | n/a | 2.9 | 2.9 |
| all | G4 fine interests + broad groups | 129 | 0.999 | 0.999 | 0.78 | 0.86 | 3.3 | 3.3 |
| large and small (10 + 2) | G4E dated, new interests | 21 | 0.997 | 0.995 | 0.81 | 0.71 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G4E dated, new interests | 21 | 1.000 | 1.000 | 0.64 | 1.00 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G4E dated, new interests | 3 | 1.000 | 1.000 | 0.29 | n/a | 2.3 | 2.3 |
| one interest (8 works) | G4E dated, new interests | 21 | 1.000 | 1.000 | 1.00 | n/a | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4E dated, new interests | 21 | 1.000 | 1.000 | 0.59 | n/a | 4.2 | 4.2 |
| tiny (2 works) | G4E dated, new interests | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G4E dated, new interests | 21 | 1.000 | 1.000 | 0.69 | n/a | 2.9 | 2.9 |
| all | G4E dated, new interests | 129 | 0.999 | 0.999 | 0.78 | 0.86 | 3.3 | 3.3 |

### Same groups with vectors moved about 0.01 in cosine

| Grouping | Cases | Trials | Same groups |
| --- | --- | --- | --- |
| G0 today | 105 | 10 | 0.80 |
| G1 coverage start, k-means over all | 105 | 10 | 0.65 |
| G2 k-means++ over all | 105 | 10 | 0.58 |
| G3 warm start | 105 | 10 | 1.00 |
| G4 fine interests + broad groups | 105 | 10 | 1.00 |
| G4E dated, new interests | 105 | 10 | 1.00 |

### Groups kept as a taste grows (40 works, then 10 more ten times)

| Grouping | Tastes | Groups kept | Groups at 40 | Groups at 140 |
| --- | --- | --- | --- | --- |
| G0 today | 7 | 1.00 | 2.9 | 3.4 |
| G1 coverage start, k-means over all | 7 | 1.00 | 3.0 | 5.1 |
| G2 k-means++ over all | 7 | 0.96 | 2.9 | 4.3 |
| G3 warm start | 7 | 1.00 | 3.0 | 3.0 |
| G4 fine interests + broad groups | 7 | 1.00 | 7.6 | 11.0 |
| G4E dated, new interests | 7 | 1.00 | 7.6 | 11.0 |

### New interests (40 old works in three kinds, then 3 recent)

| Grouping | Tastes | New kind found | Old groups kept | Found when the 3 are of old kinds |
| --- | --- | --- | --- | --- |
| G0 today | 21 | 0.00 | 1.00 | 0.00 |
| G1 coverage start, k-means over all | 21 | 0.29 | 1.00 | 0.00 |
| G2 k-means++ over all | 21 | 0.19 | 0.95 | 0.00 |
| G3 warm start | 21 | 0.00 | 1.00 | 0.00 |
| G4 fine interests + broad groups | 21 | 0.00 | 1.00 | 0.00 |
| G4E dated, new interests | 21 | 0.24 | 1.00 | 0.00 |

### Large tastes (held 0.5, 30 finished in two kinds, 5 wishes in a third)

| Seed works | Grouping | Tastes | NDCG@10 | Recall@10 | Interests | Small interest | Axes | Build (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 500 | G0 today | 3 | 1.000 | 1.000 | 0.44 | 0.33 | 6.0 | 80 |
| 500 | G1 coverage start, k-means over all | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 6.0 | 123 |
| 500 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 6.0 | 35 |
| 500 | G3 warm start | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 6.0 | 122 |
| 500 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.44 | 0.00 | 25.0 | 345 |
| 500 | G4E dated, new interests | 3 | 1.000 | 1.000 | 0.44 | 0.00 | 25.0 | 344 |
| 1000 | G0 today | 3 | 1.000 | 1.000 | 0.44 | 0.33 | 6.0 | 74 |
| 1000 | G1 coverage start, k-means over all | 3 | 0.954 | 0.967 | 0.44 | 0.33 | 6.0 | 180 |
| 1000 | G2 k-means++ over all | 3 | 0.954 | 0.967 | 0.44 | 0.33 | 6.0 | 79 |
| 1000 | G3 warm start | 3 | 0.954 | 0.967 | 0.44 | 0.33 | 6.0 | 181 |
| 1000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 28.0 | 413 |
| 1000 | G4E dated, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 28.0 | 418 |
| 2000 | G0 today | 3 | 0.851 | 0.867 | 0.67 | 0.67 | 6.0 | 81 |
| 2000 | G1 coverage start, k-means over all | 3 | 0.844 | 0.900 | 0.67 | 0.67 | 6.0 | 293 |
| 2000 | G2 k-means++ over all | 3 | 1.000 | 1.000 | 0.44 | 0.33 | 6.0 | 174 |
| 2000 | G3 warm start | 3 | 0.844 | 0.900 | 0.67 | 0.67 | 6.0 | 291 |
| 2000 | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 28.7 | 680 |
| 2000 | G4E dated, new interests | 3 | 1.000 | 1.000 | 0.33 | 0.00 | 28.7 | 682 |

### Text formats


### Open Library, today's cases (format 3)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 today | 21 | 1.000 | 1.000 | 0.60 | 0.33 | 3.3 | 3.3 |
| library books and wishes (10 light + 3 heavy) | G0 today | 21 | 1.000 | 1.000 | 0.67 | 0.81 | 2.5 | 2.5 |
| no leaning (1 work of each kind) | G0 today | 3 | 1.000 | 1.000 | 0.43 | n/a | 2.0 | 2.0 |
| one interest (8 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 2.7 | 2.7 |
| three interests (5 + 5 + 5) | G0 today | 21 | 1.000 | 1.000 | 0.73 | n/a | 3.0 | 3.0 |
| tiny (2 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G0 today | 21 | 1.000 | 1.000 | 0.76 | n/a | 2.0 | 2.0 |
| all | G0 today | 129 | 1.000 | 1.000 | 0.78 | 0.57 | 2.4 | 2.4 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 0.997 | 0.995 | 0.81 | 0.71 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.64 | 1.00 | 4.4 | 4.4 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.29 | n/a | 2.3 | 2.3 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 1.00 | n/a | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.59 | n/a | 4.2 | 4.2 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.69 | n/a | 2.9 | 2.9 |
| all | G4 fine interests + broad groups | 129 | 0.999 | 0.999 | 0.78 | 0.86 | 3.3 | 3.3 |

### Open Library, today's cases (format 4, cut at 512 tokens)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 today | 21 | 1.000 | 1.000 | 0.62 | 0.33 | 3.3 | 3.3 |
| library books and wishes (10 light + 3 heavy) | G0 today | 21 | 1.000 | 1.000 | 0.67 | 0.81 | 2.5 | 2.5 |
| no leaning (1 work of each kind) | G0 today | 3 | 1.000 | 1.000 | 0.38 | n/a | 2.0 | 2.0 |
| one interest (8 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 2.6 | 2.6 |
| three interests (5 + 5 + 5) | G0 today | 21 | 1.000 | 1.000 | 0.73 | n/a | 3.0 | 3.0 |
| tiny (2 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G0 today | 21 | 1.000 | 1.000 | 0.79 | n/a | 2.0 | 2.0 |
| all | G0 today | 129 | 1.000 | 1.000 | 0.79 | 0.57 | 2.4 | 2.4 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.79 | 0.67 | 4.3 | 4.3 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.64 | 1.00 | 4.3 | 4.3 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.33 | n/a | 2.0 | 2.0 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 0.995 | 0.995 | 1.00 | n/a | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.56 | n/a | 4.2 | 4.2 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.71 | n/a | 2.8 | 2.8 |
| all | G4 fine interests + broad groups | 129 | 0.999 | 0.999 | 0.77 | 0.83 | 3.3 | 3.3 |

### Open Library, today's cases (format 4, chunked)

| Family | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest | Axes (mean) | Broad (mean) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| large and small (10 + 2) | G0 today | 21 | 1.000 | 1.000 | 0.64 | 0.38 | 3.4 | 3.4 |
| library books and wishes (10 light + 3 heavy) | G0 today | 21 | 1.000 | 1.000 | 0.67 | 0.81 | 2.5 | 2.5 |
| no leaning (1 work of each kind) | G0 today | 3 | 1.000 | 1.000 | 0.33 | n/a | 2.0 | 2.0 |
| one interest (8 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 2.7 | 2.7 |
| three interests (5 + 5 + 5) | G0 today | 21 | 1.000 | 1.000 | 0.73 | n/a | 3.0 | 3.0 |
| tiny (2 works) | G0 today | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G0 today | 21 | 1.000 | 1.000 | 0.79 | n/a | 2.0 | 2.0 |
| all | G0 today | 129 | 1.000 | 1.000 | 0.79 | 0.60 | 2.4 | 2.4 |
| large and small (10 + 2) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.83 | 0.76 | 4.4 | 4.4 |
| library books and wishes (10 light + 3 heavy) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.67 | 1.00 | 4.3 | 4.3 |
| no leaning (1 work of each kind) | G4 fine interests + broad groups | 3 | 1.000 | 1.000 | 0.29 | n/a | 2.0 | 2.0 |
| one interest (8 works) | G4 fine interests + broad groups | 21 | 0.995 | 0.995 | 1.00 | n/a | 3.1 | 3.1 |
| three interests (5 + 5 + 5) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.59 | n/a | 4.1 | 4.1 |
| tiny (2 works) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 1.00 | n/a | 1.0 | 1.0 |
| two interests (6 + 6) | G4 fine interests + broad groups | 21 | 1.000 | 1.000 | 0.74 | n/a | 2.8 | 2.8 |
| all | G4 fine interests + broad groups | 129 | 0.999 | 0.999 | 0.79 | 0.88 | 3.3 | 3.3 |

### Text formats, tastes of long descriptions only

| Format | Grouping | Cases | NDCG@10 | Recall@10 | Interests | Small interest |
| --- | --- | --- | --- | --- | --- | --- |
| format 3 | G0 today | 14 | 1.000 | 1.000 | 0.89 | n/a |
| format 3 | G4 fine interests + broad groups | 14 | 1.000 | 1.000 | 0.89 | n/a |
| format 4, cut at 512 tokens | G0 today | 14 | 1.000 | 1.000 | 0.89 | n/a |
| format 4, cut at 512 tokens | G4 fine interests + broad groups | 14 | 1.000 | 1.000 | 0.93 | n/a |
| format 4, chunked | G0 today | 14 | 1.000 | 1.000 | 0.89 | n/a |
| format 4, chunked | G4 fine interests + broad groups | 14 | 1.000 | 1.000 | 0.93 | n/a |
