"""Student training on the GPU: the loss (teacher similarity at 384 and 128 numbers, short/long pair)
over data/train.jsonl, with one or more teachers averaged as similarity matrices, and Wikidata genres as an
optional graded target on a batch of their own (few works have them). Results go to runs.jsonl."""

import argparse, collections, re, torch.nn.functional as F
from gpu import *

p = argparse.ArgumentParser()
A = p.add_argument
A("--tag", required=True)
A("--teachers", default="")
A("--wt", type=float, default=1.0)
A("--wp", type=float, default=0.3)
A("--wg", type=float, default=0.0)
A("--gbs", type=int, default=128)
A("--tt", type=float, default=0.03)
A("--ts", type=float, default=0.05)
A("--lr", type=float, default=1e-4)
A("--epochs", type=int, default=3)
A("--bs", type=int, default=256)
A("--n", type=int, default=0)
A("--maxlen", type=int, default=320)
A("--final", action="store_true", help="also score the test sets")
A("--init", default="")
A("--seed", type=int, default=0)
A("--wa", type=float, default=0.0, help="anchor to stock Bekko on general text")
A("--wx", type=float, default=0.0, help="translation pairs")
A("--bal", action="store_true", help="half of each batch not English")
A("--xbs", type=int, default=128)
A(
    "--group",
    type=float,
    default=0.0,
    help="share of each batch made of groups of four books by one author",
)
A("--wself", type=float, default=0.0, help="anchor to stock Bekko on the book texts themselves")
A("--wo", type=float, default=0.0, help="a description against its own book's passages")
A("--wpp", type=float, default=0.0, help="passages of one book against each other")
A("--own", default="data/pg_passages.jsonl", help="files with passages, comma separated")
A("--obs", type=int, default=48)
A("--ws", type=float, default=0.0, help="two different descriptions of one work against each other")
A("--second", default="data/second.jsonl")
A("--held", default="", help="Gutenberg numbers kept out of the own-text goals")
A(
    "--blurbs",
    default="",
    help="generated blurbs, used in half of the --wo draws and against the real descriptions",
)
A("--wq", type=float, default=0.0, help="a search phrase against its book")
A("--phrases", default="data/phrases.jsonl")
A("--wt2", type=float, default=0.0, help="a book against a few of its subject tags")
A("--ckpt", action="store_true", help="recompute instead of keeping activations")
A("--pairs", default="data/pairs.jsonl", help="translation pairs to train on")
A("--drop", default="", help="JSON list of author ids whose books, and pairs, are not trained on")
a = p.parse_args()
torch.manual_seed(a.seed)
np.random.seed(a.seed)
guard()
st = SentenceTransformer(
    BEKKO[0], revision=BEKKO[1], device="cuda", model_kwargs={"dtype": torch.float32}
)
tok, net = st.tokenizer, st[0].auto_model
if a.init:
    net.load_state_dict(torch.load(a.init, map_location="cuda"))
for q in net.embeddings.parameters():
    q.requires_grad = False
if a.bs > 256 or a.ckpt:
    net.gradient_checkpointing_enable()


def enc(texts, maxlen=512):
    b = tok(texts, padding=True, truncation=True, max_length=maxlen, return_tensors="pt").to("cuda")
    with torch.autocast("cuda", torch.bfloat16):
        h = net(**b).last_hidden_state
    m = b["attention_mask"].unsqueeze(-1).float()
    return F.normalize((h.float() * m).sum(1) / m.sum(1), dim=-1)


def enc_batch(texts, maxlen, chunk=128):
    """A training batch in chunks of like length, so short texts are not padded to the longest; same vectors, less memory."""
    order = np.argsort([len(t) for t in texts], kind="stable")
    E = torch.cat(
        [enc([texts[j] for j in order[i : i + chunk]], maxlen) for i in range(0, len(order), chunk)]
    )
    return E[torch.from_numpy(np.argsort(order)).cuda()]


