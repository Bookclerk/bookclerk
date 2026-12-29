"""Saves a teacher's vectors: encode.py <tag> <model> <quant> <instr> <train|val> <rows> [char budget] [tuned weights]

Rows follow <split>.jsonl, whose order is already random, so the first N rows are a fair sample of any
size. Writes vec/t-<tag>-<split>.npy (fp16) in blocks and the rows done to a .done file, so it can be stopped at any time."""

import sys
from gpu import *

tag, name, quant, instr, split, N = *sys.argv[1:6], int(sys.argv[6])
budget = int(sys.argv[7]) if len(sys.argv) > 7 else 48000
REV = (
    json.load(open("../SPEC.json"))["teachers"][tag]["revision"]
    if os.path.exists("../SPEC.json")
    else None
)  # a rebuild pins it
T = []
with open(f"data/{split}.jsonl") as f:
    for line in f:
        T.append(json.loads(line)["text"])
        if len(T) == N:
            break
N = len(T)
path = f"vec/t-{tag}-{split}.npy"
dp = path + ".done"
done = int(open(dp).read()) if os.path.exists(dp) else 0
if done >= N:
    print("nothing to do")
    sys.exit()
guard()
m = load_gpu(name, quant, REV)
dim = m.get_embedding_dimension()
if len(sys.argv) > 8:
    m[0].auto_model.load_state_dict(torch.load(sys.argv[8], map_location="cuda"))  # a tuned teacher
BL = 4096
if os.path.exists(path):
    old = np.load(path, mmap_mode="r")
    if len(old) < N:  # a longer run: grow the file, keep what is there
        new = np.lib.format.open_memmap(path + ".new", "w+", np.float16, (N, dim))
        for i in range(0, done, 65536):
            new[i : min(done, i + 65536)] = old[i : min(done, i + 65536)]
        new.flush()
        del new, old
        os.replace(path + ".new", path)
    out = np.load(path, mmap_mode="r+")
else:
    out = np.lib.format.open_memmap(path, "w+", np.float16, (N, dim))
t0, d0 = time.time(), done
while done < N:
    guard()
    e = min(N, done + BL)
    out[done:e] = embed_gpu(m, T[done:e], INSTRS[instr], budget).astype(np.float16)
    out.flush()
    done = e
    open(dp + ".tmp", "w").write(str(done))
    os.replace(dp + ".tmp", dp)
    print(tag, split, done, N, f"{(done - d0) / (time.time() - t0):.0f}/s", flush=True)
