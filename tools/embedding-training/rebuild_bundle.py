"""The rebuild kit, ready for upload.py send-extra: rebuild_bundle.py <snapshot> <commit> <scripts folder> <run> <tag> <least agreement>.  Run in the working folder, with corpus-MANIFEST.json.

extra/snapshots/<snapshot>/rebuild/: the scripts of that commit, the lock file, stock Bekko, the test files the snapshot lacks
and SPEC.json, which names every file a rebuild fetches with its checksum, the settings, the pins and the original scores."""

import hashlib, json, os, shutil, subprocess, sys, time

SNAP, COMMIT, REPO, RUN, TAG = sys.argv[1:6]
AGREEMENT = float(sys.argv[6])  # least cosine of the 64 check texts, from check64.py
os.umask(0o077)
K = f"extra/snapshots/{SNAP}/rebuild"
shutil.rmtree(K, ignore_errors=True)
os.makedirs(K)
F = []


def sha(p):
    return hashlib.sha256(open(p, "rb").read()).hexdigest()


def own(src, n, to, st):
    os.makedirs(os.path.dirname(f"{K}/{n}"), exist_ok=True)
    shutil.copyfile(src, f"{K}/{n}")
    F.append(
        {
            "name": f"snapshots/{SNAP}/rebuild/{n}",
            "to": to,
            "sha256": sha(src),
            "bytes": os.path.getsize(src),
            "stages": st,
        }
    )


A = ["env", "train", "tune", "pack", "score"]
for n in (
    "requirements.lock",
    "common.py",
    "gpu.py",
    "train_gpu.py",
    "final_tune.py",
    "lib_score.py",
    "pack8.py",
    "check64.py",
    "bar.py",
    "encode.py",
    "llm.py",
    "chat-server.sh",
    "regen-phrases.sh",
    "rebuild.py",
):
    own(f"{REPO}/{n}", f"scripts/{n}", f"embed/{n}", A)
for n in ("dev.json", "ol_books.json", "works_ml.json", "wiki_ml.json", "check-texts.json"):
    own(n, f"tests/{n}", f"embed/{n}", A)
for d, _, X in os.walk("bekko"):
    [own(f"{d}/{x}", f"base/{d}/{x}", f"embed/{d}/{x}", A) for x in X]
for x in ("model.onnx", "tokenizer.json"):
    own(f"onnx/{x}", f"base/onnx/{x}", f"embed/onnx/{x}", ["pack", "score"])
C = json.load(open("corpus-MANIFEST.json"))


def had(n, to, st, d, part=None):
    F.append(
        {
            "name": f"snapshots/{SNAP}/{n}",
            "to": to,
            "sha256": d["sha256"],
            "bytes": d["bytes"],
            "stages": st,
            **({"part": part} if part else {}),
        }
    )


for n, st in {
    "train.jsonl": ["train", "tune"],
    "val.jsonl": ["train"],
    "general.jsonl": ["train"],
    "pairs.jsonl": ["train", "tune"],
    "second.jsonl": ["train"],
}.items():
    had("export/" + n, "embed/data/" + n, st, C["files"]["export/" + n])
for n in ("pairs-dev.jsonl", "series-dev.jsonl", "second-dev.jsonl", "drop-authors.json"):
    had("tests/" + n, "embed/data/" + n, ["train", "tune", "pack"], C["files"]["tests/" + n])
for t, d in (("h06", "harrier-oss-v1-0.6b"), ("q4", "qwen3-embedding-4b")):
    for s in ("train", "val"):
        h = C["files"][f"teachers/{d}-genre/{s}.npy"]
        had(f"teachers/{d}-genre/{s}.npy", f"embed/vec/t-{t}-{s}.npy", ["train"], h, "teachers")
        p = f"{K}/done-{t}-{s}"
        open(p, "w").write(str(C["vectors"][f"teachers/{d}-genre/{s}.npy"]["rows"]))
        F.append(
            {
                "name": f"snapshots/{SNAP}/rebuild/done-{t}-{s}",
                "to": f"embed/vec/t-{t}-{s}.npy.done",
                "sha256": sha(p),
                "bytes": os.path.getsize(p),
                "stages": ["train"],
                "part": "teachers",
            }
        )
