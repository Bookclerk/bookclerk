#!/usr/bin/env bash
# 1 vCPU / 1 GiB envelope around bookclerkd and one background command.
#
# Two ways to get that cgroup:
#   * The process is already inside one. CI builds on the ubuntu-latest VM,
#     then `docker run --memory=1g --memory-swap=1g --cpus=1` (see
#     envelope-container.sh) so this script's cgroup is the envelope. Read
#     memory.max and cpu.max and use that cgroup. Do not create a nested leaf:
#     cgroup v2 will not add children to a cgroup that already has processes.
#   * The host can delegate controllers. Create a child leaf and write the
#     ceilings there. Never write memory.max or cpu.max on the current or
#     parent cgroup.
#
# Either way, fail before recording numbers if the cgroup is `max` or looser
# than 1 GiB / one core. After that check, metrics are written even when a
# later step fails.
#
#   cargo install-platform --release
#   cargo test --release -p bookclerk-library --test envelope_seed --no-run
#   scripts/bench/envelope-container.sh
#
# Metrics land next to the files directory as envelope-metrics.json.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
FILES="${BOOKCLERK_FILES_DIR:-$ROOT/BookclerkFiles/envelope}"
LABEL="${ENVELOPE_LABEL:-measured}"
DAEMON="${BOOKCLERK_DAEMON_BIN:-$ROOT/target/release/bookclerkd}"
CLI="${BOOKCLERK_CLI_BIN:-$ROOT/target/release/bookclerk}"
METRICS="$(dirname "$FILES")/envelope-metrics.json"
LIMITS="${ROOT}/scripts/bench/envelope_limits.py"
DAEMON_PID=""
CGROUP=""
PARENT_CGROUP=""
CREATED_LEAF=0
METRICS_STARTED=0
METRICS_WRITTEN=0
REBUILD_RC=0
MIX_REBUILD_RC=0
ROUTES_RC=0
API_MIX_RC=0

fail() {
  echo "envelope: $*" >&2
  exit 1
}

write_metrics() {
  if [[ "${METRICS_WRITTEN}" == 1 ]]; then
    return 0
  fi
  python3 - \
    "${METRICS}" "${LABEL}" "${affinity:-0}" "${cpu_count:-0}" "${cpu_max:-}" "${memory_max:-}" \
    "${startup_ms:-0}" "${idle_json:-{\}}" "${media_line:-}" "${host_row:-{\}}" \
    "${cold_db:-0}" "${cold_wal:-0}" "${cold_objects:-0}" "${cold_object_count:-0}" \
    "${scratch_before:-{\}}" "${FILES}/envelope-routes.json" "${FILES}/envelope-mix.json" \
    "${api_sample:-{\}}" "${peak_reset_api:-0}" "${db_after_api:-0}" "${wal_after_api:-0}" \
    "${scratch_before_rebuild:-{\}}" "${FILES}/envelope-mix-rebuild.json" "${rebuild_sample:-{\}}" \
    "${peak_reset_rebuild:-0}" "${rebuild_ms:-0}" "${indexed:-0}" "${scratch_after:-{\}}" \
    "${REBUILD_RC}" "${MIX_REBUILD_RC}" \
    "${rebuild_window:-{\}}" "${api_window:-{\}}" <<'PY'
import json, os, sys
(path, label, affinity, cpu_count, cpu_max, memory_max, startup_ms, idle, media,
 host_row, cold_db, cold_wal, cold_objects, cold_object_count, scratch_before,
 routes, mix, api_sample, peak_reset_api, db_after_api, wal_after_api,
 scratch_before_rebuild, mix_rebuild, rebuild_sample, peak_reset_rebuild,
 rebuild_ms, indexed, scratch_after, rebuild_rc, mix_rc, rebuild_window,
 api_window) = sys.argv[1:]
def load(p):
    if not p or not os.path.isfile(p) or os.path.getsize(p) == 0:
        return None
    with open(p, encoding="utf-8") as fh:
        return json.load(fh)
def parse(text, fallback):
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return fallback
def window_limits(text):
    parsed = parse(text, {})
    return parsed if isinstance(parsed, dict) else {}
rebuild_limits = window_limits(rebuild_window)
api_limits = window_limits(api_window)
indexed_n = int(indexed or 0)
elapsed = int(rebuild_ms or 0)
host = parse(host_row, {})
doc = {
    "label": label,
    "budgets": None,
    "available_parallelism": host.get("logical_cpus"),
    "affinity_cpus": int(affinity or 0),
    "os_cpu_count": int(cpu_count or 0),
    "cpu_max": cpu_max,
    "memory_max": memory_max,
    "media_pool_line": media,
    "host_row": host,
    "cold": {
        "library_db_bytes": int(cold_db or 0),
        "library_db_wal_bytes": int(cold_wal or 0),
        "object_root_bytes": int(cold_objects or 0),
        "object_count": int(cold_object_count or 0),
    },
    "windows": {
        "idle": {"startup_ms": int(startup_ms or 0), **parse(idle, {})},
        "api": {
            "memory_peak_reset": peak_reset_api == "1",
            "memory_peak_label": "window" if peak_reset_api == "1" else "lifetime",
            "per_route": load(routes),
            "mix_60s": load(mix),
            "sample": parse(api_sample, {}),
            "anon_max": api_limits.get("anon_max"),
            "memory_current_max": api_limits.get("memory_current_max"),
            "rss_anon_max": api_limits.get("rss_anon_max"),
            "library_db_bytes": int(db_after_api or 0),
            "library_db_wal_bytes": int(wal_after_api or 0),
            "scratch_before": parse(scratch_before, {}),
        },
        "api_with_rebuild": {
            "memory_peak_reset": peak_reset_rebuild == "1",
            "memory_peak_label": "window" if peak_reset_rebuild == "1" else "lifetime",
            "mix_60s": load(mix_rebuild),
            "sample": parse(rebuild_sample, {}),
            "anon_max": rebuild_limits.get("anon_max"),
            "memory_current_max": rebuild_limits.get("memory_current_max"),
            "rss_anon_max": rebuild_limits.get("rss_anon_max"),
            "indexed": indexed_n,
            "elapsed_ms": elapsed,
            "books_per_ms": (indexed_n / elapsed) if elapsed else None,
            "rebuild_exit": int(rebuild_rc or 0),
            "mix_exit": int(mix_rc or 0),
            "scratch_before": parse(scratch_before_rebuild, {}),
            "scratch_after": parse(scratch_after, {}),
        },
    },
}
parent = os.path.dirname(path)
if parent:
    os.makedirs(parent, exist_ok=True)
with open(path, "w", encoding="utf-8") as fh:
    json.dump(doc, fh, indent=2)
    fh.write("\n")
print(f"wrote {path}")
PY
  METRICS_WRITTEN=1
}

