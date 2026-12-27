"""Variations of the volume step, compared on the 436 training books only: volume_try.py."""
import io, contextlib, sys
src = open("volume.py").read(); src = src[:src.index("rs = np.random.RandomState(0); IX")]; exec(src)
def local(t, cand):
    s = np.zeros(len(cand)); n = len(cand)
    for w in set(tok(t)):
        tf = np.array([C[c][w] for c in cand]); d = (tf > 0).sum()
        if d: s += math.log(1 + (n - d + .5) / (d + .5)) * tf * 2.2 / (tf + K[cand])
    return s
S = {}
for i in tr: c = np.where(SE[i])[0]; a, b = E[0][i, c], local(body[i], c); S[i] = (c, a / max(a.max(), 1e-9), b / max(b.max(), 1e-9), E[1][i, c], E[2][i, c])
for n, f in (("library rarity", lambda x: x[1]), ("series rarity", lambda x: x[2]), ("half and half", lambda x: (x[1] + x[2]) / 2)):
    r = {(a, b): np.mean([x[0][np.argmax(f(x) + a * x[3] + b * x[4])] == i for i, x in S.items()]) for a in grid for b in grid}; k = max(r, key=lambda q: r[q]); print(n, "words only %.1f" % (100 * r[0, 0]), "best %.1f" % (100 * r[k]), k)
