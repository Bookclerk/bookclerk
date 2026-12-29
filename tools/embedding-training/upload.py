"""Copies corpus/ and finished models to the private training bucket, or checks the copy: upload.py send|verify <models...>, or send-own|verify-own <snapshot>, or send-extra|verify-extra

The -own forms copy own/ (the owner's transcripts and their permanent split, made by own_bundle.py) into that snapshot's
own-library-transcripts/; no other transcript path is accepted.

The -extra forms copy extra/ (model_bundle.py), laid out as in the bucket; a path with a transcript in it is refused.

The key comes on standard input as JSON {"id", "key"} and stays in memory. Resumable: files already there with the same
size and SHA-256 are left alone. Deletes nothing, here or there. While sending, the
bytes are hashed again and must match the manifest, and B2 checks the SHA-1 of every part. `verify` compares sizes, the
recorded SHA-256 and, for files sent in one piece, B2's own SHA-1; it downloads only the smallest file, as a spot check.

TRAINING_BUCKET names the bucket the key must belong to; a key for any other bucket is refused."""

import hashlib, json, os, sys, time, urllib.error, urllib.parse, urllib.request, base64

BUCKET = os.environ.get("TRAINING_BUCKET") or sys.exit("set TRAINING_BUCKET to the bucket's name")
K = json.load(sys.stdin)
PART = 100_000_000
H = {"User-Agent": "bookclerk-training/0.1"}


def call(url, head, data=None, tries=6):
    for t in range(tries):
        try:
            with urllib.request.urlopen(
                urllib.request.Request(url, headers={**H, **head}, data=data), timeout=600
            ) as r:
                return json.load(r)
        except (OSError, ValueError) as e:
            c = getattr(e, "code", None)
            if t == tries - 1 or c in (400, 403, 404):
                raise RuntimeError(f"B2 refused: {c or type(e).__name__}") from None
            if c == 401 or url.find("b2_upload") > 0:
                raise  # needs a new token or upload address
            time.sleep(2**t)


def auth():
    a = call(
        "https://api.backblazeb2.com/b2api/v3/b2_authorize_account",
        {"Authorization": "Basic " + base64.b64encode(f"{K['id']}:{K['key']}".encode()).decode()},
    )
    s = a["apiInfo"]["storageApi"]
    if s["bucketName"] != BUCKET:
        sys.exit("this key is not for the training bucket")
    return {
        "t": a["authorizationToken"],
        "api": s["apiUrl"] + "/b2api/v3/",
        "down": s["downloadUrl"],
        "b": s["bucketId"],
        "at": time.time(),
    }


A = auth()


def api(name, **d):
    global A
    if time.time() - A["at"] > 72000:
        A = auth()
    return call(A["api"] + name, {"Authorization": A["t"]}, json.dumps(d).encode())


def put(get_url, head, data):
    for t in range(6):  # a new upload address after every failure, as B2 asks
        try:
            u = get_url()
            return call(
                u["uploadUrl"],
                {
                    "Authorization": u["authorizationToken"],
                    **head,
                    "X-Bz-Content-Sha1": hashlib.sha1(data).hexdigest(),
                },
                data,
                1,
            )
        except (OSError, RuntimeError):
            if t == 5:
                raise
            time.sleep(5 * 2**t)


def there():
    out, n = {}, None
    while True:
        d = api(
            "b2_list_file_names",
            bucketId=A["b"],
            maxFileCount=1000,
            **({"startFileName": n} if n else {}),
        )
        out.update({f["fileName"]: f for f in d["files"]})
        n = d["nextFileName"]
        if not n:
            return out