cleanup() {
  local status=$?
  if [[ -n "${DAEMON_PID}" ]]; then
    kill "${DAEMON_PID}" 2>/dev/null || true
    wait "${DAEMON_PID}" 2>/dev/null || true
  fi
  if [[ "${METRICS_STARTED}" == 1 ]]; then
    write_metrics || true
  fi
  if [[ "${CREATED_LEAF}" == 1 && -n "${PARENT_CGROUP}" && -d "${PARENT_CGROUP}" ]]; then
    echo $$ >"${PARENT_CGROUP}/cgroup.procs" 2>/dev/null || true
  fi
  if [[ "${CREATED_LEAF}" == 1 && -n "${CGROUP}" && -d "${CGROUP}" ]]; then
    rmdir "${CGROUP}" 2>/dev/null || true
  fi
  exit "${status}"
}
trap cleanup EXIT

[[ -x "${DAEMON}" ]] || fail "missing ${DAEMON}; cargo install-platform --release"
[[ -x "${CLI}" ]] || fail "missing ${CLI}; cargo install-platform --release"
[[ -f "${FILES}/library.db" ]] || fail "missing ${FILES}/library.db; run the envelope_seed test first"
[[ -f /proc/self/cgroup ]] || fail "no /proc/self/cgroup; refusing host-wide numbers"

current_rel=""
while IFS= read -r line; do
  case "${line}" in
    0::*) current_rel="${line#0::}" ;;
  esac
done </proc/self/cgroup
[[ -n "${current_rel}" ]] || fail "no cgroup v2 entry in /proc/self/cgroup"

if [[ "${current_rel}" == "/" || -z "${current_rel}" ]]; then
  PARENT_CGROUP="/sys/fs/cgroup"
else
  PARENT_CGROUP="/sys/fs/cgroup${current_rel}"
fi
[[ -d "${PARENT_CGROUP}" ]] || fail "current cgroup ${PARENT_CGROUP} is not a directory"

