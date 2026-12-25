"""Scores one teacher: bakeoff.py <tag> <model> <fp32|fp16|bf16|8bit|4bit> [char budget]. Adds lines to bakeoff.jsonl; skips what is there."""
import sys
from gpu import *
tag, name, quant = sys.argv[1:4]; budget = int(sys.argv[4]) if len(sys.argv) > 4 else 48000
done = {(r["tag"], r["instr"]) for r in map(json.loads, open("bakeoff.jsonl"))} if os.path.exists("bakeoff.jsonl") else set()
todo = [k for k in ([""] if tag == "bekko" else INSTRS) if (tag, k) not in done]
if not todo: sys.exit()
guard(); m = load_gpu(name, quant, BEKKO[1] if name == BEKKO[0] else None); o, ET = eval_books(); DT = [r["text"] for r in DEV]
print(tag, "last tokens", m.tokenizer("a book")["input_ids"][-3:], "loaded MiB", torch.cuda.memory_allocated() >> 20, flush=True)
embed_gpu(m, DT[:64], None, budget); torch.cuda.reset_peak_memory_stats()
for k in todo:
    guard(); pr = INSTRS.get(k); t = time.time(); Vd = embed_gpu(m, DT, pr, budget); dt = time.time() - t
    Ve, Vw = embed_gpu(m, ET, pr, budget), embed_gpu(m, wiki_texts(), pr, budget)
    for s, V in (("dev", Vd), ("eval", Ve), ("wiki", Vw)): np.save(f"vec/{tag}-{k or 'none'}-{s}.npy", V.astype(np.float16))
    r = {"tag": tag, "instr": k, "model": name, "quant": quant, "dim": Ve.shape[1], **score(Ve, o), "dev_knn": dev_score(Vd @ Vd.T), **wiki_score(Vw), "texts_s": round(len(DT) / dt, 1), "peak_mib": torch.cuda.max_memory_reserved() >> 20}
    open("bakeoff.jsonl", "a").write(json.dumps(r) + "\n"); print(json.dumps(r), flush=True)
