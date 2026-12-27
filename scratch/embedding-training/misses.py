"""What the own-book misses are: misses.py <tag>...  Shares only. A miss is counted by what came first instead."""
import sys, io, contextlib
sys_argv = sys.argv; sys.argv = ["words.py"]
with contextlib.redirect_stdout(io.StringIO()): exec(open("words.py").read())
A = [set(b["authors"]) for b in B]; Z = [set(b["series"]) for b in B]; P = np.array([len(R[b["item"]]["passages"]) for b in B]); au = np.array([[bool(x & y) for y in A] for x in A]); se = np.array([[bool(x & y) for y in Z] for x in Z]); np.fill_diagonal(se, True); np.fill_diagonal(au, True)
for t in sys_argv[1:]:
    M = np.load(f"vec/{t}-description.npy") @ np.load(f"vec/{t}-content.npy").T
    for n, S in ((t, M), (t + " + words", z(M) + z(W))):
        for g, J in (("held", held), ("all", np.ones(N, bool))):
            T = S.argmax(1); i = np.arange(N); ok = T == i; ser = ~ok & se[i, T]; aut = ~ok & ~ser & au[i, T]; oth = ~ok & ~ser & ~aut
            X = S.copy(); X[se & ~np.eye(N, dtype=bool)] = -99; X2 = S.copy(); X2[(se | au) & ~np.eye(N, dtype=bool)] = -99; big = se.sum(1) > 1
            f = lambda x: round(100 * float(x[J].mean()), 1); print("%-32s %-4s right %s | other book of the series %s | same author, other series %s | another author %s || series mates left out %s | author left out %s || right, books with no series mate here %.1f of %d, with one %.1f" % (n, g, f(ok), f(ser), f(aut), f(oth), f(X.argmax(1) == i), f(X2.argmax(1) == i), 100 * ok[J & ~big].mean(), (J & ~big).sum(), 100 * ok[J & big].mean()))
print("passages a book, median", np.median(P), "least", P.min())
