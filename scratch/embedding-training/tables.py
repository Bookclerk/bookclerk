"""Prints the Markdown tables of RESULTS.md from the result files: tables.py bakeoff|combine|judge|runs [tag prefix]"""
import json, os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
def rows(n):
    p = next(p for p in (f"{HERE}/{n}.jsonl", f"{HERE}/results/{n}.jsonl") if os.path.exists(p)); return [json.loads(l) for l in open(p)]
def pct(x): return "" if x is None else f"{100 * x:.1f}"
def table(head, body):
    print("| " + " | ".join(head) + " |\n|" + "---|" * len(head)); [print("| " + " | ".join(map(str, b)) + " |") for b in body]
W = ["wiki_en", "wiki_es", "wiki_fr", "wiki_de", "wiki_en_de", "wiki_en_es", "wiki_match_en_es"]; WH = ["en", "es", "fr", "de", "en→de", "en→es", "match en→es"]
T = ["seed5_p10", "knn_p10", "dev_knn"]; TH = ["test, five-book", "test, one book", "dev"]
if __name__ == "__main__":
    k = sys.argv[1]
    if k == "bakeoff": table(["Model", "Weights", "Instruction", *TH, *WH, "Texts/s", "Peak GiB"], [[r["model"].split("/")[1], r["quant"], r["instr"] or "none", *[pct(r[c]) for c in T + W], r["texts_s"], round(r["peak_mib"] / 1024, 1)] for r in rows(k)])
    if k == "combine": table(["Pair", *TH, *WH], [[" + ".join(r["pair"]), *[pct(r[c]) for c in T + W]] for r in rows(k)])
    if k == "judge": table(["Judge", "Weights", "Before", "After", "Blend", "All 30", "Best possible", "Pairs/s", "Peak GiB"], [[r["model"].split("/")[1], r["quant"], *[pct(r[c]) for c in ("before_p10", "after_p10", "blend_p10", "all30", "ceiling_p10")], r["pairs_s"], round(r["peak_mib"] / 1024, 1)] for r in rows(k)])
    if k == "runs":
        pre = sys.argv[2] if len(sys.argv) > 2 else ""; full = "--full" in sys.argv
        C = ["dev_knn", "dev_knn_128", "test_seed5_p10", "test_seed5_p10_128", "test_knn_p10", "test_listing_r1", "title_en_de_r1", "title_en_es_r1", "title_en_fr_r1", *W]
        H = ["dev", "dev 128", "test, five-book", "same, 128", "test, one book", "listing", "title de", "title es", "title fr", *WH]
        if not full: C, H = C[:2], H[:2]
        table(["Run", "Books", "Epoch", "Batch", "LR", "val KL", *H], [[r["tag"], r.get("rows", ""), r.get("epoch", ""), r["bs"], r["lr"], r.get("val_kl", ""), *[pct(r.get(c)) for c in C]] for r in rows(k) if r["tag"].startswith(pre)])
