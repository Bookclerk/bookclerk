"""CUDA helpers for the GPU phase: loading, embedding and scoring. The text recipe and score() stay in common.py."""

import gc, json, os, subprocess, sys, time, numpy as np, torch
from common import *

HERE = os.path.dirname(os.path.abspath(__file__))
BUSY = 75  # exit code: another program wants the GPU; run.sh waits and starts the step again
INSTRS = {
    "enjoy": INSTR,
    "genre": "Instruct: Given a book description, find books of the same genre\nQuery: ",
    "themes": "Instruct: Given a book, find books with similar themes, tone and genre\nQuery: ",
}


def guard(limit=3200):
    """Leaves the process when programs other than this one hold more than `limit` MiB of GPU memory."""
    used = int(
        subprocess.check_output(
            ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"]
        ).split()[0]
    )
    apps = subprocess.check_output(
        ["nvidia-smi", "--query-compute-apps=pid,used_memory", "--format=csv,noheader,nounits"],
        text=True,
    )
    mine = 0
    for l in apps.splitlines():
        pid, mib = [x.strip() for x in l.split(",")]
        if pid == str(os.getpid()) and mib.isdigit():
            mine = int(mib)
    if used - mine > limit:
        print("GPU busy: others hold", used - mine, "MiB", flush=True)
        sys.exit(BUSY)


def load_gpu(name, quant="fp16", rev=None, max_len=512):
    kw = {"dtype": {"fp32": torch.float32, "fp16": torch.float16}.get(quant, torch.bfloat16)}
    if quant in ("4bit", "8bit"):
        from transformers import BitsAndBytesConfig

        kw["device_map"] = {"": 0}
        kw["quantization_config"] = (
            BitsAndBytesConfig(load_in_8bit=True)
            if quant == "8bit"
            else BitsAndBytesConfig(
                load_in_4bit=True, bnb_4bit_quant_type="nf4", bnb_4bit_compute_dtype=torch.bfloat16
            )
        )
    m = SentenceTransformer(name, revision=rev, device="cuda", model_kwargs=kw)
    m.max_seq_length = max_len
    return m


def batches(texts, budget, cap=256):
    """Index batches, longest first, of about `budget` characters after padding."""
    order = np.argsort([-len(t) for t in texts], kind="stable")
    i = 0
    while i < len(order):
        n = max(1, min(cap, budget // (len(texts[order[i]]) + 120)))
        yield order[i : i + n]
        i += n


def embed_gpu(m, texts, prompt=None, budget=48000):
    out = None
    with torch.inference_mode():
        for idx in batches(texts, budget):
            v = (
                m.encode(
                    [texts[j] for j in idx],
                    prompt=prompt,
                    batch_size=len(idx),
                    normalize_embeddings=True,
                    convert_to_tensor=True,
                )
                .float()
                .cpu()
                .numpy()
            )
            if out is None:
                out = np.zeros((len(texts), v.shape[1]), np.float32)
            out[idx] = v
    if not np.isfinite(out).all():
        raise SystemExit("not finite: " + str(int((~np.isfinite(out).all(1)).sum())) + " rows")
    return out / np.linalg.norm(out, axis=1, keepdims=True)


def block_same_author(S, au):
    idx = {}
    for i, s in enumerate(au):
        for x in s:
            idx.setdefault(x, []).append(i)
    for g in idx.values():
        S[np.ix_(g, g)] = -9
    np.fill_diagonal(S, -9)
    return S


def p10(S, lab, labc=None):
    T = np.argsort(-S, 1)[:, :10]
    return round(float(np.mean((lab if labc is None else labc)[T] == lab[:, None])), 4)


DEV = json.load(open(os.path.join(HERE, "dev.json")))


def dev_score(S):
    return p10(
        block_same_author(S.copy(), [x["authors"] for x in DEV]),
        np.array([x["label"] for x in DEV]),
    )


WIKI = [w for w in json.load(open(os.path.join(HERE, "wiki_ml.json"))) if w.get("desc")]
WT = [
    (i, l, text(w["titles"][l], w["desc"][l]))
    for i, w in enumerate(WIKI)
    for l in ("en", "es", "fr", "de")
    if l in w["desc"]
]


def wiki_texts():
    return [t for _, _, t in WT]


def wiki_score(V):
    """Four-language test on Wikipedia intros. Same work and same author never count as a hit or a miss.

    <l>: same-genre precision at 10 inside one language; en_de, en_es: English queries, answers in the
    other language; match_en_es: the nearest Spanish text is the same work."""
    lab = np.array([WIKI[i]["label"] for i, _, _ in WT])
    lang = np.array([l for _, l, _ in WT])
    work = np.array([i for i, _, _ in WT])
    S = V @ V.T
    S2 = block_same_author(S.copy(), [[f"w{i}"] + WIKI[i].get("authors", []) for i, _, _ in WT])
    r = {}
    for l in ("en", "es", "fr", "de"):
        k = lang == l
        r["wiki_" + l] = p10(S2[np.ix_(k, k)], lab[k])
    e = lang == "en"
    for l in ("de", "es"):
        k = lang == l
        r["wiki_en_" + l] = p10(S2[np.ix_(e, k)], lab[e], lab[k])
    k = lang == "es"
    both = np.isin(work, work[k]) & e
    r["wiki_match_en_es"] = round(
        float(np.mean(work[k][np.argmax(S[np.ix_(both, k)], 1)] == work[both])), 4
    )
    return r
