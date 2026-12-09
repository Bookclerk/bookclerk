#!/usr/bin/env python3
"""Builds the Open Library fixtures for the taste grouping harness.

Steps (each cached in the work folder, so a rerun skips what is done):
  1. fetch   - Open Library works per kind (subjects API) and each work's
               description and subjects. Generic User-Agent, 4 threads.
  2. texts   - format 3 (first 1,200 characters), format 4 cut by the model
               (whole description), format 4 chunked (sentence chunks of at
               most 1,600 characters, each with the title and genre line).
  3. embed   - runs the embedder plugin's `embed` example once per model.
  4. export  - writes <out>/<model>/{v3,t1,t2}.tsv and long.txt in the
               harness's six-field format, int8 hex vectors.

usage: taste_grouping_fixture.py <work dir> <out dir> <embed binary> <models dir> <onnxruntime lib> <model id>...
       taste_grouping_fixture.py fetch-sub <work dir>

With TASTE_FIXTURE_SET=sub the script builds the sub-genre fixture instead:
twenty close kinds (time travel beside dystopias, vampires beside
werewolves, ...), each work in exactly one, format 4 chunked only. It
writes <out>/<model>/sub.tsv and sub-kinds.tsv (work key, kind), since the
harness's genre-word kinds cannot tell sub-genres apart. `fetch-sub` runs
the fetch step alone (no model needed), throttled for Open Library.
"""
import concurrent.futures as cf
import hashlib
import json
import math
import os
import re
import subprocess
import sys
import time
import urllib.request
from typing import Any, Callable

UA = {"User-Agent": "taste-eval/0.1 (research script)"}
# The harness's kinds (taste_eval.rs KINDS) and the words that name them.
KINDS = [
    ("fantasy", ["fantasy"]),
    ("science fiction", ["science fiction", "sci-fi", "space opera"]),
    ("mystery", ["myster", "thriller", "suspense", "crime", "detective"]),
    ("historical fiction", ["historical fiction"]),
    ("war", ["world war", "military", "wwii"]),
    ("memoir", ["biograph", "memoir"]),
    ("romance", ["romance"]),
]
LABEL = {
    "fantasy": "Fantasy",
    "science fiction": "Science Fiction",
    "mystery": "Mystery & Detective",
    "historical fiction": "Historical Fiction",
    "war": "Military & War Fiction",
    "memoir": "Biography & Memoir",
    "romance": "Romance",
}
SUBJECTS = {
    "fantasy": ["fantasy", "fantasy_fiction"],
    "science fiction": ["science_fiction"],
    "mystery": ["mystery_and_detective_stories", "detective_and_mystery_stories"],
    "historical fiction": ["historical_fiction"],
    "war": ["war_stories", "world_war_1939-1945_fiction"],
    "memoir": ["autobiography", "biography"],
    "romance": ["romance", "love_stories"],
}
PER_SUBJECT = 600
WANT_PER_KIND = 420
CHUNK_CHARS = 1600
# Seconds each detail thread waits between requests (Open Library asks
# identified clients to stay near three requests a second).
DETAIL_PAUSE = 0.6
THREADS = 2
WORKS_FILE = "works.json"

