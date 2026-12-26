"""A Project Gutenberg text from PGLAF's mirror, one request a second, and passages spread over it."""
import re, time, urllib.error, urllib.request
UA = {"User-Agent": "embedding-research/0.1"}
def fetch(n):
    d = "/".join(str(n)[:-1]) or "0"
    for u in (f"https://gutenberg.pglaf.org/cache/epub/{n}/pg{n}.txt", f"https://gutenberg.pglaf.org/{d}/{n}/{n}-0.txt", f"https://gutenberg.pglaf.org/{d}/{n}/{n}.txt"):
        for i in range(3):
            try:
                time.sleep(1)
                with urllib.request.urlopen(urllib.request.Request(u, headers=UA), timeout=60) as r: b = r.read(20_000_000)
                try: return b.decode("utf-8")
                except UnicodeDecodeError: return b.decode("latin-1")
            except urllib.error.HTTPError as e:
                if e.code == 404: break
                time.sleep(30 * (i + 1))
            except OSError: time.sleep(30 * (i + 1))
def passages(t, k=16, size=500):
    a = re.search(r"\*\*\* ?START OF[^\n]*\n", t); b = re.search(r"\*\*\* ?END OF", t); t = " ".join(t[a.end() if a else 0: b.start() if b else len(t)].split())
    if len(t) < 20000: return None
    out = []
    for i in range(k):
        p = int(len(t) * (0.05 + 0.9 * i / (k - 1))); m = re.search(r"[.!?][\"”’']? (?=\S)", t[p:p + 1500]); p += m.end() if m else 0; out.append(t[p:p + size].rsplit(" ", 1)[0])
    return out