def embed_all(T):
    net.eval()
    out = np.zeros((len(T), 384), np.float32)
    with torch.inference_mode():
        for idx in batches(T, 160000):
            out[idx] = enc([T[j] for j in idx]).cpu().numpy()
    return out


def kl(S, Tm, ts, tt):
    eye = torch.eye(len(S), dtype=torch.bool, device=S.device)
    return F.kl_div(
        F.log_softmax((S / ts).masked_fill(eye, -1e4), 1),
        F.softmax((Tm / tt).masked_fill(eye, -1e4), 1),
        reduction="batchmean",
    )


def distil(E, Tm, tt):
    return (
        sum(
            kl(Ed @ Ed.T, Tm, a.ts, tt)
            for Ed in (F.normalize(E[:, :d], dim=-1) for d in (384, 128))
        )
        / 2
    )


def both(V, f):
    return f(V), f(V[:, :128] / np.linalg.norm(V[:, :128], axis=1, keepdims=True))


def pair_dev():
    """Held-out catalog pairs: how often the other language's title, or description, is the nearest of all."""
    r = {}
    X = [json.loads(l) for l in open("data/pairs-dev.jsonl")]
    if os.path.exists(
        "data/series-dev.jsonl"
    ):  # nearest book of the same Wikidata series, among books of series only
        Z = [json.loads(l) for l in open("data/series-dev.jsonl")]
        V = embed_all([z["text"] for z in Z])
        S = V @ V.T
        np.fill_diagonal(S, -9)
        r["series_near"] = round(
            float(
                np.mean(
                    [
                        bool(set(Z[i]["series"]) & set(Z[j]["series"]))
                        for i, j in enumerate(S.argmax(1))
                    ]
                )
            ),
            4,
        )
    if os.path.exists(
        "data/second-dev.jsonl"
    ):  # another description of the same work, among one a work
        Y = list({x["work"]: x for x in map(json.loads, open("data/second-dev.jsonl"))}.values())
        P, Q = embed_all([x["a"].split("\n", 1)[-1] for x in Y]), embed_all([x["b"] for x in Y])
        r["second_dev"] = round(float(np.mean(np.argmax(P @ Q.T, 1) == np.arange(len(Y)))), 4)
    for name, Y in [
        (
            f"xtitle_{l}",
            [x for x in X if x["kind"] == "title" and {x["la"], x["lb"]} == {"eng", l}][:700],
        )
        for l in ("ger", "spa", "fre")
    ] + [("xdesc", [x for x in X if x["kind"] == "desc"][:700])]:
        if len(Y) < 50:
            continue
        P, Q = embed_all([x["a"] for x in Y]), embed_all([x["b"] for x in Y])
        r[name] = round(float(np.mean(np.argmax(P @ Q.T, 1) == np.arange(len(Y)))), 4)
    return r


def evaluate(final):
    r = pair_dev() if os.path.exists("data/pairs-dev.jsonl") else {}
    r["dev_knn"], r["dev_knn_128"] = both(
        embed_all([x["text"] for x in DEV]), lambda V: dev_score(V @ V.T)
    )
    if not final:
        return r
    o, ET = eval_books()
    Ve = embed_all(ET)
    r.update({"test_" + k: v for k, v in score(Ve, o).items()})
    r["test_seed5_p10_128"] = score(
        Ve[:, :128] / np.linalg.norm(Ve[:, :128], axis=1, keepdims=True), o
    )["seed5_p10"]
    Vs = embed_all([x["title"] + "\n" + ", ".join(x["authors"]) for x in o])
    r["test_listing_r1"] = round(float(np.mean(np.argmax(Vs @ Ve.T, 1) == np.arange(len(o)))), 4)
    ml = json.load(open("works_ml.json"))
    for L in ("de", "es", "fr"):
        W = [
            w
            for w in ml
            if "en" in w["titles"]
            and L in w["titles"]
            and w["titles"]["en"].lower() != w["titles"][L].lower()
        ]
        X, Y = embed_all([w["titles"]["en"] for w in W]), embed_all([w["titles"][L] for w in W])
        r[f"title_en_{L}_r1"] = round(float(np.mean(np.argmax(X @ Y.T, 1) == np.arange(len(W)))), 4)
    r.update(wiki_score(embed_all(wiki_texts())))
    return r


