"""The bar, on the packed 8-bit form: bar.py <tag> <stock scores> <SPEC.json> <result.json>.  Needs pack8.py's output for the tag.

Same genre at least 55; every other measure no more than 2 points below stock Bekko; least agreement of the 64 check texts
at least 0.99. The library's figures are on the held-out books of data/own-split.json; those on all its books are shown beside
them. A description must find the right series (a book without a series mate here must
itself be first); the exact volume, chosen by words later, is shown and not judged."""

import json, sys


def series_scores(D, C, B, H):
    """Right series first, exact volume first, and exact volume when the series is right, in percent, held out and all."""
    import numpy as np

    n = len(B)
    Z = [set(b["series"]) for b in B]
    S = np.array([[bool(x & y) for y in Z] for x in Z])
    np.fill_diagonal(S, True)
    h = np.array([b["item"] in H for b in B])
    T = (D @ C.T).argmax(1)
    s, v = S[np.arange(n), T], T == np.arange(n)
    out = {}
    for k, q in (("held", h), ("all", np.ones(n, bool))):
        out |= {
            "series_" + k: 100 * float(s[q].mean()),
            "own_book_" + k: 100 * float(v[q].mean()),
            "volume_in_series_" + k: 100 * float(v[q & s].mean()),
        }
    return out


import numpy as np
from check64 import run

tag, stock, spec, out = sys.argv[1:]
S0 = json.load(open(stock))
SPEC = json.load(open(spec))
O = SPEC["original"]
r = [x for x in map(json.loads, open("runs.jsonl")) if x["tag"] == tag + "-int8"][-1]
B = json.load(open("vec/books.json"))
sp = json.load(open("data/own-split.json"))
H = set(sp["held"])
h = np.array([b["item"] in H for b in B])
assert h.sum() == len(H) == SPEC["permanent_test"]["books"], "the permanent test changed"
v = {n: 100 * r[n] for n in S0 if n in r} | series_scores(
    np.load(f"vec/{tag}-int8-description.npy"), np.load(f"vec/{tag}-int8-content.npy"), B, H
)
c = float((run(f"onnx/{tag}-float.onnx") * run(f"onnx/{tag}-int8.onnx")).sum(1).min())
NAMES = {
    "test_seed5_p10": "same genre, five-book",
    "series_near": "next in series",
    "series_held": "right series first, held out",
    "xdesc": "description, other language",
    "title_en_de_r1": "titles en-de",
    "title_en_es_r1": "titles en-es",
    "title_en_fr_r1": "titles en-fr",
    "wiki_match_en_es": "same work en-es",
}
R = {
    n: {
        "stock": round(S0[q], 1),
        "bar": 55.0 if q == "test_seed5_p10" else round(S0[q] - 2, 1),
        "this": round(v[q], 1),
        "original": O[q],
        "ok": bool(v[q] >= (55 if q == "test_seed5_p10" else S0[q] - 2) - 1e-9),
    }
    for q, n in NAMES.items()
}
SHOWN = {
    "series_all": "right series first, all books",
    "volume_in_series_held": "volume, series right, held out",
    "volume_in_series_all": "volume, series right, all books",
    "own_book_held": "exact volume first, held out",
    "own_book_all": "exact volume first, all books",
}
R |= {
    n: {"stock": round(S0[q], 1), "bar": "-", "this": round(v[q], 1), "original": O[q], "ok": None}
    for q, n in SHOWN.items()
}
R["least 8-bit agreement"] = {
    "stock": 0.992,
    "bar": 0.99,
    "this": round(c, 4),
    "original": O["agreement"],
    "ok": c >= 0.99,
}
json.dump(
    {"tag": tag, "measures": R, "pass": all(x["ok"] is not False for x in R.values())},
    open(out, "w"),
    indent=1,
)
