"""Scores the mean of two teachers' similarity matrices: combine.py <tag-instr> <tag-instr>. Adds to combine.jsonl."""
import sys
from gpu import *
def V(t, s): x = np.load(f"vec/{t}-{s}.npy").astype(np.float32); return x / np.linalg.norm(x, axis=1, keepdims=True)
a, b = sys.argv[1:3]
# Unit vectors side by side, each scaled by sqrt(1/2): their products are the mean of the two similarities.
J = {s: np.hstack([V(a, s), V(b, s)]) * np.sqrt(0.5) for s in ("dev", "eval", "wiki")}
r = {"pair": [a, b], **score(J["eval"], eval_books()[0]), "dev_knn": dev_score(J["dev"] @ J["dev"].T), **wiki_score(J["wiki"])}
open("combine.jsonl", "a").write(json.dumps(r) + "\n"); print(json.dumps(r))
