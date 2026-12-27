"""The volume step with the vectors' score added inside the series: volume_mix.py. The weight is chosen with Bekko on the 436."""
import io, contextlib
with contextlib.redirect_stdout(io.StringIO()): exec(open("volume.py").read())
def go(M, X, i, c, w): s = X[0][i, c]; v = M[i, c]; return c[np.argmax(s / max(s.max(), 1e-9) + WT * X[1][i, c] + WN * X[2][i, c] + w * (v - v.max()) / max(np.ptp(v), 1e-9))]
SM = L("stock", "description") @ L("stock", "content").T; W = {w: np.mean([go(SM, E, k, np.where(SE[k])[0], w) == k for k in tr]) for w in (0, .1, .2, .3, .5, 1)}; w = max(W, key=lambda k: W[k]); print({k: round(100 * v, 1) for k, v in W.items()}, "chosen", w)
V = {n: np.load(f"vec/body-{t}.npz") for n, t in (("Bekko", "stock"), ("checkpoint", "cand3-s0"))}
for n, M, X, q in (("Bekko", SM, E, i >= 0), ("checkpoint 8-bit", L("cand3b-int8", "description") @ L("cand3b-int8", "content").T, E, i >= 0), *[(f"{n} {g} body", V[n][g] @ V[n]["content"].T, E if g == "en" else X, has) for n in V for g in ("en", "de")]):
    f = np.array([go(M, X, k, np.where(SE[M.argmax(1)[k]])[0], w) for k in range(N)]) == i; o = M.argmax(1) == i; s = SE[i, M.argmax(1)]
    for g, h in (("109", held & q), ("545", q)): print(f"{n:22s} {g} | end to end {ci(f[h] * 1.)} | vectors alone {100 * o[h].mean():.1f} | gain {ci((f * 1. - o)[h])} | series given {ci(f[h & s] * 1.)}")
