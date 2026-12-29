"""Development test for series: books past the first 1,000,000 training rows (never trained on), series of two or more."""

import collections, json

R = [
    d
    for i, d in enumerate(map(json.loads, open("data/train.jsonl")))
    if i >= 1_000_000 and d["series"]
]
c = collections.Counter(s for d in R for s in set(d["series"]))
R = [d for d in R if any(c[s] > 1 for s in d["series"])]
open("data/series-dev.jsonl", "w").write(
    "".join(
        json.dumps(
            {"text": d["text"], "series": d["series"], "authors": d["authors"]}, ensure_ascii=False
        )
        + "\n"
        for d in R
    )
)
print("books", len(R), "series", len({s for d in R for s in d["series"]}))
