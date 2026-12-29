"""Reading the catalog's record files: ids, rows and file lists shared by the export scripts."""

import glob, hashlib
import pyarrow as pa, pyarrow.compute as pc, pyarrow.parquet as pq

pa.set_cpu_count(2)
A32 = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"


def fmt(letter, key):
    v = int(key, 16)
    s = ""
    for _ in range(26):
        s = A32[v & 31] + s
        v >>= 5
    return letter + s


def olid(k):
    return hashlib.sha256(("bookclerk-catalog:ol:" + k.split("/")[-1]).encode()).digest()[:16].hex()


def files(d, lim=None):
    return sorted(glob.glob(d + "/*.parquet"))[:lim]


def rows(f, kinds, cols=("key", "name", "kind")):
    t = pq.read_table(f, columns=list(cols), use_threads=False)
    return t.filter(pc.is_in(t["kind"], pa.array(kinds, t["kind"].type)))
