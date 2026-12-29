"""The search phrases with their prompt and writer, ready for upload.py send-extra: phrases_bundle.py <snapshot> <commit of these scripts>.

Copies data/phrases.jsonl, data/phrases-dev.jsonl and llm.py into extra/snapshots/<snapshot>/search-phrases/, with the
prompt, the writer's pins and a manifest. CHAT_MODEL and CHAT_MODEL_REVISION name the chat model that wrote them, and
LLAMA_CPP_BUILD the llama.cpp build. No transcript text. Copies, never moves."""

import ast, hashlib, json, os, shutil, sys, time

SNAP, COMMIT = sys.argv[1:3]
os.umask(0o077)
P = f"extra/snapshots/{SNAP}/search-phrases"
os.makedirs(P, exist_ok=True)
HERE = os.path.dirname(os.path.abspath(__file__))


def sha(p):
    """SHA-256 of a file, in hex."""
    return hashlib.sha256(open(p, "rb").read()).hexdigest()


for n in ("phrases.jsonl", "phrases-dev.jsonl"):
    shutil.copyfile(f"data/{n}", f"{P}/{n}")
shutil.copyfile(f"{HERE}/llm.py", f"{P}/llm.py")
prompt = next(
    ast.literal_eval(x.value)
    for x in ast.parse(open(f"{HERE}/llm.py").read()).body
    if isinstance(x, ast.Assign) and getattr(x.targets[0], "id", "") == "P"
)
open(f"{P}/prompt.txt", "w").write(prompt)
json.dump(
    {
        "model": os.environ["CHAT_MODEL"],
        "revision": os.environ["CHAT_MODEL_REVISION"],
        "runtime": "llama.cpp " + os.environ["LLAMA_CPP_BUILD"],
        "temperature": 0.9,
        "top_p": 0.95,
        "max_tokens": 90,
        "note": "phrases-dev.jsonl is a test and is never trained on",
    },
    open(f"{P}/writer.json", "w"),
    indent=1,
)
json.dump(
    {
        "made_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "scripts_commit": COMMIT,
        "books": sum(1 for _ in open(f"{P}/phrases.jsonl")),
        "test_books": sum(1 for _ in open(f"{P}/phrases-dev.jsonl")),
        "files": {
            n: {"bytes": os.path.getsize(f"{P}/{n}"), "sha256": sha(f"{P}/{n}")}
            for n in sorted(os.listdir(P))
            if n != "MANIFEST.json"
        },
    },
    open(f"{P}/MANIFEST.json", "w"),
    indent=1,
)
print(P, {n: os.path.getsize(f"{P}/{n}") for n in sorted(os.listdir(P))})
