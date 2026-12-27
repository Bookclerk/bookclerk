"""Two models on the owner's library, same books: paired.py <tag a> <tag b>. Own book and right series, b minus a, 95% intervals."""
import json, sys
import numpy as np
B = json.load(open("vec/books.json")); N = len(B); Z = [set(b["series"]) for b in B]; se = np.array([[bool(x & y) for y in Z] for x in Z]); np.fill_diagonal(se, True)
def f(t): S = np.load(f"vec/{t}-description.npy") @ np.load(f"vec/{t}-content.npy").T; T = S.argmax(1); r = (S > np.diag(S)[:, None]).sum(1); return {"own book": T == np.arange(N), "first five": r < 5, "right series": se[np.arange(N), T]}
a, b = map(f, sys.argv[1:3]); r = np.random.RandomState(0)
for k in a: d = b[k] * 1. - a[k]; m = [d[r.randint(0, N, N)].mean() for _ in range(4000)]; print("%-13s %.1f -> %.1f, change %+.1f (%.1f to %.1f)" % (k, 100 * a[k].mean(), 100 * b[k].mean(), 100 * d.mean(), *(100 * np.percentile(m, [2.5, 97.5]))))
