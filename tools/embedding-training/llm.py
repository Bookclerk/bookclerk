"""Text written by a local chat model (Gemma 4 12B, 4-bit, Apache 2.0): llm.py phrases|translate|blurbs <books> [held-out books]

Needs chat-server.sh running. `phrases`: three short things a patron might type to find a book like this one, without title or
names; data/phrases.jsonl, and data/phrases-dev.jsonl from val.jsonl, whose authors no run trains on. `translate`: English
descriptions in one of the catalog's larger other languages; data/translated.jsonl. `blurbs`: a store-style
description and one sentence of Gutenberg books, from every other sampled passage; data/blurbs.jsonl. Resumable by chunks."""

import collections, concurrent.futures, itertools, json, os, random, re, sys, time, urllib.error, urllib.request

what, n, nd = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 0
LANGS = {
    "ger": "German",
    "spa": "Spanish",
    "fre": "French",
    "ita": "Italian",
    "por": "Portuguese",
    "dut": "Dutch",
    "pol": "Polish",
    "rus": "Russian",
    "swe": "Swedish",
    "jpn": "Japanese",
    "chi": "Chinese",
    "ara": "Arabic",
    "ind": "Indonesian",
    "hin": "Hindi",
    "tur": "Turkish",
    "cze": "Czech",
}
DROP = set(json.load(open("data/drop-authors.json")))


def books(f, m, low):
    X = []
    for i, l in enumerate(itertools.islice(open(f), 100000)):  # the rows every trial run trains on
        d = json.loads(l)
        if d["lang"] == "eng" and low <= d["chars"] <= 1600 and not DROP & set(d["authors"]):
            X.append(
                {
                    "i": i,
                    "title": d["title"],
                    "text": d["text"],
                    "g": d["authors"][0],
                    "work": d["id"],
                }
            )
    return random.Random(11).sample(X, min(m, len(X)))


P = """You help a library test its search. Below is a book's description. Write three different things a reader might type into a search box when they want a book like this one, without knowing that this book exists.

- One about the mood or feeling, one about the setting or situation, one about the theme or kind of story.
- 3 to 12 words each, in plain everyday words, the way people really type. No quotation marks, no full sentences needed.
- Never use the title, an author, or the name of a character, place in the story, series or publisher.

Answer with the three lines only.

Description:
{}"""
T = "Translate this book description into {}. Keep names as they are. Answer with the translation only.\n\n{}"


CHAT = "http://%s:%s/v1/chat/completions" % (
    os.environ.get("CHAT_HOST", "127.0.0.1"),
    os.environ.get("CHAT_PORT", "18080"),
)


def one(p, t, m):  # chat-server.sh serves the model, by default to this machine only
    d = {
        "messages": [{"role": "user", "content": p}],
        "temperature": t,
        "top_p": 0.95,
        "max_tokens": m,
        "seed": 3,
        "chat_template_kwargs": {"enable_thinking": False},
    }
    for k in range(4):
        try:
            with urllib.request.urlopen(
                urllib.request.Request(
                    CHAT,
                    json.dumps(d).encode(),
                    {"Content-Type": "application/json"},
                ),
                timeout=600,
            ) as r:
                return json.load(r)["choices"][0]["message"]["content"].strip()
        except urllib.error.HTTPError as e:
            if e.code == 400:
                return ""  # longer than a slot; counted as the wrong shape
            last = e
            time.sleep(5 * (k + 1))
        except OSError as e:
            last = e
            time.sleep(5 * (k + 1))
    raise SystemExit(f"the chat server does not answer: {last}")


pool = concurrent.futures.ThreadPoolExecutor(int(os.environ.get("SEQS", "8")))


def ask(prompts, sp):
    return list(pool.map(lambda p: one(p, *sp), prompts))


def SamplingParams(temperature, max_tokens, top_p=0.95):
    return temperature, max_tokens


BL = """Below are eight short passages from different parts of one book. Write the description that a modern online bookshop or audiobook store would show for this book.

First line: one sentence that says what the book is about, 15 to 30 words.
Then an empty line, then the description: one paragraph of 80 to 150 words.

- Say what kind of book it is, who or what it is about, the setting, and what makes a reader want it. Write in fresh words; do not copy phrases from the passages.
- If the passages do not show something, leave it out. Do not guess the ending.
- Do not give the title or the author, and do not mention passages, excerpts or a public domain.
- Write in {}.

Passages:
{}"""
norm = lambda s: " ".join(re.findall(r"\w+", s.lower()))
c = collections.Counter()


def phrases(d, a):
    t, src = norm(d["title"].split(":")[0]), d["text"].split("\n", 1)[-1]
    caps = {w.lower() for w in re.findall(r"(?<=[a-z,;] )[A-Z][a-z]{2,}", src)}
    out = []
    for l in a.splitlines():
        l = re.sub(r"^\s*(?:[-*•]|\d+[.)])\s*", "", l).strip(' "“”*')
        w = l.split()
        if not 3 <= len(w) <= 14:
            c["wrong length"] += bool(w)
            continue
        if len(t) > 4 and t in norm(l):
            c["has the title"] += 1
            continue
        if any(x[0].isupper() and x.strip(".,'’s").lower() in caps for x in w[1:]):
            c["has a name"] += 1
            continue
        out.append(l)
    return out[:3]


