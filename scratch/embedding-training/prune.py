"""Frees hf/ of models that are done: prune.py [repo ...]. Removes the named repos, then every shared blob no repo links to."""
import glob, os, shutil, sys
HUB = os.path.join(os.path.dirname(os.path.abspath(__file__)), "hf", "hub")
for r in sys.argv[1:]: shutil.rmtree(os.path.join(HUB, "models--" + r.replace("/", "--")))
used = {os.path.realpath(os.path.join(d, f)) for m in glob.glob(HUB + "/*--*") for d, _, fs in os.walk(m) for f in fs}
freed = 0
for d, _, fs in os.walk(os.path.join(HUB, "blobs")):
    for f in fs:
        p = os.path.join(d, f)
        if os.path.realpath(p.removesuffix(".refs")) not in used and not f.startswith(".") and not f.endswith((".incomplete", ".lock")): freed += os.path.getsize(p); print("remove", p, os.path.getsize(p) >> 20, "MiB"); os.remove(p)
print("freed", freed >> 30, "GiB")