decision="$(python3 "${LIMITS}" classify "${PARENT_CGROUP}/memory.max" "${PARENT_CGROUP}/cpu.max")"
if [[ "${decision}" == "accept" ]]; then
  # Already inside the envelope. A nested leaf is not required and, once this
  # cgroup has processes, cgroup v2 will not add one.
  CGROUP="${PARENT_CGROUP}"
  echo "envelope: using existing cgroup ${CGROUP}"
else
  if [[ -f "${PARENT_CGROUP}/cgroup.controllers" && -f "${PARENT_CGROUP}/cgroup.subtree_control" ]]; then
    available="$(<"${PARENT_CGROUP}/cgroup.controllers")"
    for name in memory cpu; do
      if [[ " ${available} " == *" ${name} "* ]]; then
        echo "+${name}" >"${PARENT_CGROUP}/cgroup.subtree_control" 2>/dev/null || true
      fi
    done
  fi
  CGROUP="${PARENT_CGROUP}/bookclerk-envelope"
  if [[ -d "${CGROUP}" ]]; then
    fail "cgroup leaf ${CGROUP} already exists"
  fi
  if ! mkdir "${CGROUP}" 2>"${FILES}/cgroup-mkdir.err"; then
    fail "could not create child cgroup ${CGROUP} ($(cat "${FILES}/cgroup-mkdir.err")). Refusing to write limits on ${PARENT_CGROUP}."
  fi
  CREATED_LEAF=1
  write_controller() {
    local name="$1"
    local value="$2"
    local path="${CGROUP}/${name}"
    if ! printf '%s\n' "${value}" >"${path}" 2>"${FILES}/cgroup-write.err"; then
      fail "could not write ${path} ($(cat "${FILES}/cgroup-write.err")). Refusing host-wide numbers as the 1 GiB envelope."
    fi
  }
  write_controller memory.max 1073741824
  write_controller memory.swap.max 0
  write_controller cpu.max "100000 100000"
  echo $$ >"${CGROUP}/cgroup.procs" || fail "could not move the harness shell into ${CGROUP}"
fi
python3 "${LIMITS}" check "${CGROUP}/memory.max" "${CGROUP}/cpu.max" \
  || fail "measured cgroup is not a 1 GiB / one-core envelope"

cpu_max="$(tr -d '\n' <"${CGROUP}/cpu.max")"
memory_max="$(tr -d '\n' <"${CGROUP}/memory.max")"

affinity="$(python3 -c 'import os; print(len(os.sched_getaffinity(0)))')"
cpu_count="$(python3 -c 'import os; print(os.cpu_count() or 0)')"

# The local guest declares a job trigger and is spawned as the operator, which
# the session layer rejects. S3 enabled with no s3 guest satisfies "at least
# one destination" without that spawn. The 100k objects stay on disk.
python3 - "${FILES}/config.toml" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
lines = []
section = ""
for line in text.splitlines():
    stripped = line.strip()
    if stripped.startswith("[") and stripped.endswith("]"):
        section = stripped
    if section == "[output.local]" and stripped.startswith("enabled"):
        lines.append("enabled = false")
        continue
    lines.append(line)
body = "\n".join(lines).rstrip() + "\n"
if "[output.s3]" not in body:
    body += "\n[output.s3]\nenabled = true\nbucket = \"envelope-unused\"\n"
path.write_text(body, encoding="utf-8")
PY

du_bytes() {
  if [[ -e "$1" ]]; then
    du -sb "$1" | awk '{print $1}'
  else
    echo 0
  fi
}

object_root="${FILES}/objects"
cold_db="$(du_bytes "${FILES}/library.db")"
cold_wal="$(du_bytes "${FILES}/library.db-wal")"
cold_objects="$(du_bytes "${object_root}")"
cold_object_count="$(find "${object_root}" -type f 2>/dev/null | wc -l | tr -d ' ')"