def run(X, out, sp):
    done = {json.loads(l)["work"] for l in open(out)} if os.path.exists(out) else set()
    X = [d for d in X if d["work"] not in done]
    t0 = time.time()
    k = 0
    with open(out, "a") as o:
        for i in range(0, len(X), 320):
            Y = X[i : i + 320]
            if what == "phrases":
                for d, a in zip(Y, ask([P.format(d["text"].split("\n", 1)[-1]) for d in Y], sp)):
                    p = phrases(d, a)
                    k += len(p)
                    c["books"] += 1
                    c["phrases"] += len(p)
                    if p:
                        o.write(json.dumps({**d, "phrases": p}, ensure_ascii=False) + "\n")
            else:
                r = random.Random(i + 5)
                L = [r.choice(list(LANGS)) for _ in Y]
                for d, l, a in zip(
                    Y, L, ask([T.format(LANGS[l], d["text"]) for d, l in zip(Y, L)], sp)
                ):
                    c["books"] += 1
                    k += 1
                    if not 0.2 < len(a) / len(d["text"]) < 3:
                        c["odd length"] += 1
                        continue
                    o.write(json.dumps({**d, "to": l, "translated": a}, ensure_ascii=False) + "\n")
            o.flush()
            print(
                out, i + len(Y), f"{k / (time.time() - t0) * 3600:.0f} an hour", dict(c), flush=True
            )


def blurbs():
    H = set(json.load(open("data/held.json")))
    X = {
        d["gutenberg"]: d
        for f in ("data/pg_passages.jsonl", "data/own_passages.jsonl")
        for d in map(json.loads, open(f))
        if d["passages"] and not DROP & set(d["authors"])
    }
    done = (
        {json.loads(l)["gutenberg"] for l in open("data/blurbs.jsonl")}
        if os.path.exists("data/blurbs.jsonl")
        else set()
    )
    r = random.Random(8)
    T = sorted(
        X, key=lambda g: (not X[g]["text"], r.random())
    )  # books with a real description first
    Q = [
        g for g in [g for g in T if g in H][:nd] + [g for g in T if g not in H][:n] if g not in done
    ]
    t0 = time.time()
    k = 0
    print("blurbs to write", len(Q), flush=True)
    with open("data/blurbs.jsonl", "a") as o:
        for i in range(0, len(Q), 160):
            Y = [X[g] for g in Q[i : i + 160]]
            L = [
                {"en": "English", "eng": "English"}.get(
                    d["lang"],
                    d["lang"]
                    if d["lang"] and len(d["lang"]) > 3
                    else "the language of the passages",
                )
                for d in Y
            ]
            for d, a in zip(
                Y,
                ask(
                    [
                        BL.format(
                            l,
                            "\n\n".join(
                                p[: 600 if l == "English" else 400] for p in d["passages"][::2]
                            ),
                        )
                        for d, l in zip(Y, L)
                    ],
                    SamplingParams(temperature=0.7, top_p=0.95, max_tokens=420),
                ),
            ):
                p = [x.strip(" *#") for x in a.split("\n") if x.strip(" *#-")]
                t = norm(d["title"].split(":")[0].split(";")[0])
                c["books"] += 1
                if (
                    len(p) < 2
                    or not 40 <= len(" ".join(p[1:]).split()) <= 220
                    or not 8 <= len(p[0].split()) <= 45
                ):
                    c["wrong shape"] += 1
                    continue
                if len(t) > 6 and t in norm(a):
                    c["has the title"] += 1
                    continue
                k += 1
                o.write(
                    json.dumps(
                        {
                            "gutenberg": d["gutenberg"],
                            "authors": d["authors"],
                            "held": d["gutenberg"] in H,
                            "line": p[0],
                            "blurb": " ".join(p[1:]),
                        },
                        ensure_ascii=False,
                    )
                    + "\n"
                )
            o.flush()
            print(
                "blurbs",
                i + len(Y),
                f"{k / (time.time() - t0) * 3600:.0f} an hour",
                dict(c),
                flush=True,
            )


if what == "blurbs":
    blurbs()
elif what == "phrases":
    sp = SamplingParams(temperature=0.9, top_p=0.95, max_tokens=90)
    if nd:
        run(books("data/val.jsonl", nd, 300), "data/phrases-dev.jsonl", sp)
    run(books("data/train.jsonl", n, 250), "data/phrases.jsonl", sp)
else:
    run(
        books("data/train.jsonl", n, 200),
        "data/translated.jsonl",
        SamplingParams(temperature=0.0, max_tokens=900),
    )
print("LLM-DONE", what, flush=True)
