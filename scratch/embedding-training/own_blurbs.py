"""Store-style descriptions of the owner's training books, by a chat model on this machine: own_blurbs.py [descriptions a book, 4]

Needs own-chat.sh. Only the train list of data/own-split.json is read. Each description is written from a random half of a
book's passages (at most 8), and `seen` records which, so training can pair it with the others. own/blurbs.jsonl, mode 600:
it stays on this machine, is never printed or committed. Prints counts only."""
import json, os, random, sys
os.umask(0o077); K = int(sys.argv[1]) if len(sys.argv) > 1 else 4; os.environ.setdefault("SEQS", "3"); src = open("extra-src/llm.py").read(); sys.argv = ["llm.py", "none", "0"]
Z = {"__name__": "x"}; exec(compile(src[:src.index("def phrases(")], "llm.py", "exec"), Z); ask, BL, norm, SP = Z["ask"], Z["BL"].replace("eight short", "some short, machine-transcribed"), Z["norm"], Z["SamplingParams"]
import time
T = set(json.load(open("data/own-split.json"))["train"]); H = set(json.load(open("data/own-split.json"))["held"]); R = [r for r in map(json.loads, open("../transcripts/library.jsonl")) if r["item"] in T]; assert not H & {r["item"] for r in R}; O = "own/blurbs.jsonl"
done = {(d["item"], d["k"]) for d in map(json.loads, open(O))} if os.path.exists(O) else set(); J = []
for k in range(K):
    for r in R:
        if (r["item"], k) in done: continue
        n = len(r["passages"]); g = random.Random(f"{r['item']}/{k}"); J.append((r, k, sorted(g.sample(range(n), min(8, max(1, n // 2))))))
print("to write", len(J), "books", len(R), flush=True); c = {"kept": 0, "wrong shape": 0, "has the title": 0}; t0 = time.time()
with open(O, "a") as o:
    for i in range(0, len(J), 24):
        Y = J[i:i + 24]
        for (r, k, s), a in zip(Y, ask([BL.format("English", "\n\n".join(r["passages"][x]["text"][:900] for x in s)) for r, k, s in Y], SP(temperature=0.9, max_tokens=420))):
            p = [x.strip(" *#") for x in a.split("\n") if x.strip(" *#-")]; t = norm(r["title"].split(":")[0])
            if len(p) < 2 or not 40 <= len(" ".join(p[1:]).split()) <= 220 or not 8 <= len(p[0].split()) <= 45: c["wrong shape"] += 1; continue
            if len(t) > 6 and t in norm(a): c["has the title"] += 1; continue
            c["kept"] += 1; o.write(json.dumps({"item": r["item"], "k": k, "seen": s, "line": p[0], "blurb": " ".join(p[1:])}, ensure_ascii=False) + "\n")
        o.flush(); print(i + len(Y), f"{(i + len(Y)) / (time.time() - t0) * 3600:.0f} an hour", c, flush=True)
print("OWNBLURBS-DONE")
