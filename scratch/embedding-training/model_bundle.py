"""A finished model and the search phrases, ready for upload.py send-extra: extra/, laid out as in the bucket, with manifests.

model_bundle.py <snapshot> <commit of these scripts>. Weights, the 8-bit pack, scores and settings go under models/<run>/,
the phrases with their prompt and writer under the snapshot's search-phrases/. No transcript text. Copies, never moves."""
import ast, hashlib, json, os, re, shutil, sys, time
SNAP, COMMIT = sys.argv[1:3]; RUN = "final-q4h06-phrases-1m-own436"; os.umask(0o077); NOW = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()); M, P = f"extra/models/{RUN}", f"extra/snapshots/{SNAP}/search-phrases"
for d in (M, P): os.makedirs(d, exist_ok=True)
def sha(p): return hashlib.sha256(open(p, "rb").read()).hexdigest()
def cp(a, b): shutil.copyfile(a, b)
def js(p, d): json.dump(d, open(p, "w"), indent=1, ensure_ascii=False)
def manifest(d, **k): js(d + "/MANIFEST.json", {"made_at": NOW, "scripts_commit": COMMIT, **k, "files": {n: {"bytes": os.path.getsize(f"{d}/{n}"), "sha256": sha(f"{d}/{n}")} for n in sorted(os.listdir(d)) if n != "MANIFEST.json"}})
for a, b in (("models/cand3-s0.pt", "weights.pt"), ("models-o/final-q4h06-phrases-1m.pt", "before-last-step.pt"), ("onnx/cand3b-float.onnx", "model.onnx"), ("onnx/cand3b-int8.onnx", "model-int8.onnx"), ("onnx/tokenizer.json", "tokenizer.json")): cp(a, f"{M}/{b}")
log = open("../logs/final3.log").read().splitlines(); runs = {r["tag"]: r for r in map(json.loads, open("runs.jsonl"))}
js(f"{M}/scores.json", {"bar": {"same genre, five-book": 55, "others": "no more than 2 points below stock", "least 8-bit agreement": 0.99}, "eight_bit": runs["cand3b-int8"], "float": runs["cand3b-float"], "stock_eight_bit": runs["stock8-int8"], "eight_bit_agreement_64_texts": {"least": 0.9927, "mean": 0.9980},
    "own_book_109_held_out": {"stock": {"first": 47.7, "first 5": 75.2}, "eight_bit": {"first": 51.4, "first 5": 80.7}}, "repeats, columns stock, before the last step, seeds 0, 1, 2": [l for l in log if " | " in l and "last minus" in l], "repeats, held-out books": [l for l in log if l.startswith(("before", "after"))], "repeats, search phrases": [json.loads(l) for l in log if l.startswith('{"model"')]})
js(f"{M}/settings.json", {"base": "hotchpotch/bekko-embedding-v1-a8m@c721113d59a1d91b447450324f51c4b3332c924a", "teachers": ["Qwen/Qwen3-Embedding-4B", "microsoft/harrier-oss-v1-0.6b"], "stage_1": "train_gpu.py --teachers q4,h06 --n 1000000 --bs 256 --lr 0.001 --epochs 10 --final --wx 1 --wa 3 --wself 3 --ws 1 --wq 0.3 --drop data/drop-authors.json",
    "stage_2": "final_tune.py before-last-step.pt cand3-s0 150 100 0 1", "stage_2_data": f"snapshots/{SNAP}/own-library-transcripts, train list of split.json only", "eight_bit": "pack8.py; also unrounded: /layers.0/mlp/Wo/MatMul, /layers.1/mlp/Wo/MatMul", "weights": "seed 0"}); manifest(M)
for n in ("phrases.jsonl", "phrases-dev.jsonl"): cp(f"extra-src/{n}", f"{P}/{n}")
src = open("extra-src/llm.py").read(); cp("extra-src/llm.py", f"{P}/llm.py")
prompt = next(ast.literal_eval(x.value) for x in ast.parse(src).body if isinstance(x, ast.Assign) and getattr(x.targets[0], "id", "") == "P"); open(f"{P}/prompt.txt", "w").write(prompt)
js(f"{P}/writer.json", {"model": "google/gemma-4-12B-it-qat-q4_0-gguf", "revision": "29d097773436b69ff9feafd636ab4cf873786537", "runtime": "llama.cpp b13723", "temperature": 0.9, "top_p": 0.95, "max_tokens": 90, "note": "phrases-dev.jsonl is a test and is never trained on"}); manifest(P, books=sum(1 for _ in open(f"{P}/phrases.jsonl")), test_books=sum(1 for _ in open(f"{P}/phrases-dev.jsonl")))
for d in (M, P): print(d, {n: os.path.getsize(f"{d}/{n}") for n in sorted(os.listdir(d))})