def send(path, name, sha):
    size = os.path.getsize(path)
    info = {"sha256": sha}
    with open(path, "rb") as f:
        if size <= PART:
            b = f.read()
            if hashlib.sha256(b).hexdigest() != sha:
                sys.exit(f"{path} changed since the manifest was made")
            put(
                lambda: api("b2_get_upload_url", bucketId=A["b"]),
                {
                    "X-Bz-File-Name": urllib.parse.quote(name),
                    "Content-Type": "application/octet-stream",
                    "X-Bz-Info-sha256": sha,
                },
                b,
            )
            return
        i = api(
            "b2_start_large_file",
            bucketId=A["b"],
            fileName=name,
            contentType="application/octet-stream",
            fileInfo=info,
        )["fileId"]
        sums = []
        h = hashlib.sha256()
        try:
            while b := f.read(PART):
                h.update(b)
                sums.append(hashlib.sha1(b).hexdigest())
                put(
                    lambda: api("b2_get_upload_part_url", fileId=i),
                    {"X-Bz-Part-Number": str(len(sums))},
                    b,
                )
            if h.hexdigest() != sha:
                sys.exit(f"{path} changed since the manifest was made")
            api("b2_finish_large_file", fileId=i, partSha1Array=sums)
        except BaseException:
            api("b2_cancel_large_file", fileId=i)
            raise  # leaves no half-sent file behind


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while b := f.read(1 << 24):
            h.update(b)
    return h.hexdigest()


MODE, _, KIND = sys.argv[1].partition("-")
if KIND == "extra":  # every manifest last
    L = [
        (
            os.path.join(d, n),
            os.path.relpath(os.path.join(d, n), "extra"),
            sha256(os.path.join(d, n)),
        )
        for d, _, F in os.walk("extra")
        for n in F
    ]
    L.sort(key=lambda x: (x[1].endswith("MANIFEST.json"), x[1]))
    if any("transcript" in p.lower() for p, _, _ in L):
        sys.exit("transcripts are not to be uploaded")
elif KIND == "own":
    P = f"snapshots/{sys.argv[2]}/own-library-transcripts/"
    L = [
        (f"own/{n}", P + n, d["sha256"])
        for n, d in json.load(open("own/MANIFEST.json"))["files"].items()
    ] + [("own/MANIFEST.json", P + "MANIFEST.json", sha256("own/MANIFEST.json"))]
else:
    M = json.load(open("corpus/MANIFEST.json"))
    S = M["sources"]
    P = f"snapshots/{M['made_at'][:10]}-ol{S['open_library_dump'].replace('-', '')}-wd{S['wikidata_dump'].replace('-', '')}/"
    L = [(f"corpus/{n}", P + n, d["sha256"]) for n, d in M["files"].items()]
    if os.path.exists("models/MANIFEST.json"):
        L += [
            (f"models/{n}", "models/" + n, d["sha256"])
            for n, d in json.load(open("models/MANIFEST.json"))["files"].items()
            if n.split("/")[0] in sys.argv[2:]
        ]
    L += [
        ("corpus/MANIFEST.json", P + "MANIFEST.json", sha256("corpus/MANIFEST.json"))
    ]  # last: a snapshot with a manifest is whole
    if any("transcript" in p.lower() for p, _, _ in L):
        sys.exit("transcripts are not to be uploaded")
R = there()
bad = 0
for path, name, sha in L:
    f = R.get(name)
    same = f and f["contentLength"] == os.path.getsize(path) and f["fileInfo"].get("sha256") == sha
    if MODE == "send":
        if not same:
            send(path, name, sha)
            print("sent", name, flush=True)
    else:
        ok = bool(same) and (
            f["contentSha1"] in (None, "none")
            or f["contentSha1"].removeprefix("unverified:")
            == hashlib.sha1(open(path, "rb").read()).hexdigest()
        )
        if ok and path == min(L, key=lambda x: os.path.getsize(x[0]))[0]:
            with urllib.request.urlopen(
                urllib.request.Request(
                    A["down"] + "/b2api/v3/b2_download_file_by_id?fileId=" + f["fileId"],
                    headers={**H, "Authorization": A["t"]},
                ),
                timeout=600,
            ) as r:
                ok = hashlib.sha256(r.read()).hexdigest() == sha
                print("spot check", name, ok, flush=True)
        bad += not ok
        print("ok " if ok else "BAD", name, flush=True)
print("UPLOAD-DONE" if MODE == "send" else f"VERIFIED bad {bad}", len(L), "files", flush=True)