# The job container is one cgroup for the release build, the seed, and this
# harness. File pages stay charged after those processes exit, so memory.current
# can already be the compiler and the 100k object files. Drop that cache before
# the daemon starts. A fresh child leaf never held it; this makes the accepted
# cgroup match that window. posix_fadvise does not need a nested cgroup.
drop_file_cache() {
  python3 - "${ROOT}/target" "${FILES}" <<'PY' || true
import os, sys
target, files = sys.argv[1], sys.argv[2]
advice = getattr(os, "POSIX_FADV_DONTNEED", None)
if advice is None or not hasattr(os, "posix_fadvise"):
    print("envelope: posix_fadvise unavailable; file cache stays charged", flush=True)
    raise SystemExit(0)
try:
    os.sync()
except OSError as err:
    print(f"envelope: sync before cache drop failed: {err}", flush=True)
count = 0
def drop(path):
    global count
    flags = os.O_RDONLY
    noatime = getattr(os, "O_NOATIME", 0)
    try:
        fd = os.open(path, flags | noatime)
    except OSError:
        try:
            fd = os.open(path, flags)
        except OSError:
            return
    try:
        os.posix_fadvise(fd, 0, 0, advice)
        count += 1
    except OSError:
        pass
    finally:
        os.close(fd)
for name in ("library.db", "library.db-wal", "library.db-shm"):
    path = os.path.join(files, name)
    if os.path.isfile(path):
        drop(path)
for root in (target, os.path.join(files, "objects")):
    if not os.path.isdir(root):
        continue
    for dirpath, _dirs, names in os.walk(root):
        for name in names:
            drop(os.path.join(dirpath, name))
print(f"envelope: dropped file cache on {count} files", flush=True)
PY
}

scratch_snapshot() {
  python3 - "$FILES" <<'PY'
import json, os, sys
root = sys.argv[1]
names = [
    "cache",
    "search_index",
    os.path.join("objects", ".bookclerk-list-index"),
    os.path.join("objects", ".bookclerk-stage"),
    os.path.join("objects", "stage-journal"),
]
def du(path):
    total = 0
    if not os.path.exists(path):
        return 0
    for dirpath, _dirs, files in os.walk(path):
        for name in files:
            try:
                total += os.path.getsize(os.path.join(dirpath, name))
            except OSError:
                pass
    return total
print(json.dumps({name: du(os.path.join(root, name)) for name in names}))
PY
}

reset_peak() {
  # Docker publishes memory.peak read-only. A failed write is not the gate;
  # anonymous memory after idle is. Silence the shell's read-only diagnostic.
  if { printf '0\n' >"${CGROUP}/memory.peak"; } 2>/dev/null; then
    echo 1
  else
    echo 0
  fi
}

sample_proc() {
  local pid="$1"
  local rss hwm rss_anon
  rss="$(awk '/^VmRSS:/ {print $2}' "/proc/${pid}/status")"
  hwm="$(awk '/^VmHWM:/ {print $2}' "/proc/${pid}/status")"
  rss_anon="$(awk '/^RssAnon:/ {print $2}' "/proc/${pid}/status")"
  python3 - "$CGROUP" "${rss:-0}" "${hwm:-0}" "${rss_anon}" <<'PY'
import json, sys
cgroup, rss_kb, hwm_kb = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
rss_anon_raw = sys.argv[4]
rss_anon_bytes = int(rss_anon_raw) * 1024 if rss_anon_raw else None
def read(name):
    try:
        return open(f"{cgroup}/{name}", encoding="utf-8").read()
    except OSError:
        return ""
stat = {}
for line in read("memory.stat").splitlines():
    parts = line.split()
    if len(parts) == 2 and parts[1].isdigit():
        stat[parts[0]] = int(parts[1])
def num(text):
    token = text.split()
    if not token or not token[0].isdigit():
        return None
    return int(token[0])
print(json.dumps({
    "vm_rss_bytes": rss_kb * 1024,
    "vm_hwm_bytes": hwm_kb * 1024,
    "rss_anon_bytes": rss_anon_bytes,
    "memory_current": num(read("memory.current")),
    "memory_peak": num(read("memory.peak")),
    "anon": stat.get("anon"),
    "file": stat.get("file"),
}))
PY
}

# Start the poller as a background job of this shell and store its pid in REPLY.
# Command substitution would give that loop the substitution's stdout pipe, and
# Bash would wait for EOF before the assignment returned. The .stop file is
# created only after the caller has the pid, so that wait never finishes.
start_anon_poll() {
  local out="$1"
  rm -f "${out}.stop"
  : >"${out}"
  (
    while [[ ! -f "${out}.stop" ]]; do
      sample_proc "${DAEMON_PID}" >>"${out}" || true
      sleep 0.25
    done
  ) >/dev/null &
  REPLY=$!
}

stop_anon_poll() {
  local pid="$1"
  local out="$2"
  : >"${out}.stop"
  wait "${pid}" 2>/dev/null || true
  sample_proc "${DAEMON_PID}" >>"${out}" || true
}