# The sub-genre set: close kinds in five families, each its own kind.
# `fetch-sub` always fetches the sub-genre set, whatever the environment says.
SUB = os.environ.get("TASTE_FIXTURE_SET") == "sub" or sys.argv[1:2] == ["fetch-sub"]
if SUB:
    SUB_KINDS = [
        # (kind label, family label, subjects)
        ("Time Travel", "Science Fiction", ["time_travel"]),
        ("Dystopia", "Science Fiction", ["dystopias"]),
        ("Robots & AI", "Science Fiction", ["robots"]),
        ("Alien Contact", "Science Fiction", ["extraterrestrial_beings"]),
        ("Space Opera", "Science Fiction", ["space_opera"]),
        ("Vampires", "Paranormal", ["vampires"]),
        ("Werewolves", "Paranormal", ["werewolves"]),
        ("Witches", "Paranormal", ["witches"]),
        ("Ghost Stories", "Paranormal", ["ghost_stories"]),
        ("Zombies", "Paranormal", ["zombies"]),
        ("Dragons", "Fantasy", ["dragons"]),
        ("Espionage", "Mystery & Thriller", ["spy_stories"]),
        ("Legal Thriller", "Mystery & Thriller", ["legal_stories"]),
        ("Serial Killers", "Mystery & Thriller", ["serial_murderers"]),
        ("Cozy Mystery", "Mystery & Thriller", ["cozy_mystery"]),
        ("Paranormal Romance", "Romance", ["paranormal_romance"]),
        ("Historical Romance", "Romance", ["historical_romance"]),
        ("Westerns", "Adventure", ["western_stories"]),
        ("Pirates", "Adventure", ["pirates"]),
        ("Sea Stories", "Adventure", ["sea_stories"]),
    ]
    SUBJECTS = {kind: subjects for kind, _, subjects in SUB_KINDS}
    FAMILY = {kind: family for kind, family, _ in SUB_KINDS}
    PER_SUBJECT = 1000
    WANT_PER_KIND = 400
    DETAIL_PAUSE = 0.6
    THREADS = 2
    WORKS_FILE = "works-sub.json"


def get(url: str) -> Any:
    for attempt in range(4):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=40) as r:
                return json.load(r)
        except Exception:
            time.sleep(2 + attempt * 3)
    return None


def dump(value: Any, path: str) -> None:
    """Writes JSON to `path` through a temporary file, so a stopped run never leaves half a cache."""
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(value, f)
    os.replace(tmp, path)


