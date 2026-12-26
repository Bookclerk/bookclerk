"""Text written by a local chat model (Gemma 4 12B, 4-bit, Apache 2.0): llm.py phrases|translate <books> [held-out books]

Runs in venv-llm. `phrases`: three short things a patron might type to find a book like this one, without title or
names; data/phrases.jsonl, and data/phrases-dev.jsonl from val.jsonl, whose authors no run trains on. `translate`: English
descriptions in one of the catalog's larger other languages; data/translated.jsonl. Resumable by chunks; prints speed."""
import collections, itertools, json, os, random, re, sys, time
os.environ.setdefault("HF_HUB_OFFLINE", "1")
from vllm import LLM, SamplingParams
what, n, nd = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 0
LANGS = {"ger": "German", "spa": "Spanish", "fre": "French", "ita": "Italian", "por": "Portuguese", "dut": "Dutch", "pol": "Polish", "rus": "Russian", "swe": "Swedish", "jpn": "Japanese", "chi": "Chinese", "ara": "Arabic", "ind": "Indonesian", "hin": "Hindi", "tur": "Turkish", "cze": "Czech"}
DROP = set(json.load(open("data/drop-authors.json")))
def books(f, m, low):
    X = []
    for i, l in enumerate(itertools.islice(open(f), 100000)):  # the rows every trial run trains on
        d = json.loads(l)
        if d["lang"] == "eng" and low <= d["chars"] <= 1600 and not DROP & set(d["authors"]): X.append({"i": i, "title": d["title"], "text": d["text"], "g": d["authors"][0], "work": d["id"]})
    return random.Random(11).sample(X, min(m, len(X)))
P = """You help a library test its search. Below is a book's description. Write three different things a reader might type into a search box when they want a book like this one, without knowing that this book exists.

- One about the mood or feeling, one about the setting or situation, one about the theme or kind of story.
- 3 to 12 words each, in plain everyday words, the way people really type. No quotation marks, no full sentences needed.
- Never use the title, an author, or the name of a character, place in the story, series or publisher.

Answer with the three lines only.

Description:
{}"""
T = "Translate this book description into {}. Keep names as they are. Answer with the translation only.\n\n{}"
llm = LLM("google/gemma-4-12B-it-qat-w4a16-ct", max_model_len=2048, gpu_memory_utilization=float(os.environ.get("GPU_SHARE", "0.88")), limit_mm_per_prompt={"image": 0, "audio": 0}, max_num_seqs=96, seed=3)
def ask(prompts, sp): return [o.outputs[0].text.strip() for o in llm.chat([[{"role": "user", "content": p}] for p in prompts], sp, use_tqdm=False, chat_template_kwargs={"enable_thinking": False})]
norm = lambda s: " ".join(re.findall(r"\w+", s.lower())); c = collections.Counter()
def phrases(d, a):
    t, src = norm(d["title"].split(":")[0]), d["text"].split("\n", 1)[-1]; caps = {w.lower() for w in re.findall(r"(?<=[a-z,;] )[A-Z][a-z]{2,}", src)}; out = []
    for l in a.splitlines():
        l = re.sub(r"^\s*(?:[-*•]|\d+[.)])\s*", "", l).strip(' "“”*'); w = l.split()
        if not 3 <= len(w) <= 14: c["wrong length"] += bool(w); continue
        if len(t) > 4 and t in norm(l): c["has the title"] += 1; continue
        if any(x[0].isupper() and x.strip(".,'’s").lower() in caps for x in w[1:]): c["has a name"] += 1; continue
        out.append(l)
    return out[:3]
def run(X, out, sp):
    done = {json.loads(l)["work"] for l in open(out)} if os.path.exists(out) else set(); X = [d for d in X if d["work"] not in done]; t0 = time.time(); k = 0
    with open(out, "a") as o:
        for i in range(0, len(X), 960):
            Y = X[i:i + 960]
            if what == "phrases":
                for d, a in zip(Y, ask([P.format(d["text"].split("\n", 1)[-1]) for d in Y], sp)):
                    p = phrases(d, a); k += len(p); c["books"] += 1; c["phrases"] += len(p)
                    if p: o.write(json.dumps({**d, "phrases": p}, ensure_ascii=False) + "\n")
            else:
                r = random.Random(i + 5); L = [r.choice(list(LANGS)) for _ in Y]
                for d, l, a in zip(Y, L, ask([T.format(LANGS[l], d["text"]) for d, l in zip(Y, L)], sp)):
                    c["books"] += 1; k += 1
                    if not 0.2 < len(a) / len(d["text"]) < 3: c["odd length"] += 1; continue
                    o.write(json.dumps({**d, "to": l, "translated": a}, ensure_ascii=False) + "\n")
            o.flush(); print(out, i + len(Y), f"{k / (time.time() - t0) * 3600:.0f} an hour", dict(c), flush=True)
if what == "phrases":
    sp = SamplingParams(temperature=0.9, top_p=0.95, max_tokens=90)
    if nd: run(books("data/val.jsonl", nd, 300), "data/phrases-dev.jsonl", sp)
    run(books("data/train.jsonl", n, 250), "data/phrases.jsonl", sp)
else: run(books("data/train.jsonl", n, 200), "data/translated.jsonl", SamplingParams(temperature=0.0, max_tokens=900))
print("LLM-DONE", what, flush=True)