def save(r, **x):
    open("runs.jsonl", "a").write(json.dumps({**vars(a), **x, **r}) + "\n")
    print(a.tag, json.dumps({**x, **r}), flush=True)


if a.epochs == 0:
    save(evaluate(True))
    raise SystemExit
DROP = set(json.load(open(a.drop))) if a.drop else set()


def read(split, n):
    out = []
    with open(f"data/{split}.jsonl") as f:
        for line in f:
            d = json.loads(line)
            out.append(
                (
                    d["text"],
                    d["short"],
                    d["wd_genres"],
                    d["lang"],
                    bool(DROP & set(d["authors"])),
                    d["authors"][0],
                )
            )
            if len(out) == n:
                break
    return out


def teachers(split):
    return [np.load(f"vec/t-{t}-{split}.npy", mmap_mode="r") for t in a.teachers.split(",")]


def target(Ts, idx):
    s = np.sort(idx)
    back = np.argsort(np.argsort(idx))
    Tm = 0
    for T in Ts:
        X = F.normalize(torch.from_numpy(T[s][back].astype(np.float32)).cuda(), dim=-1)
        Tm = Tm + X @ X.T
    return Tm / len(Ts)


TT, VT = teachers("train"), teachers("val")
n = min([len(T) for T in TT] + ([a.n] if a.n else []))
tr = read("train", n)
N = len(tr)
va = read("val", min([len(T) for T in VT] + [5120]))
for t in a.teachers.split(","):
    if int(open(f"vec/t-{t}-train.npy.done").read()) < N:
        raise SystemExit(f"teacher {t} has fewer than {N} rows saved")


def val_loss():
    net.eval()
    with torch.inference_mode():
        return round(
            float(
                np.mean(
                    [
                        distil(
                            enc([va[j][0] for j in range(i, i + 256)], a.maxlen),
                            target(VT, np.arange(i, i + 256)),
                            a.tt,
                        ).item()
                        for i in range(0, len(va) - 255, 256)
                    ]
                )
            ),
            4,
        )


if a.wg:
    gi = np.array([i for i, r in enumerate(tr) if r[2]])
    df = collections.Counter(g for i in gi for g in set(tr[i][2]))
    vocab = {g: k for k, g in enumerate(g for g, c in df.items() if c >= 5)}
    gi = np.array([i for i in gi if any(g in vocab for g in tr[i][2])])
    idf = {g: np.log(len(gi) / df[g]) for g in vocab}
    print("works with genres", len(gi), "genres", len(vocab), flush=True)

    def gmat(idx):
        M = torch.zeros(len(idx), len(vocab))
        for k, i in enumerate(idx):
            for g in tr[i][2]:
                if g in vocab:
                    M[k, vocab[g]] = idf[g]
        return F.normalize(M.cuda(), dim=-1)


if a.wa:
    GT = [json.loads(l)["text"] for l in open("data/general.jsonl")]
    GV = torch.from_numpy(embed_all(GT)).half()
    print("anchor texts", len(GT), flush=True)
if a.wx:
    XP = [x for x in map(json.loads, open(a.pairs)) if x["g"] not in DROP]
    XT, XD = [x for x in XP if x["kind"] == "title"], [x for x in XP if x["kind"] == "desc"]
    print("title pairs", len(XT), "description pairs", len(XD), flush=True)
use = np.array([i for i, r in enumerate(tr) if not r[4]])
print("books trained on", len(use), flush=True)