# The entities the daemon's `plain_description` decodes, in its order.
ENTITIES = [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", '"'), ("&#39;", "'"), ("&apos;", "'"), ("&amp;", "&")]


def kinds_of(line: str) -> list[str]:
    line = line.lower()
    return [k for k, words in KINDS if any(w in line for w in words)]


def clean(desc: Any) -> str:
    if isinstance(desc, dict):
        desc = desc.get("value")
    if not desc:
        return ""
    desc = desc.replace("\r", "")
    desc = re.split(r"\n-{3,}|\n\*{3,}|\(\[source\]|\nSource:", desc)[0]
    desc = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", desc)
    desc = re.sub(r"<[^>]+>", " ", desc)
    for entity, char in ENTITIES:
        desc = desc.replace(entity, char)
    desc = re.sub(r"\s+", " ", desc).strip()
    return desc


def fetch(work: str) -> list[dict[str, Any]]:
    path = os.path.join(work, WORKS_FILE)
    if os.path.exists(path):
        return json.load(open(path))
    index = path + ".index"
    works: dict[str, dict[str, Any]] = json.load(open(index)) if os.path.exists(index) else {}
    failed = 0
    for kind, subjects in ({} if works else SUBJECTS).items():
        for subject in subjects:
            for offset in range(0, PER_SUBJECT, 200):
                d = get(f"https://openlibrary.org/subjects/{subject}.json?limit=200&offset={offset}")
                if d is None:
                    failed += 1
                for w in (d or {}).get("works", []):
                    k = w["key"]
                    entry = works.setdefault(k, {"key": k, "title": w.get("title", ""),
                                                 "authors": [a["name"] for a in w.get("authors", [])],
                                                 "kinds": []})
                    if kind not in entry["kinds"]:
                        entry["kinds"].append(kind)
                time.sleep(0.5 if not SUB else 1.0)
            print(kind, subject, len(works), file=sys.stderr)
    # A page that never answered would leave the index short for good, so
    # only a complete index is kept for the next run.
    if failed:
        print("subject pages failed", failed, "- index not cached", file=sys.stderr)
    else:
        dump(works, index)
    single = [w for w in works.values() if len(w["kinds"]) == 1]

    def detail(w: dict[str, Any]) -> dict[str, Any]:
        d = get(f"https://openlibrary.org{w['key']}.json") or {}
        time.sleep(DETAIL_PAUSE)
        w["description"] = clean(d.get("description"))
        w["subjects"] = d.get("subjects", [])[:20]
        return w

    if SUB:
        return fetch_sub_details(path, single, detail)
    with cf.ThreadPoolExecutor(THREADS) as ex:
        done = list(ex.map(detail, single))
    out = []
    per = {}
    for w in done:
        kind = w["kinds"][0]
        if len(w["description"]) < 150 or per.get(kind, 0) >= WANT_PER_KIND:
            continue
        others = [s for s in w["subjects"] if not kinds_of(s) and len(s) < 40 and "\t" not in s]
        w["genre"] = "; ".join([LABEL[kind]] + others[:3])
        if kinds_of(w["genre"]) != [kind]:
            continue
        per[kind] = per.get(kind, 0) + 1
        out.append(w)
    dump(out, path)
    print("kept", len(out), per, file=sys.stderr)
    return out


def fetch_sub_details(
    path: str,
    single: list[dict[str, Any]],
    detail: Callable[[dict[str, Any]], dict[str, Any]],
) -> list[dict[str, Any]]:
    """Details for the sub-genre set, a kind at a time until it has enough.

    Asks only for as many works as a kind still needs (with room for the
    ones dropped for a short description), so Open Library sees a few
    thousand requests rather than every work of every subject.
    """
    names = {w.lower() for kind, _, subjects in SUB_KINDS for w in [kind] + [x.replace("_", " ") for x in subjects]}

    def foreign(subject: str) -> bool:
        low = subject.lower()
        return any(name in low for name in names)

    # A run stopped part-way resumes after the last kind it finished.
    out: list[dict[str, Any]] = []
    if os.path.exists(path + ".partial"):
        out = json.load(open(path + ".partial"))
    per: dict[str, int] = {}
    for w in out:
        per[w["kinds"][0]] = per.get(w["kinds"][0], 0) + 1
    finished = set(per)
    for kind, family, _ in SUB_KINDS:
        if kind in finished:
            continue
        works = sorted((w for w in single if w["kinds"] == [kind]), key=lambda w: w["key"])
        at = 0
        while per.get(kind, 0) < WANT_PER_KIND and at < len(works):
            need = WANT_PER_KIND - per.get(kind, 0)
            batch = works[at:at + need * 2]
            at += len(batch)
            with cf.ThreadPoolExecutor(THREADS) as ex:
                done = list(ex.map(detail, batch))
            for w in done:
                if len(w["description"]) < 150 or per.get(kind, 0) >= WANT_PER_KIND:
                    continue
                others = [x for x in w["subjects"] if not foreign(x) and len(x) < 40 and "\t" not in x]
                w["genre"] = "; ".join([family, kind] + others[:2])
                per[kind] = per.get(kind, 0) + 1
                out.append(w)
        print("kind", kind, per.get(kind, 0), "of", len(works), file=sys.stderr)
        dump(out, path + ".partial")
    dump(out, path)
    print("kept", len(out), per, file=sys.stderr)
    return out


CHUNK_MOST = 16


def chunks(desc: str) -> list[str]:
    """Pieces of a description, cut as `description_chunks` in embed.rs cuts.

    Whole sentences while they fit in CHUNK_CHARS; a longer sentence is cut
    at a space in the piece's second half, else at the length; at most
    CHUNK_MOST pieces.
    """
    sentences = [x for x in re.split(r"(?<=[.!?]) ", desc) if x.strip()]
    parts: list[str] = []
    cur = ""
    for sentence in sentences:
        rest = sentence.strip()
        while rest and len(parts) < CHUNK_MOST:
            joined = len(rest) if not cur else len(cur) + 1 + len(rest)
            if joined <= CHUNK_CHARS:
                cur = rest if not cur else cur + " " + rest
                break
            if cur:
                parts.append(cur)
                cur = ""
                continue
            cut = rest[:CHUNK_CHARS].rfind(" ")
            if cut < CHUNK_CHARS // 2:
                cut = min(CHUNK_CHARS, len(rest))
            parts.append(rest[:cut].rstrip())
            rest = rest[cut:].lstrip()
        if len(parts) >= CHUNK_MOST:
            break
    if cur and len(parts) < CHUNK_MOST:
        parts.append(cur)
    return parts[:CHUNK_MOST] or [""]


def unit(v: list[float]) -> list[float]:
    n = math.sqrt(sum(x * x for x in v))
    return [x / n for x in v] if n > 0 else v


def add(a: list[float], b: list[float]) -> list[float]:
    return [x + y for x, y in zip(a, b)]


def hexed(v: list[float]) -> str:
    m = max(abs(x) for x in v) or 1.0
    return "".join("%02x" % (round(x / m * 127) & 0xFF) for x in v)


def main() -> None:
    if sys.argv[1:2] == ["fetch-sub"]:
        os.makedirs(sys.argv[2], exist_ok=True)
        fetch(sys.argv[2])
        return
    work, out, binary, models, ort, *model_ids = sys.argv[1:]
    os.makedirs(work, exist_ok=True)
    books = fetch(work)
    texts = []
    index = {}

    def want(t: str) -> int:
        if t not in index:
            index[t] = len(texts)
            texts.append(t)
        return index[t]

    plan = []
    for b in books:
        head = b["title"].strip() + "\n" + b["genre"]
        desc = b["description"]
        entry = {"t2": [want(head + "\n" + c) for c in chunks(desc)], "kind": want(b["genre"])}
        if not SUB:
            entry["v3"] = [want(head + "\n" + desc[:1200])]
            entry["t1"] = [want(head + "\n" + desc)]
        plan.append(entry)
    print("texts", len(texts), file=sys.stderr)
    digest = hashlib.sha256(json.dumps(texts).encode()).hexdigest()
    for model in model_ids:
        # The cache is keyed by the texts it embedded, so a changed fixture
        # or chunking rule embeds again instead of reusing stale vectors.
        cache = os.path.join(work, f"vectors-{'sub-' if SUB else ''}{model}.json")
        cached = json.load(open(cache)) if os.path.exists(cache) else {}
        if cached.get("digest") != digest:
            payload = json.dumps([{"text": t, "query": False} for t in texts])
            started = time.time()
            res = subprocess.run([binary, models, ort, model], input=payload.encode(),
                                 capture_output=True, check=True)
            cached = {"digest": digest, "vectors": json.loads(res.stdout)["vectors"]}
            dump(cached, cache)
            print(model, "embedded in", round(time.time() - started), "s", file=sys.stderr)
        vectors = cached["vectors"]
        folder = os.path.join(out, model)
        os.makedirs(folder, exist_ok=True)
        if SUB:
            with open(os.path.join(folder, "sub-kinds.tsv"), "w") as f:
                for b in books:
                    f.write(f"{b['key']}\t{b['kinds'][0]}\n")
        for fmt in ("t2",) if SUB else ("v3", "t1", "t2"):
            name = "sub" if SUB else fmt
            with open(os.path.join(folder, f"{name}.tsv"), "w") as f:
                for b, p in zip(books, plan):
                    text = unit([sum(xs) / len(p[fmt]) for xs in zip(*(unit(vectors[i]) for i in p[fmt]))])
                    v = unit(add(text, unit(vectors[p["kind"]])))
                    title = b["title"].replace("\t", " ").replace("\n", " ")
                    authors = ", ".join(b["authors"]).replace("\t", " ")
                    f.write(f"work\t{b['key']}\t{title}\t{authors}\t{b['genre']}\t{hexed(v)}\n")
        with open(os.path.join(folder, "long.txt"), "w") as f:
            for b in books:
                if len(b["description"]) > 1200:
                    f.write(b["key"] + "\n")
        lens = sorted(len(b["description"]) for b in books)
        print(model, "books", len(books), "median desc", lens[len(lens) // 2],
              "long", sum(1 for x in lens if x > 1200), file=sys.stderr)


if __name__ == "__main__":
    main()