P = json.load(open(f"extra/snapshots/{SNAP}/search-phrases/MANIFEST.json"))["files"]
had(
    "search-phrases/phrases.jsonl",
    "embed/data/phrases.jsonl",
    ["train"],
    P["phrases.jsonl"],
    "phrases",
)
O = json.load(open("own/MANIFEST.json"))["files"]
for n, to in (
    ("transcripts.jsonl", "transcripts/library.jsonl"),
    ("books.json", "embed/vec/books.json"),
    ("split.json", "embed/data/own-split.json"),
):
    had("own-library-transcripts/" + n, to, ["tune", "pack", "score"], O[n])
b = open(f"{REPO}/bar.py").read()
ns = {}
exec(b[b.index("def series_scores") : b.index("import numpy as np\nfrom check64")], ns)
import numpy as np

LIB = lambda t: ns["series_scores"](
    np.load(f"vec/{t}-description.npy"),
    np.load(f"vec/{t}-content.npy"),
    json.load(open("vec/books.json")),
    set(json.load(open("data/own-split.json"))["held"]),
)
R = {r["tag"]: r for r in map(json.loads, open("runs.jsonl"))}
KEYS = (
    "test_seed5_p10",
    "series_near",
    "xdesc",
    "title_en_de_r1",
    "title_en_es_r1",
    "title_en_fr_r1",
    "wiki_match_en_es",
)
st = {k: 100 * R["stock8-float"][k] for k in KEYS} | LIB("stock")
json.dump(st, open(f"{K}/stock-reference.json", "w"), indent=1)
F.append(
    {
        "name": f"snapshots/{SNAP}/rebuild/stock-reference.json",
        "to": "embed/stock-reference.json",
        "sha256": sha(f"{K}/stock-reference.json"),
        "bytes": os.path.getsize(f"{K}/stock-reference.json"),
        "stages": ["score"],
    }
)
bek = "hotchpotch/bekko-embedding-v1-a8m"
T = C["teachers"]
json.dump(
    {
        "made_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "scripts_commit": COMMIT,
        "snapshot": SNAP,
        "model": "models/" + RUN,
        "python": "3.13",
        "base": {"model": bek, "revision": C["student"]["revision"]},
        "teachers": {
            "h06": {
                **T["h06"],
                "command": ["h06", T["h06"]["model"], "fp16", "genre", "{split}", 1000000],
            },
            "q4": {
                **T["q4"],
                "command": ["q4", T["q4"]["model"], "fp16", "genre", "{split}", 1000000, 24000],
            },
        },
        "instruction": C["instruction"],
        "phrase_writer": {
            **json.load(open(f"extra/snapshots/{SNAP}/search-phrases/writer.json")),
            "prompt": open(f"extra/snapshots/{SNAP}/search-phrases/prompt.txt").read(),
            "seed": 3,
        },
        "settings": {
            "train": "--teachers q4,h06 --n 1000000 --bs 256 --lr 0.001 --epochs 10 --final --wx 1 --wa 3 --wself 3 --ws 1 --wq 0.3 --drop data/drop-authors.json --seed 0".split(),
            "tune": [150, 100],
            "tune_seed": 0,
            "tune_pairs": 1,
            "unrounded": ["/layers.1/mlp/Wo/MatMul", "/layers.0/mlp/Wo/MatMul"],
        },
        "permanent_test": {
            "file": "own-library-transcripts/split.json",
            "sha256": O["split.json"]["sha256"],
            "books": len(json.load(open("data/own-split.json"))["held"]),
        },
        "original": {k: round(100 * R[TAG][k], 1) for k in KEYS}
        | {k: round(v, 1) for k, v in LIB(TAG).items()}
        | {"agreement": AGREEMENT},
        "files": F,
    },
    open(f"{K}/SPEC.json", "w"),
    indent=1,
)
print(
    len(F),
    "files",
    round(sum(os.path.getsize(os.path.join(d, x)) for d, _, X in os.walk(K) for x in X) / 1e6),
    "MB in the kit",
)