def own_books():
    """Books with passages: training books, and a tenth held out by author. Both without the authors of --drop."""
    X = [
        d
        for f in a.own.split(",")
        for d in map(json.loads, open(f))
        if d["passages"] and not DROP & set(d["authors"])
    ]
    out = ([], [])
    for d in X:
        if d["text"]:
            d["text"] = re.split(
                r"\W*\b(?:Summary|Introduction|Description|Dedicated proof)\b[- ](?:by|listen)",
                d["text"],
            )[0]
        out[
            int(__import__("hashlib").sha256(d["authors"][0].encode()).hexdigest()[:8], 16) % 10
            == 0
        ].append(d)
    return (
        out if not a.held else ([d for d in out[0] + out[1] if d["gutenberg"] not in HELD], out[1])
    )


HELD = set(json.load(open(a.held))) if a.held else set()
BLURB = (
    {b["gutenberg"]: b for b in map(json.loads, open(a.blurbs)) if b["gutenberg"] not in HELD}
    if a.blurbs
    else {}
)
if a.wo or a.wpp:
    OW, OV = own_books()
    OD = [d for d in OW if d["text"] or d["gutenberg"] in BLURB]
    OV = [d for d in OV if d["text"]][:600]
    print("own-text books", len(OW), "with a description", len(OD), "held out", len(OV), flush=True)
if a.wq:
    PH = [d for d in map(json.loads, open(a.phrases)) if d["g"] not in DROP]
    [d.update(authors=[d["g"]]) for d in PH]
    print("books with phrases", len(PH), flush=True)


def own_query(g, d):
    """A book's real description or generated blurb, and three passages; a blurb never meets a passage it was written from."""
    b = BLURB.get(d["gutenberg"])
    n = len(d["passages"])
    if b and (not d["text"] or g.rand() < 0.5):
        return (b["blurb"] if g.rand() < 0.7 else b["line"]), g.choice(
            np.arange(1, n, 2), 3, replace=False
        )
    return d["text"], g.choice(n, 3, replace=False)


if a.ws:
    SD = [{**x, "authors": [x["g"]]} for x in map(json.loads, open(a.second)) if x["g"] not in DROP]
    BT = [
        {"a": d["text"], "b": BLURB[d["gutenberg"]]["blurb"], "authors": d["authors"]}
        for f in (a.own.split(",") if BLURB else [])
        for d in map(json.loads, open(f))
        if d["text"] and d["gutenberg"] in BLURB
    ]
    SD += BT
    print("second descriptions", len(SD), "of them blurbs", len(BT), flush=True)
if a.wt2:
    TG = json.load(open("data/tags.json"))[:N]
    ti = np.array([i for i in use if TG[i]])
    print("books with tags", len(ti), flush=True)