anon_window_max() {
  python3 - "$1" <<'PY'
import json, sys
anons, currents, rss_anons = [], [], []
path = sys.argv[1]
try:
    lines = open(path, encoding="utf-8")
except OSError:
    lines = []
for line in lines:
    line = line.strip()
    if not line:
        continue
    try:
        sample = json.loads(line)
    except json.JSONDecodeError:
        continue
    if isinstance(sample.get("anon"), int):
        anons.append(sample["anon"])
    if isinstance(sample.get("memory_current"), int):
        currents.append(sample["memory_current"])
    if isinstance(sample.get("rss_anon_bytes"), int):
        rss_anons.append(sample["rss_anon_bytes"])
print(json.dumps({
    "anon_max": max(anons) if anons else None,
    "memory_current_max": max(currents) if currents else None,
    "rss_anon_max": max(rss_anons) if rss_anons else None,
}))
PY
}

move_into_cgroup() {
  local pid="$1"
  if [[ "${CREATED_LEAF}" == 1 ]]; then
    echo "${pid}" >"${CGROUP}/cgroup.procs" || fail "could not move pid ${pid} into ${CGROUP}"
  fi
}

# A library that has been running has its works search index; without it the
# daemon builds it in a job that races the timed load. The seed built the
# library page index the same way.
prebuild_log="${FILES}/envelope-prebuild.log"
if ! BOOKCLERK_FILES_DIR="${FILES}" "${CLI}" library search --rebuild-index --limit 0 Title \
  >"${prebuild_log}" 2>&1; then
  cat "${prebuild_log}" >&2
  fail "search index prebuild failed"
fi

drop_file_cache
# From here a failed step still writes envelope-metrics.json.
if [[ -z "${ENVELOPE_CALIBRATION_WINDOW:-}" ]]; then
  METRICS_STARTED=1
fi

export BOOKCLERK_FILES_DIR="${FILES}"
log="${FILES}/bookclerkd-envelope.log"
: >"${log}"
start_ns="$(date +%s%N)"
"${DAEMON}" >"${log}" 2>&1 &
DAEMON_PID=$!
move_into_cgroup "${DAEMON_PID}"

health_ok=0
for _ in $(seq 1 120); do
  if curl -sf -o /dev/null "http://127.0.0.1:8787/health"; then
    health_ok=1
    break
  fi
  if ! kill -0 "${DAEMON_PID}" 2>/dev/null; then
    fail "bookclerkd exited before /health; see ${log}"
  fi
  sleep 0.5
done
[[ "${health_ok}" == 1 ]] || fail "GET /health did not return 200 within 60s; see ${log}"
end_ns="$(date +%s%N)"
startup_ms="$(( (end_ns - start_ns) / 1000000 ))"
# Best-effort. The container peak is read-only and still includes the seed.
reset_peak >/dev/null
sleep 10
idle_json="$(sample_proc "${DAEMON_PID}")"
media_line="$(grep -m1 'media pool:' "${log}" || true)"
token="$("${CLI}" daemon token | head -n 1)"
[[ -n "${token}" ]] || fail "bookclerk daemon token returned an empty token"

set +e
host_row="$(python3 - "${FILES}/library.db" <<'PY'
import json, sqlite3, sys, urllib.request
try:
    uri = "file:" + urllib.request.pathname2url(sys.argv[1]) + "?mode=ro"
    con = sqlite3.connect(uri, uri=True, timeout=5)
    con.row_factory = sqlite3.Row
    row = con.execute(
        "SELECT logical_cpus, cpu_max_quota_us, cpu_max_period_us, memory_max_bytes, "
        "memory_current_bytes, memory_anon_bytes, files_dir_free_bytes, scratch_bytes "
        "FROM nodes ORDER BY heartbeat_at DESC LIMIT 1"
    ).fetchone()
    print(json.dumps(dict(row) if row else {}))
except Exception as err:
    print(err, file=sys.stderr)
    raise SystemExit(1)
PY
)"
host_rc=$?
set -e
if [[ "${host_rc}" != 0 || -z "${host_row}" ]]; then
  echo "envelope: could not read nodes.logical_cpus (exit ${host_rc})" >&2
  host_row="{}"
fi

