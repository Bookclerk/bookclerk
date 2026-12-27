"""The bar, on the packed 8-bit form: bar.py <tag> <stock scores> <SPEC.json> <result.json>.  Needs pack8.py's output for the tag.

Same genre at least 55; every other measure no more than 2 points below stock Bekko; least agreement of the 64 check texts
at least 0.99. Own book is on the held-out books of data/own-split.json only."""
import json, sys
import numpy as np
from check64 import run
tag, stock, spec, out = sys.argv[1:]; S0 = json.load(open(stock)); O = json.load(open(spec))["original"]; r = [x for x in map(json.loads, open("runs.jsonl")) if x["tag"] == tag + "-int8"][-1]
B = json.load(open("vec/books.json")); sp = json.load(open("data/own-split.json")); H = set(sp["held"]); h = np.array([b["item"] in H for b in B]); assert h.sum() == len(H) == 109, "the permanent test changed"
M = np.load(f"vec/{tag}-int8-description.npy") @ np.load(f"vec/{tag}-int8-content.npy").T; k = (M > np.diag(M)[:, None]).sum(1)[h]; v = {n: 100 * r[n] for n in S0 if n in r} | {"own_book_held": 100 * float((k == 0).mean())}; c = float((run(f"onnx/{tag}-float.onnx") * run(f"onnx/{tag}-int8.onnx")).sum(1).min())
NAMES = {"test_seed5_p10": "same genre, five-book", "series_near": "next in series", "own_book_held": "finds its own book, 109 held out", "xdesc": "description, other language", "title_en_de_r1": "titles en-de", "title_en_es_r1": "titles en-es", "title_en_fr_r1": "titles en-fr", "wiki_match_en_es": "same work en-es"}
R = {n: {"stock": round(S0[q], 1), "bar": 55.0 if q == "test_seed5_p10" else round(S0[q] - 2, 1), "this": round(v[q], 1), "original": O[q], "ok": bool(v[q] >= (55 if q == "test_seed5_p10" else S0[q] - 2) - 1e-9)} for q, n in NAMES.items()}
R["least 8-bit agreement"] = {"stock": 0.992, "bar": 0.99, "this": round(c, 4), "original": O["agreement"], "ok": c >= 0.99}
json.dump({"tag": tag, "measures": R, "pass": all(x["ok"] for x in R.values())}, open(out, "w"), indent=1)