def tag_loss(g, m=64):
    """A book against up to three of its tags; another book that has one of the same tags is not a wrong answer."""
    k = g.choice(ti, m, replace=False)
    Y = [list(g.permutation(TG[i])[:3]) for i in k]
    U = enc(["Subjects: " + ", ".join(y) if g.rand() < 0.5 else ", ".join(y) for y in Y], 48)
    V = enc_batch([tr[i][0] for i in k], a.maxlen, 64)
    r = 0
    M = torch.tensor(
        [[p != q and bool(set(Y[p]) & set(TG[k[q]])) for q in range(m)] for p in range(m)],
        device="cuda",
    )
    y = torch.arange(m, device="cuda")
    for d in (384, 128):
        L = (F.normalize(U[:, :d], dim=-1) @ F.normalize(V[:, :d], dim=-1).T / 0.05).masked_fill(
            M, -1e4
        )
        r = r + (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 4
    return r


def distinct(g, X, m):
    """m books of m different first authors, so that no author's other book counts as a wrong answer."""
    out, seen = [], set()
    while len(out) < m:
        d = X[g.randint(len(X))]
        if not seen & set(d["authors"]):
            out.append(d)
            seen |= set(d["authors"])
    return out


def nce(U, V):
    y = torch.arange(len(U), device="cuda")
    r = 0
    for d in (384, 128):
        L = F.normalize(U[:, :d], dim=-1) @ F.normalize(V[:, :d], dim=-1).T / 0.05
        r = r + (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 4
    return r


def own_dev():
    P = embed_all([p for d in OV for p in d["passages"]])
    o = np.repeat(np.arange(len(OV)), [len(d["passages"]) for d in OV])
    C = np.stack([P[o == i].mean(0) for i in range(len(OV))])
    C /= np.linalg.norm(C, axis=1, keepdims=True)
    return round(
        float(
            np.mean(np.argmax(embed_all([d["text"] for d in OV]) @ C.T, 1) == np.arange(len(OV)))
        ),
        4,
    )


if a.bal:  # not combined with --drop
    en = np.array([i for i, r in enumerate(tr) if r[3] in ("eng", None, "und")])
    xx = np.array([i for i, r in enumerate(tr) if r[3] not in ("eng", None, "und")])
    print("English or unknown", len(en), "other", len(xx), flush=True)
if (
    a.group
):  # authors with four books or more; very large ones (series factories, "Anonymous") are left out
    by = collections.defaultdict(list)
    [by[tr[i][5]].append(i) for i in use]
    GA = [np.array(v) for v in by.values() if 4 <= len(v) <= 200]
    print("author groups", len(GA), flush=True)
if a.wself:
    V0 = torch.from_numpy(embed_all([r[0] for r in tr])).half()  # kept in main memory


def order_of(g):
    """An epoch's books: all in random order, or, balanced, half of every batch in other languages (drawn again when they run out)."""
    if a.group:
        k = len(use) // a.bs
        q = int(a.bs * a.group) // 4
        m = a.bs - 4 * q
        P = g.permutation(use)
        out = []
        for i in range(k):
            b = list(P[i * m : (i + 1) * m])
            for w in g.choice(len(GA), q, replace=False):
                b += list(g.choice(GA[w], 4, replace=False))
            out.append(np.array(b))  # a book can come up twice in a batch; copies are dropped
        return np.concatenate(out)
    if not a.bal:
        return g.permutation(use)
    h = a.bs // 2
    k = N // a.bs
    e = g.permutation(en)
    x = np.concatenate([g.permutation(xx) for _ in range(k * h // len(xx) + 1)])
    e = np.concatenate([e, g.permutation(en)])
    return np.concatenate(
        [np.concatenate([e[i * h : (i + 1) * h], x[i * h : (i + 1) * h]]) for i in range(k)]
    )


opt = torch.optim.AdamW(
    [q for q in net.parameters() if q.requires_grad], lr=a.lr, weight_decay=0.01
)
steps = a.epochs * (len(use) // a.bs)
sched = torch.optim.lr_scheduler.OneCycleLR(opt, a.lr, total_steps=steps, pct_start=0.1)
g = np.random.RandomState(a.seed)
step = 0
t0 = time.time()
print(a.tag, "rows", N, "steps", steps, "start val", val_loss(), flush=True)
for ep in range(a.epochs):
    net.train()
    perm = order_of(g)
    for i in range(0, len(perm) - a.bs + 1, a.bs):
        idx = perm[i : i + a.bs]
        if a.group:
            idx = np.unique(idx)
        E = enc_batch([tr[j][0] for j in idx], a.maxlen)
        loss = a.wt * distil(E, target(TT, idx), a.tt)
        if a.wself:
            loss = (
                loss + a.wself * (1 - (E * V0[torch.from_numpy(idx)].cuda().float()).sum(1)).mean()
            )
        if a.wp:
            L = enc([tr[j][1] for j in idx], 64) @ E.T / 0.05
            y = torch.arange(len(idx), device="cuda")
            loss = loss + a.wp * (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 2
        opt.zero_grad()
        loss.backward()
        if a.wg:  # its own backward pass: the gradients add up to the same sum, and only one batch is held in memory
            k = g.choice(gi, a.gbs, replace=False)
            G = gmat(k)
            (a.wg * distil(enc_batch([tr[j][0] for j in k], a.maxlen, 64), G @ G.T, 0.1)).backward()
        if a.wa:
            k = g.randint(0, len(GT), a.xbs)
            (
                a.wa
                * (
                    1
                    - (
                        enc_batch([GT[j] for j in k], a.maxlen, 64)
                        * GV[torch.from_numpy(k)].cuda().float()
                    ).sum(1)
                ).mean()
            ).backward()
        if a.wx:  # titles against titles, descriptions against descriptions
            for X, m in ((XT, a.xbs), (XD, 32)):
                if len(X) < 1000:
                    continue
                k = g.choice(len(X), m, replace=False)
                U, V = enc([X[j]["a"] for j in k], 192), enc([X[j]["b"] for j in k], 192)
                y = torch.arange(m, device="cuda")
                loss2 = 0
                for d in (384, 128):
                    L = F.normalize(U[:, :d], dim=-1) @ F.normalize(V[:, :d], dim=-1).T / 0.05
                    loss2 = loss2 + (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 4
                (a.wx * loss2 * (1.0 if X is XT else 0.5)).backward()
        if a.wo:  # the content vector is the mean of single passage vectors, as in use
            D = distinct(g, OD, a.obs)
            Q = [own_query(g, d) for d in D]
            C = (
                enc_batch([d["passages"][j] for d, (_, J) in zip(D, Q) for j in J], 192, 72)
                .view(len(D), 3, -1)
                .mean(1)
            )
            (a.wo * nce(enc_batch([q for q, _ in Q], a.maxlen, 48), C)).backward()
        if a.wpp:  # title and one passage against three others
            D = distinct(g, OW, a.obs)
            J = [g.choice(len(d["passages"]), 4, replace=False) for d in D]
            C = (
                enc_batch([d["passages"][i] for d, j in zip(D, J) for i in j[:3]], 192, 72)
                .view(len(D), 3, -1)
                .mean(1)
            )
            (
                a.wpp
                * nce(
                    enc_batch(
                        [d["title"] + "\n" + d["passages"][j[3]] for d, j in zip(D, J)], 192, 48
                    ),
                    C,
                )
            ).backward()
        if a.wt2:
            (a.wt2 * tag_loss(g)).backward()
        if a.wq:
            D = distinct(g, PH, 64)
            (
                a.wq
                * nce(
                    enc([d["phrases"][g.randint(len(d["phrases"]))] for d in D], 48),
                    enc_batch([d["text"] for d in D], a.maxlen, 64),
                )
            ).backward()
        if a.ws:  # half of the time without the title, so that the words have to do the work
            D = distinct(g, SD, 64)
            (
                a.ws
                * nce(
                    enc_batch(
                        [d["a"] if g.rand() < 0.5 else d["a"].split("\n", 1)[-1] for d in D],
                        a.maxlen,
                        64,
                    ),
                    enc_batch([d["b"] for d in D], a.maxlen, 64),
                )
            ).backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
        opt.step()
        sched.step()
        step += 1
        if step % 200 == 0:
            print(
                f"ep {ep} step {step}/{steps} loss {loss.item():.4f} {step * a.bs / (time.time() - t0):.0f} texts/s",
                flush=True,
            )
            guard()
    last = ep == a.epochs - 1
    save(
        {
            **evaluate(last and a.final),
            **({"own_dev": own_dev()} if last and (a.wo or a.wpp) else {}),
        },
        epoch=ep + 1,
        rows=N,
        val_kl=val_loss(),
        seconds=round(time.time() - t0),
    )
    net.train()
torch.save(net.state_dict(), f"models/{a.tag}.pt")
