"""Whether the chosen model's files are in the training bucket: bucket_check.py. Lists only; downloads nothing, sends nothing.

The key comes on standard input, as for upload.py. A file counts as there when size and recorded SHA-256 match the local file and,
for files sent in one piece, B2's own SHA-1 does too."""
import hashlib, os
s = open("upload.py").read(); exec(s[:s.index("MODE, _, KIND")])
R = there(); print("files in the bucket", len(R), "GB %.1f" % (sum(f["contentLength"] for f in R.values()) / 1e9)); by = {}
for n, f in R.items(): by.setdefault((f["contentLength"], f["fileInfo"].get("sha256")), []).append(n)
W = ["onnx/cand3-float.onnx", "models/cand3-s0.pt", "models-o/final-q4h06-phrases-1m.pt", "teachers/t-link.pt", "data/own-split.json", "extra-src/phrases.jsonl", "extra-src/phrases-dev.jsonl", "extra-src/llm.py", "data/phrases.jsonl", "runs.jsonl"]
W += [os.path.join(d, n) for t in ("../pack-build/out/bookclerk-a8m-1", "extra", "own") for d, _, F in os.walk(t) for n in F]
for p in W:
    if not os.path.exists(p): print("no local file", p); continue
    b = open(p, "rb").read(); at = by.get((len(b), hashlib.sha256(b).hexdigest()), []); ok = [n for n in at if (R[n]["contentSha1"] or "none") == "none" or R[n]["contentSha1"].removeprefix("unverified:") == hashlib.sha1(b).hexdigest()]
    print("yes" if ok else "NO ", p, "->", (ok or [""])[0])
print("top folders", sorted({"/".join(n.split("/")[:2]) for n in R}))
