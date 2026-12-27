"""Settings and manifest of extra/models/bookclerk-a8m-1/: release_bundle.py <commit of these scripts>. What the bucket already holds is named, not copied."""
import hashlib, json, os, sys, time
D = "extra/models/bookclerk-a8m-1"; F = "models/final-q4h06-phrases-1m-own436/"; S = "snapshots/2026-12-26-ol20261130-wd20261221/"
sha = lambda p: hashlib.sha256(open(p, "rb").read()).hexdigest(); old = json.load(open("extra/" + F + "settings.json"))
json.dump({"model_id": "bookclerk-a8m-1", "label": "Bookclerk 1", "status": "not final, not published", "training": old, "pack": {"builder": "scripts/model_packs.py of the Bookclerk repository at fe6f923f4", "source": F + "model.onnx", "source_sha256": sha("onnx/cand3-float.onnx"),
    "full_precision": [f"/layers.{i}/mlp/Wo/MatMul" for i in (0, 1, 3)], "check": {"largest_difference": 0.0060, "least_cosine": 0.9927}},
    "elsewhere_in_this_bucket": {"float weights, ONNX": F + "model.onnx", "training checkpoint": F + "weights.pt", "checkpoint before the last step": F + "before-last-step.pt", "search phrases, prompt, writer": S + "search-phrases/", "permanent test list": S + "own-library-transcripts/split.json", "rebuild scripts and tests": S + "rebuild/"},
    "tuned_teacher": "t-link.pt, tuned on links and tags; tried after this model and not used in it"}, open(D + "/settings.json", "w"), indent=1)
files = sorted(os.path.relpath(os.path.join(d, n), D) for d, _, N in os.walk(D) for n in N if n != "MANIFEST.json")
json.dump({"made_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "scripts_commit": sys.argv[1], "files": {n: {"bytes": os.path.getsize(f"{D}/{n}"), "sha256": sha(f"{D}/{n}")} for n in files}}, open(D + "/MANIFEST.json", "w"), indent=1); print(files)