run_phase() {
  local phase="$1"
  local out="$2"
  ENVELOPE_PHASE="${phase}" ENVELOPE_PHASE_OUT="${out}" BOOKCLERK_ENVELOPE_TOKEN="${token}" python3 - "${FILES}" <<'PY'
import json, os, random, sys, threading, time, urllib.error, urllib.parse, urllib.request
files = sys.argv[1]
token = os.environ["BOOKCLERK_ENVELOPE_TOKEN"]
base = "http://127.0.0.1:8787"
auth = {"Authorization": f"Bearer {token}"}
phase = os.environ["ENVELOPE_PHASE"]
out = os.environ["ENVELOPE_PHASE_OUT"]

sample_error = {"shown": False}

def fetch(path, authed):
    headers = auth if authed else {}
    req = urllib.request.Request(base + path, headers=headers, method="GET")
    started = time.perf_counter()
    total = None
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            body = resp.read()
            code = resp.status
    except urllib.error.HTTPError as err:
        code = err.code
        body = err.read()
    except urllib.error.URLError as err:
        code = 0
        body = str(err.reason).encode()
    except TimeoutError as err:
        code = 0
        body = str(err).encode()
    except OSError as err:
        code = 0
        body = str(err).encode()
    if code != 200 and not sample_error["shown"]:
        sample_error["shown"] = True
        text = body.decode("utf-8", "replace")
        if len(text) > 500:
            text = text[:500] + "...(truncated)"
        print(
            f"envelope: sample non-200 status={code} path={path} body={text!r}",
            file=sys.stderr,
        )
    if code == 200 and path.startswith("/api/library/works"):
        try:
            total = len(json.loads(body).get("works") or [])
        except (json.JSONDecodeError, AttributeError):
            total = None
    return code, (time.perf_counter() - started) * 1000, total

def get_json(path):
    """One authed GET decoded as JSON, or None when it fails."""
    req = urllib.request.Request(base + path, headers=auth, method="GET")
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            return json.loads(resp.read())
    except (OSError, ValueError):
        return None

def deep_cursor(skip=8000):
    """`next_cursor` after the first `skip` works in title order, or None."""
    cursor, read = None, 0
    while read < skip:
        path = "/api/library/works?limit=200"
        if cursor:
            path += "&cursor=" + urllib.parse.quote(cursor, safe="")
        page = get_json(path)
        if not page:
            return None
        read += len(page.get("works") or [])
        cursor = page.get("next_cursor")
        if not cursor:
            return None
    return cursor

def works_ready():
    """True once no index rebuild is pending and the works routes answer."""
    jobs = get_json("/api/jobs")
    if not isinstance(jobs, list):
        return False
    rebuilding = any(
        job.get("kind") in ("search_index_rebuild", "library_index_rebuild")
        and job.get("status") in ("pending", "running")
        for job in jobs
    )
    if rebuilding:
        return False
    page = get_json("/api/library/works?limit=1")
    hits = get_json("/api/library/works?q=Title&limit=1")
    return bool(page and page.get("works")) and bool(hits and hits.get("works"))

def percentile(values, p):
    if not values:
        return None
    ordered = sorted(values)
    index = min(len(ordered) - 1, max(0, int(round((p / 100) * (len(ordered) - 1)))))
    return ordered[index]

DEEP_PAGE = "GET /api/library/works?limit=40&cursor=(8000 in)"

def routes():
    """The timed routes; the deep page follows a cursor 8,000 works in."""
    cursor = deep_cursor()
    if not cursor:
        # An empty cursor would time the first page under the deep label.
        print("envelope: no works cursor 8000 in; the library is too small", file=sys.stderr)
        sys.exit(1)
    deep = "/api/library/works?limit=40&cursor=" + urllib.parse.quote(cursor, safe="")
    return [
        ("GET /health", "/health", False),
        ("GET /api/status", "/api/status", True),
        ("GET /api/jobs", "/api/jobs", True),
        ("GET /api/library/works?limit=40", "/api/library/works?limit=40", True),
        ("GET /api/library/works?limit=40&sort=author", "/api/library/works?limit=40&sort=author", True),
        ("GET /api/library/works?limit=40&status=acquired", "/api/library/works?limit=40&status=acquired", True),
        ("GET /api/library/works?account=envelope-b&limit=40", "/api/library/works?account=envelope-b&limit=40", True),
        (DEEP_PAGE, deep, True),
        ("GET /api/library/works?q=Title&limit=40", "/api/library/works?q=Title&limit=40", True),
        ("GET /api/library/works?q=Title&limit=8", "/api/library/works?q=Title&limit=8", True),
    ]

def time_route(path, authed, samples=40, clients=4):
    latencies, errors, totals = [], [], []
    lock = threading.Lock()
    def worker(n):
        local, local_err, local_totals = [], [], []
        for _ in range(n):
            code, ms, total = fetch(path, authed)
            local.append(ms)
            if code != 200:
                local_err.append(code)
            if total is not None:
                local_totals.append(total)
        with lock:
            latencies.extend(local)
            errors.extend(local_err)
            totals.extend(local_totals)
    each = max(1, samples // clients)
    threads = [threading.Thread(target=worker, args=(each,)) for _ in range(clients)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    return {
        "samples": len(latencies),
        "errors": len(errors),
        "p50_ms": percentile(latencies, 50),
        "p95_ms": percentile(latencies, 95),
        "min_works": min(totals) if totals else None,
    }

def mix_for(seconds, include_search):
    pages = [
        "/api/library/works?limit=40",
        "/api/library/works?limit=40&sort=author",
        "/api/library/works?limit=40&sort=added",
        "/api/library/works?limit=40&status=acquired",
        "/api/library/works?account=envelope-b&limit=40",
    ]
    buckets, errors = {}, 0
    lock = threading.Lock()
    stop = time.perf_counter() + seconds
    def worker(client):
        nonlocal errors
        # Fixed per-client operation streams let paired calibration runs
        # present the same workload without coupling request timing.
        rng = random.Random(client) if os.environ.get("ENVELOPE_CALIBRATION_WINDOW") else random
        while time.perf_counter() < stop:
            roll = rng.random()
            if roll < 0.70:
                path, name = rng.choice(pages), "works_page"
            elif roll < 0.85:
                path, name = "/api/status", "GET /api/status"
            elif roll < 0.95:
                path, name = "/api/jobs", "GET /api/jobs"
            elif include_search:
                path, name = "/api/library/works?q=Title&limit=40", "GET /api/library/works?q=Title"
            else:
                path, name = rng.choice(pages), "works_page"
            code, ms, _total = fetch(path, True)
            with lock:
                buckets.setdefault(name, []).append(ms)
                if code != 200:
                    errors += 1
    threads = [threading.Thread(target=worker, args=(client,)) for client in range(4)]
    started = time.perf_counter()
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    summary, total = {}, 0
    for name, values in buckets.items():
        total += len(values)
        summary[name] = {"samples": len(values), "p50_ms": percentile(values, 50), "p95_ms": percentile(values, 95)}
    return {"elapsed_s": time.perf_counter() - started, "requests": total, "errors": errors, "routes": summary}

if phase == "wait-works":
    # The daemon rebuilds its works page index and works search index in
    # jobs after it starts; the timed routes need both.
    deadline = time.monotonic() + 900
    ready = works_ready()
    while not ready and time.monotonic() < deadline:
        time.sleep(2)
        ready = works_ready()
    report = {"ready": ready}
    if not ready:
        print("envelope: works index not ready after 900 s", file=sys.stderr)
elif phase == "routes":
    report = {name: time_route(path, authed) for name, path, authed in routes()}
elif phase == "mix-pages":
    # Pages only. q=Title runs after the rebuilds commit, when the indexes are real.
    report = mix_for(60, False)
else:
    report = mix_for(60, True)
with open(out, "w", encoding="utf-8") as fh:
    json.dump(report, fh)
PY
}

# Calibration takes two successive measurements in the same fresh daemon.
# Each scenario starts this script separately, so neither API-only nor rebuild
# inherits the other scenario's work. Ordinary CI keeps its existing windows.
if [[ -n "${ENVELOPE_CALIBRATION_WINDOW:-}" ]]; then
  out="${ENVELOPE_CALIBRATION_DIR:?}"
  case "${ENVELOPE_CALIBRATION_WINDOW}" in
    api|api_with_rebuild) ;;
    *) fail "unknown calibration window: ${ENVELOPE_CALIBRATION_WINDOW}" ;;
  esac
  run_phase wait-works "${out}/ready.json"
  python3 -c 'import json, sys; sys.exit(0 if json.load(open(sys.argv[1]))["ready"] else 1)' "${out}/ready.json"
  printf '%s\n' "${cpu_max}" >"${out}/cpu.max"
  printf '%s\n' "${memory_max}" >"${out}/memory.max"
  for cache in cold warm; do
    poll="${out}/${cache}-samples.jsonl"
    start_anon_poll "${poll}"
    poll_pid="${REPLY}"
    rebuild_pid=""
    status=0
    if [[ "${ENVELOPE_CALIBRATION_WINDOW}" == api_with_rebuild ]]; then
      "${CLI}" library search --rebuild-index --limit 0 Title >"${out}/${cache}-rebuild.log" 2>&1 &
      rebuild_pid=$!
      move_into_cgroup "${rebuild_pid}"
    fi
    # Both scenarios use the page/status/jobs mix, so changes to search hit
    # rates cannot explain a difference between the rebuild and API-only.
    run_phase mix-pages "${out}/${cache}.json" || status=1
    if [[ -n "${rebuild_pid}" ]]; then
      wait "${rebuild_pid}" || status=1
      grep -q 'works search index rebuilt: 10000 work(s)' "${out}/${cache}-rebuild.log" || status=1
    fi
    stop_anon_poll "${poll_pid}" "${poll}"
    anon_window_max "${poll}" >"${out}/${cache}-memory.json"
    [[ "${status}" == 0 ]] || fail "incomplete ${cache} ${ENVELOPE_CALIBRATION_WINDOW} window"
  done
  exit 0
