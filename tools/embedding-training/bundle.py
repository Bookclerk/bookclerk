"""Puts everything a later training run needs into corpus/, with a manifest: bundle.py [run names]

The named runs go to models/<run>/ (weights and scores), listed in models/MANIFEST.json.

Run it when no job is writing. Large files are hard links, so they take no extra room; small ones are copies. Holds the export, the usable teachers'
vectors, the test files and the scripts. Leaves out models, test vectors of teachers whose licence rules them out,
Wikipedia text and transcripts. Nothing is uploaded or deleted."""

import glob, hashlib, json, os, platform, shutil, subprocess, sys, time
import numpy as np
from gpu import INSTRS, BEKKO

OUT = "corpus"
TEACHERS = {
    "h270": "microsoft/harrier-oss-v1-270m",
    "h06": "microsoft/harrier-oss-v1-0.6b",
    "q4": "Qwen/Qwen3-Embedding-4B",
}
if subprocess.run(
    ["pgrep", "-f", "^venv/bin/python -u (encode|train_gpu|fetch_pg|export)"], capture_output=True
).stdout:
    sys.exit("a job is still writing; run this later")
take = {
    f"data/{n}": f"export/{n}"
    for n in (
        "train.jsonl",
        "val.jsonl",
        "counts.json",
        "gutenberg.jsonl",
        "pg_passages.jsonl",
        "pairs.jsonl",
        "general.jsonl",
        "general-val.jsonl",
        "second.jsonl",
        "own_passages.jsonl",
        "librivox.jsonl",
        "tags.json",
    )
}
take |= {
    f"data/{n}": f"tests/{n}"
    for n in ("pairs-dev.jsonl", "series-dev.jsonl", "second-dev.jsonl", "drop-authors.json")
}
rev, vec = {}, {}
for t, name in TEACHERS.items():
    p = glob.glob(f"hf/hub/models--{name.replace('/', '--')}/refs/main")
    rev[t] = {"model": name, "revision": open(p[0]).read().strip() if p else None}
    for s in ("train", "val"):
        f = f"vec/t-{t}-{s}.npy"
        if not os.path.exists(f):
            continue
        a = np.load(f, mmap_mode="r")
        done = int(open(f + ".done").read())
        if done != len(a):
            sys.exit(f"{f} is not finished")
        d = f"teachers/{name.split('/')[1].lower()}-genre/{s}.npy"
        take[f] = d
        vec[d] = {
            "rows": len(a),
            "dims": a.shape[1],
            "type": str(a.dtype),
            "order": f"row i is line i of export/{s}.jsonl",
            "teacher": t,
        }
for f in sorted(
    glob.glob("*.py")
    + glob.glob("*.sh")
    + glob.glob("*.json")
    + glob.glob("*.md")
    + glob.glob("*.txt")
    + ["runs.jsonl"]
):
    if os.path.basename(f) != "wiki_ml.json" and os.path.exists(f):
        take[f] = ("tests/" if f.endswith(".json") else "scripts/") + f


def add(src, d):
    os.makedirs(os.path.dirname(d), exist_ok=True)
    if os.path.exists(d):
        os.remove(d)
    if os.path.getsize(src) < 5e7:
        shutil.copy2(src, d)  # later runs add to the small files
    else:
        os.link(src, d)
    h = hashlib.sha256()
    with open(d, "rb") as g:
        while b := g.read(1 << 24):
            h.update(b)
    return {"bytes": os.path.getsize(d), "sha256": h.hexdigest()}


files = {dst: add(src, os.path.join(OUT, dst)) for src, dst in take.items()}
if sys.argv[1:]:
    runs = {}
    [runs.update({r["tag"]: r}) for r in map(json.loads, open("runs.jsonl"))]
    mf = {}
    for tag in sys.argv[1:]:
        mf[f"{tag}/weights.pt"] = add(f"models/{tag}.pt", f"models/{tag}/weights.pt")
        tmp = f"models/{tag}.scores.json"
        if os.path.exists(f"models/{tag}.int8.onnx"):
            mf[f"{tag}/int8.onnx"] = add(f"models/{tag}.int8.onnx", f"models/{tag}/int8.onnx")
        with open(tmp, "w") as g:
            json.dump(runs[tag], g, indent=1)  # KeyError: the run was never scored
        mf[f"{tag}/scores.json"] = add(tmp, f"models/{tag}/scores.json")
        os.remove(tmp)
    with open("models/MANIFEST.json", "w") as g:
        json.dump({"files": mf}, g, indent=1)
vers = {
    m: __import__(m).__version__
    for m in ("torch", "transformers", "sentence_transformers", "numpy")
}
json.dump(
    {
        "made_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "sources": {
            "open_library_dump": os.environ.get("OPEN_LIBRARY_DUMP", ""),
            "wikidata_dump": os.environ.get("WIKIDATA_DUMP", ""),
            "note": "authors of the test, dev and Wikipedia-test books are left out; no Wikipedia plots; no transcripts",
        },
        "teachers": rev,
        "instruction": INSTRS["genre"],
        "vectors": vec,
        "student": {"model": BEKKO[0], "revision": BEKKO[1]},
        "python": platform.python_version(),
        "libraries": vers,
        "files": files,
    },
    open(f"{OUT}/MANIFEST.json", "w"),
    indent=1,
)
print(
    "files",
    len(files),
    "GB",
    round(sum(f["bytes"] for f in files.values()) / 1e9, 2),
    "missing revisions",
    [t for t in rev if not rev[t]["revision"]],
)
