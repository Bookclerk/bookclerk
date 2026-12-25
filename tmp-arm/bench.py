"""Temporary: times the embedder's `embed` example, old and new."""
import hashlib, json, os, platform, statistics, subprocess, sys, time, urllib.request
from pathlib import Path

def pull(target: Path) -> None:
    repo, digest = "bookclerk/models/bekko-a8m", "sha256:7b285a4735a775e3780944952731bcd4e569dbddffb415e9bf889de54a62e264"
    token = json.load(urllib.request.urlopen(f"https://ghcr.io/token?scope=repository:{repo}:pull"))["token"]
    def get(path: str) -> bytes:
        request = urllib.request.Request(f"https://ghcr.io/v2/{repo}/{path}")
        request.add_unredirected_header("Authorization", f"Bearer {token}")
        request.add_header("Accept", "application/vnd.oci.image.manifest.v1+json")
        return urllib.request.urlopen(request).read()
    manifest = get(f"manifests/{digest}")
    assert "sha256:" + hashlib.sha256(manifest).hexdigest() == digest
    target.mkdir(parents=True, exist_ok=True)
    for layer in json.loads(manifest)["layers"]:
        blob = get(f"blobs/{layer['digest']}")
        assert "sha256:" + hashlib.sha256(blob).hexdigest() == layer["digest"]
        (target / Path(layer["annotations"]["org.opencontainers.image.title"]).name).write_bytes(blob)

WORDS = "house river winter detective garden secret letter island captain daughter shadow music morning train city stranger memory summer doctor promise".split()
def words(n: int, seed: int) -> str:
    return " ".join(WORDS[(seed * 7 + i * (seed % 5 + 1) + i * i) % len(WORDS)] for i in range(n))
def page(k: int) -> list[dict]:
    return [{"text": words(5, k), "query": True}] + [{"text": f"The {words(3, k * 31 + i)}\n{words(2, i).title()}"} for i in range(24)]
def cards(k: int) -> list[dict]:
    return [{"text": f"The {words(3, k + i)}\n{words(2, i).title()}\n{words(150, k * 13 + i)}"} for i in range(4)]

def run(command: list[str], texts: list[dict]) -> tuple[float, float]:
    data = json.dumps(texts).encode()
    start = time.perf_counter()
    child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
    child.stdin.write(data); child.stdin.close()
    _, status, usage = os.wait4(child.pid, 0)
    child.returncode = status
    assert status == 0
    return (time.perf_counter() - start) * 1000, usage.ru_maxrss / 1024

def main() -> None:
    if sys.argv[1] == "pull":
        return pull(Path(sys.argv[2]))
    setups = json.loads(sys.argv[2])
    many = 11
    results = {name: {"cold page ms": [], "page ms": [], "4 cards ms": [], "peak MB": []} for name in setups}
    for _ in range(15):
        for name, command in setups.items():
            one, peak = run(command, page(0))
            more, _ = run(command, [t for k in range(many) for t in page(k)])
            c1, _ = run(command, cards(0))
            c2, _ = run(command, [t for k in range(many) for t in cards(k)])
            r = results[name]
            r["cold page ms"].append(one); r["page ms"].append((more - one) / (many - 1))
            r["4 cards ms"].append((c2 - c1) / (many - 1)); r["peak MB"].append(peak)
    print(f"### {platform.machine()}\n\n| | " + " | ".join(next(iter(results.values()))) + " |\n|---|---|---|---|---|")
    for name, r in results.items():
        print(f"| {name} | " + " | ".join(f"{statistics.median(v):.1f}" for v in r.values()) + " |")

main()