fi

scratch_before_rebuild="$(scratch_snapshot)"
peak_reset_rebuild="$(reset_peak)"
rebuild_poll="${FILES}/envelope-anon-rebuild.jsonl"
start_anon_poll "${rebuild_poll}"
rebuild_poll_pid="${REPLY}"
rebuild_log="${FILES}/rebuild-envelope.log"
rebuild_start_ns="$(date +%s%N)"
# `query` is required. Title matches the seeded titles once the index commits.
"${CLI}" library search --rebuild-index --limit 0 Title >"${rebuild_log}" 2>&1 &
REBUILD_PID=$!
move_into_cgroup "${REBUILD_PID}"
run_phase mix-pages "${FILES}/envelope-mix-rebuild.json" &
MIX_PID=$!
set +e
wait "${REBUILD_PID}"
REBUILD_RC=$?
rebuild_end_ns="$(date +%s%N)"
wait "${MIX_PID}"
MIX_REBUILD_RC=$?
set -e
rebuild_ms="$(( (rebuild_end_ns - rebuild_start_ns) / 1000000 ))"
indexed="$(sed -n 's/works search index rebuilt: \([0-9]*\) work(s)/\1/p' "${rebuild_log}" | head -n 1)"
indexed="${indexed:-0}"
stop_anon_poll "${rebuild_poll_pid}" "${rebuild_poll}"
rebuild_window="$(anon_window_max "${rebuild_poll}")"
rebuild_sample="$(sample_proc "${DAEMON_PID}")"
scratch_after="$(scratch_snapshot)"
if [[ "${REBUILD_RC}" != 0 ]]; then
  echo "envelope: search rebuild failed" >&2
  if [[ -f "${rebuild_log}" ]]; then
    echo "----- ${rebuild_log} -----" >&2
    cat "${rebuild_log}" >&2
    echo "----- end ${rebuild_log} -----" >&2
  else
    echo "envelope: ${rebuild_log} was not written" >&2
  fi
