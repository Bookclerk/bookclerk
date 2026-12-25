import sys, time, numpy as np, torch
from common import *
torch.set_num_threads(4)
o, T = eval_books()
for tag, name, rev, prompt in [("bekko", *BEKKO, None), ("bekko-pt", "hotchpotch/bekko-embedding-v1-a8m-pt", None, None), ("harrier270", "microsoft/harrier-oss-v1-270m", None, INSTR), ("harrier06", "microsoft/harrier-oss-v1-0.6b", None, INSTR)]:
    if len(sys.argv) > 1 and tag not in sys.argv[1:]: continue
    m = load(name, rev); t = time.time(); V = embed(m, T, prompt); dt = time.time() - t
    np.save(f"eval-{tag}.npy", V); print(tag, V.shape, f"{dt/len(T)*1000:.0f} ms/text", score(V, o), flush=True)
