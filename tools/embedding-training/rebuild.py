"""Rebuilds a model from the private bucket alone and judges it: rebuild.py <snapshot> --work DIR [--stages ...] [--regenerate phrases,teachers]

    python3.13 rebuild.py <snapshot> --work <folder> --max-download-gb 10 < key.json

Stages, all by default: fetch (only what the chosen stages need, checked by SHA-256), env (the locked packages, checked by
hash), train (stage 1, catalog data), tune (stage 2, the owner's transcripts), pack (8 bits), score. Everything is pinned in
the snapshot's rebuild/SPEC.json. A finished stage is skipped when the command is run again. The key comes on standard input
as JSON {"id", "key"}, only `fetch` needs it, and it is not stored. Stages can run on different machines: run --stages fetch,env,train where the larger card is, copy models/base.pt across,
and run the other stages where the transcripts may be; `train` alone fetches none of them.
--ckpt trains on an 8 GB card, about four times slower. --regenerate makes the phrases or the teachers' vectors anew, which
needs their models from the hub at the pinned revisions. Exit code: 0 passes the bar, 1 misses it, 2 a stage failed,
3 stopped before scoring. Prints scores and names only, never text."""

import argparse, hashlib, json, os, shutil, subprocess, sys, time, urllib.request, base64, urllib.error

ALL = ["fetch", "env", "train", "tune", "pack", "score"]
A = argparse.ArgumentParser(
    description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
)
A.add_argument("snapshot")
A.add_argument("--work", required=True)
A.add_argument("--stages", default=",".join(ALL))
A.add_argument("--regenerate", default="")
A.add_argument(
    "--stop-after", choices=ALL, help="fetch or prepare for all chosen stages, then stop here"
)
A.add_argument(
    "--local",
    action="append",
    default=[],
    help="a folder laid out like the bucket or like the work folder; its files are used instead of downloads when their checksum is right",
)
A.add_argument(
    "--max-download-gb",
    type=float,
    default=0,
    help="the most this run may download; without it nothing but the file list is",
)
A.add_argument("--spec", help="a local SPEC.json, for a run that must not touch the bucket")
A.add_argument("--ckpt", action="store_true")
A.add_argument("--seed", type=int)
a = A.parse_args()
ST = a.stages.split(",")
RE = [x for x in a.regenerate.split(",") if x]
assert ST != ["fetch"], (
    "fetch takes what the other chosen stages need: name them, and use --stop-after fetch"
)
assert set(ST) <= set(ALL) and set(RE) <= {"phrases", "teachers"}
W = os.path.abspath(os.path.expanduser(a.work))
D = W + "/embed"
os.umask(0o077)
[os.makedirs(f"{D}/{x}", exist_ok=True) for x in ("data", "vec", "models", "onnx", "logs")]
os.makedirs(W + "/logs", exist_ok=True)
T = json.load(open(W + "/times.json")) if os.path.exists(W + "/times.json") else {}


def fail(m):
    print("FAILED", m, flush=True)
    sys.exit(2)


