"""The owner's transcripts and their permanent split, ready for upload.py send-own: own/ with a manifest. Mode 600.

transcripts.jsonl is the transcription's own output; books.json holds the authors, series, tags and store descriptions the
training step reads; split.json lists the books held out for good. Private: never distributed, committed or printed."""

import hashlib, json, os, shutil, time

os.umask(0o077)
os.makedirs("own", exist_ok=True)
F = {}
for a, b in (
    ("../transcripts/library.jsonl", "transcripts.jsonl"),
    ("vec/books.json", "books.json"),
    ("data/own-split.json", "split.json"),
):
    if os.path.exists("own/" + b):
        os.remove("own/" + b)
    shutil.copyfile(a, "own/" + b)
    F[b] = {
        "bytes": os.path.getsize("own/" + b),
        "sha256": hashlib.sha256(open("own/" + b, "rb").read()).hexdigest(),
    }
s = json.load(open("own/split.json"))
json.dump(
    {
        "made_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "note": "private; train only on split.json's train list; its held list is a permanent test and is never trained on",
        "books": s["books"],
        "held_out": s["held"],
        "files": F,
    },
    open("own/MANIFEST.json", "w"),
    indent=1,
)
print({k: v["bytes"] for k, v in F.items()}, "held out", len(s["held"]))