fi
if [[ "${MIX_REBUILD_RC}" != 0 ]]; then
  echo "envelope: rebuild-window load failed" >&2
fi

# The timed routes read the works indexes, which the daemon builds in jobs.
set +e
run_phase wait-works "${FILES}/envelope-wait-works.json"
WAIT_RC=$?
if ! python3 -c 'import json, sys; sys.exit(0 if json.load(open(sys.argv[1])).get("ready") else 1)' "${FILES}/envelope-wait-works.json"; then
  WAIT_RC=1
fi
set -e
if [[ "${WAIT_RC}" != 0 ]]; then
  echo "envelope: works index rebuild did not finish" >&2
fi

scratch_before="$(scratch_snapshot)"
peak_reset_api="$(reset_peak)"
api_poll="${FILES}/envelope-anon-api.jsonl"
start_anon_poll "${api_poll}"
api_poll_pid="${REPLY}"
set +e
run_phase routes "${FILES}/envelope-routes.json"
ROUTES_RC=$?
run_phase mix "${FILES}/envelope-mix.json"
API_MIX_RC=$?
set -e
stop_anon_poll "${api_poll_pid}" "${api_poll}"
api_window="$(anon_window_max "${api_poll}")"
api_sample="$(sample_proc "${DAEMON_PID}")"
db_after_api="$(du_bytes "${FILES}/library.db")"
wal_after_api="$(du_bytes "${FILES}/library.db-wal")"

write_metrics
echo "envelope metrics written to ${METRICS}"
python3 "${ROOT}/scripts/bench/assert_envelope.py" "${METRICS}"
status=0
if [[ "${REBUILD_RC}" != 0 || "${MIX_REBUILD_RC}" != 0 || "${WAIT_RC}" != 0 || "${ROUTES_RC}" != 0 || "${API_MIX_RC}" != 0 ]]; then
  status=1
fi
exit "${status}"
