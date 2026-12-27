"""The library's descriptions, without their titles, in German: own_translate.py. Astraeus only; own-chat.sh must be running.

Writes own/german.jsonl (resumable). Prints counts, never text."""
import json, os, re, time, urllib.request
from concurrent.futures import ThreadPoolExecutor
B = json.load(open("vec/books.json")); O = "own/german.jsonl"; done = {json.loads(l)["item"] for l in open(O)} if os.path.exists(O) else set(); os.umask(0o077); out = open(O, "a"); t0 = time.time(); bad = 0
def one(b):
    t = b["text"].split("\n", 1)[-1][:4000]; q = "Translate this audiobook description into natural German. Keep names of people and places. Answer with the translation only.\n\n" + t
    r = urllib.request.Request("http://127.0.0.1:18080/v1/chat/completions", json.dumps({"messages": [{"role": "user", "content": q}], "temperature": 0, "max_tokens": 1500, "chat_template_kwargs": {"enable_thinking": False}}).encode(), {"Content-Type": "application/json"})
    c = json.load(urllib.request.urlopen(r, timeout=600))["choices"][0]; g = c["message"]["content"].strip(); w = re.findall(r"\w+", g.lower())
    return b["item"], g, c["finish_reason"] == "stop" and 0.6 < len(g) / max(1, len(t)) < 2 and sum(x in {"der", "die", "das", "und", "ein", "eine", "ist", "zu", "in", "den", "mit"} for x in w) > 0.06 * len(w)
with ThreadPoolExecutor(3) as P:
    for n, (i, g, ok) in enumerate(P.map(one, [b for b in B if b["item"] not in done]), 1):
        bad += not ok
        if ok: out.write(json.dumps({"item": i, "text": g}) + "\n"); out.flush()
        if n % 50 == 0: print(n, "refused", bad, "%.0fs" % (time.time() - t0), flush=True)
print("GERMAN-DONE", len(done) + n - bad, "refused", bad)