def sha(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        while b := f.read(1 << 24):
            h.update(b)
    return h.hexdigest()


def note(k, t0):
    T[k] = {
        "seconds": round(time.time() - t0),
        "host_gpu": subprocess.run(
            ["nvidia-smi", "--query-gpu=name", "--format=csv,noheader"],
            capture_output=True,
            text=True,
        ).stdout.strip(),
    }
    json.dump(T, open(W + "/times.json", "w"), indent=1)
    print("stage", k, T[k], flush=True)
    if k == a.stop_after:
        print("STOPPED after", k, flush=True)
        sys.exit(3)


if "fetch" in ST:
    t0 = time.time()
    H = {"User-Agent": "bookclerk-training/0.1"}
    B2 = {}
    moved = copied = 0

    def get(url, head, data=None):
        return urllib.request.urlopen(
            urllib.request.Request(url, headers={**H, **head}, data=data), timeout=600
        )

    def bucket():
        if not B2:
            K = json.load(sys.stdin)
            au = json.load(
                get(
                    "https://api.backblazeb2.com/b2api/v3/b2_authorize_account",
                    {
                        "Authorization": "Basic "
                        + base64.b64encode(f"{K['id']}:{K['key']}".encode()).decode()
                    },
                )
            )
            B2.update(au["apiInfo"]["storageApi"], token=au["authorizationToken"])
        return B2

    def down(name, to, want=None):
        global moved
        s = bucket()
        os.makedirs(os.path.dirname(to), exist_ok=True)
        for k in range(5):
            try:
                with (
                    get(
                        f"{s['downloadUrl']}/file/{s['bucketName']}/{urllib.request.quote(name)}",
                        {"Authorization": s["token"]},
                    ) as r,
                    open(to + ".part", "wb") as o,
                ):
                    shutil.copyfileobj(r, o, 1 << 22)
                moved += os.path.getsize(to + ".part")
                if want and sha(to + ".part") != want:
                    raise OSError("checksum")
                os.replace(to + ".part", to)
                print("got", to[len(W) + 1 :], flush=True)
                return
            except OSError as e:
                if k == 4 or getattr(e, "code", 0) in (401, 403, 404):
                    fail(
                        f"{name}: {getattr(e, 'code', None) or type(e).__name__} (403 can mean the account's daily download cap)"
                    )
                time.sleep(5 * 2**k)

    if a.spec:
        shutil.copyfile(a.spec, W + "/SPEC.json")
    else:
        down(f"snapshots/{a.snapshot}/rebuild/SPEC.json", W + "/SPEC.json")
    S = json.load(open(W + "/SPEC.json"))
    need = []
    for f in S["files"]:
        to = f"{W}/{f['to']}"
        if (
            not set(f["stages"]) & set(ST)
            or f.get("part") in RE
            or (os.path.exists(to) and sha(to) == f["sha256"])
        ):
            continue
        hit = next(
            (
                p
                for l in a.local
                for p in (f"{l}/{f['name']}", f"{l}/{f['to']}")
                if os.path.exists(p) and sha(p) == f["sha256"]
            ),
            None,
        )
        if hit:
            os.makedirs(os.path.dirname(to), exist_ok=True)
            shutil.copyfile(hit, to)
            copied += os.path.getsize(to)
            print("local", f["to"], flush=True)
        else:
            need.append((f, to))
    gb = sum(f["bytes"] for f, _ in need) / 1e9
    print(
        "copied %.2f GB, to download %d files, %.2f GB" % (copied / 1e9, len(need), gb), flush=True
    )
    if gb > a.max_download_gb:
        fail(
            "this needs %.2f GB from the bucket; check the account's daily download cap, then allow it with --max-download-gb"
            % gb
        )
    for f, to in need:
        down(f["name"], to, f["sha256"])
    print("downloaded %.2f GB" % (moved / 1e9), flush=True)
    note("fetch", t0)
S = json.load(open(W + "/SPEC.json"))
PY = D + "/venv/bin/python"
X = S["settings"]
seed = X["tune_seed"] if a.seed is None else a.seed
ENV = {
    **os.environ,
    "BEKKO_DIR": D + "/bekko",
    "HF_HUB_OFFLINE": "1",
    "HF_HOME": W + "/hf",
    "HF_HUB_DISABLE_TELEMETRY": "1",
    "USE_HUB_KERNELS": "0",
    "TOKENIZERS_PARALLELISM": "true",
    "OMP_NUM_THREADS": "4",
    "PYTORCH_CUDA_ALLOC_CONF": "expandable_segments:True",
}


def run(log, *cmd, **env):
    with open(f"{W}/logs/{log}.log", "a") as o:
        while (
            c := subprocess.run(
                ["nice", "-n", "19", *cmd],
                cwd=D,
                env={**ENV, **env},
                stdout=o,
                stderr=subprocess.STDOUT,
            ).returncode
        ) == 75:
            print("the card is in use by something else; waiting", flush=True)
            time.sleep(300)
    if c:
        fail(f"{log}: exit {c}, see logs/{log}.log")


if "env" in ST:
    t0 = time.time()
    if sys.version_info[:2] != tuple(map(int, S["python"].split(".")[:2])):
        fail(f"needs Python {S['python']}")
    if not os.path.exists(D + "/venv/.done"):
        run("env", sys.executable, "-m", "venv", "venv")
        run(
            "env",
            PY,
            "-m",
            "pip",
            "install",
            "--no-deps",
            "--require-hashes",
            "-r",
            "requirements.lock",
        )
        open(D + "/venv/.done", "w").close()
    note("env", t0)
if RE and "train" in ST:
    t0 = time.time()
    ON = {"HF_HUB_OFFLINE": "0"}
    if "teachers" in RE:
        for t, m in S["teachers"].items():
            for sp in ("train", "val"):
                run(
                    "teachers",
                    PY,
                    "-u",
                    "encode.py",
                    *[str(x).format(split=sp) for x in m["command"]],
                    **ON,
                )
    if "phrases" in RE:
        run("phrases", "bash", "regen-phrases.sh", PY, **ON)
    note("regenerate " + ",".join(RE), t0)
BASE = D + "/models/base.pt"
if "train" in ST and not os.path.exists(BASE):
    t0 = time.time()
    run(
        "train",
        PY,
        "-u",
        "train_gpu.py",
        "--tag",
        "base",
        *X["train"],
        *(["--ckpt"] if a.ckpt else []),
    )
    note("train", t0)
if "tune" in ST and not os.path.exists(D + "/models/tuned.pt"):
    if not os.path.exists(BASE):
        fail("models/base.pt is missing: run the train stage, or copy it from the other machine")
    t0 = time.time()
    run(
        "tune",
        PY,
        "-u",
        "final_tune.py",
        BASE,
        "tuned",
        *map(str, X["tune"]),
        str(seed),
        str(X["tune_pairs"]),
    )
    note("tune", t0)
if "pack" in ST and not os.path.exists(D + "/models/packed"):
    t0 = time.time()
    run(
        "prep",
        PY,
        "-c",
        "import json,numpy as np;B=json.load(open('vec/books.json'));R={r['item']:len(r['passages']) for r in map(json.loads,open('../transcripts/library.jsonl'))};np.save('vec/owner.npy',np.repeat(np.arange(len(B)),[R[b['item']] for b in B]))",
    )
    left = X["unrounded"]
    run("pack", PY, "pack8.py", "models/tuned.pt", "new", ",".join(left), CUDA_VISIBLE_DEVICES="")
    open(D + "/models/packed", "w").close()
    note("pack", t0)
if "score" not in ST:
    print("STOPPED before scoring", flush=True)
    sys.exit(3)
t0 = time.time()
run(
    "score",
    PY,
    "bar.py",
    "new",
    "stock-reference.json",
    W + "/SPEC.json",
    W + "/result.json",
    CUDA_VISIBLE_DEVICES="",
)
note("score", t0)
R = json.load(open(W + "/result.json"))
print("%-38s %8s %8s %8s %10s" % ("measure", "stock", "bar", "this", "original"))
[
    print(
        "%-38s %8s %8s %8s %10s %s"
        % (
            k,
            *(v[x] for x in ("stock", "bar", "this", "original")),
            {True: "ok", False: "MISSES", None: "shown only"}[v["ok"]],
        )
    )
    for k, v in R["measures"].items()
]
print("PASS" if R["pass"] else "FAIL", flush=True)
sys.exit(0 if R["pass"] else 1)
