"""What the shipped form costs: pack8.py <model.pt or "stock"> <tag> [more matrices to leave unrounded, comma separated], on the processor.

Puts the trained weights into the published ONNX graph (every float weight is found by its value in stock Bekko; the token
table is frozen, so its 8-bit rows stay), rounds it as scripts/model_packs.py does, and scores both forms on every
measure. Writes onnx/<tag>-float.onnx, onnx/<tag>-int8.onnx and lines <tag>-float and <tag>-int8 in runs.jsonl."""

import os, sys

os.environ["CUDA_VISIBLE_DEVICES"] = ""
src, tag = sys.argv[1:3]
EXTRA = sys.argv[3].split(",") if len(sys.argv) > 3 else []
import numpy as np, onnx, onnxruntime as ort, torch
from onnx import numpy_helper as nh
from onnxruntime.quantization import QuantType, quantize_dynamic
from safetensors.torch import load_file
from tokenizers import Tokenizer

STOCK = {k: v.float().numpy() for k, v in load_file("bekko/model.safetensors").items()}
NEW = (
    STOCK
    if src == "stock"
    else {k: v.float().cpu().numpy() for k, v in torch.load(src, map_location="cpu").items()}
)
m = onnx.load("onnx/model.onnx")
used = set()
assert np.array_equal(
    NEW["embeddings.tok_embeddings.weight"], STOCK["embeddings.tok_embeddings.weight"]
), "the token table changed"
for i in m.graph.initializer:
    a = nh.to_array(i)
    if a.dtype != np.float32 or a.size < 100 or i.name.startswith("static_small"):
        continue
    hit = [
        (k, t)
        for k, v in STOCK.items()
        for t in ((0, 1) if v.ndim == 2 else (0,))
        if (v.T if t else v).shape == a.shape and np.array_equal(v.T if t else v, a)
    ]
    assert len(hit) == 1, (i.name, hit)
    k, t = hit[0]
    used.add(k)
    i.CopyFrom(nh.from_array(np.ascontiguousarray(NEW[k].T if t else NEW[k]), i.name))
assert used == set(STOCK) - {"embeddings.tok_embeddings.weight"}, set(STOCK) - used
F, Q = f"onnx/{tag}-float.onnx", f"onnx/{tag}-int8.onnx"
onnx.save(m, F)
quantize_dynamic(
    F,
    Q,
    op_types_to_quantize=["MatMul"],
    weight_type=QuantType.QInt8,
    per_channel=True,
    reduce_range=True,
    nodes_to_exclude=["/layers.3/mlp/Wo/MatMul", *EXTRA],
    extra_options={"MatMulConstBOnly": True},
)
print("MB", os.path.getsize(F) >> 20, os.path.getsize(Q) >> 20, flush=True)
T = Tokenizer.from_file("onnx/tokenizer.json")
T.no_padding()
T.no_truncation()


def runner(path):
    o = ort.SessionOptions()
    o.intra_op_num_threads = 4
    s = ort.InferenceSession(path, o, providers=["CPUExecutionProvider"])
    names = [i.name for i in s.get_inputs()]

    def run(X):
        X = list(X)
        ids = [e.ids if len(e.ids) <= 512 else e.ids[:511] + e.ids[-1:] for e in T.encode_batch(X)]
        out = np.zeros((len(X), 384), np.float32)
        order = np.argsort([len(i) for i in ids], kind="stable")
        for b in range(0, len(order), 16):  # one length order, small batches: little padding
            J = order[b : b + 16]
            w = max(len(ids[j]) for j in J)
            a = np.zeros((len(J), w), np.int64)
            k = np.zeros_like(a)
            for r, j in enumerate(J):
                a[r, : len(ids[j])] = ids[j]
                k[r, : len(ids[j])] = 1
            f = {"input_ids": a, "attention_mask": k, "token_type_ids": np.zeros_like(a)}
            h = s.run(["last_hidden_state"], {n: f[n] for n in names})[0]
            out[J] = (h * k[..., None]).sum(1) / k.sum(1)[:, None]
        return out / np.linalg.norm(out, axis=1, keepdims=True)

    return run


code = open("train_gpu.py").read()
code = (
    code[: code.index("if a.epochs == 0:")]
    .replace('device="cuda"', 'device="cpu"')
    .replace("guard()", "")
    .replace('map_location="cuda"', 'map_location="cpu"')
)
import json

L = json.load(open("vec/books.json"))
O = np.load("vec/owner.npy")
R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}
P = [p["text"][:1800] for b in L for p in R[b["item"]]["passages"]]
assert len(P) == len(O)
V = {}
for form, path in (("float", F), ("int8", Q)):
    sys.argv = ["train_gpu.py", "--tag", f"{tag}-{form}", "--epochs", "0"]
    G = {"__file__": os.path.abspath("train_gpu.py"), "__name__": "x"}
    exec(compile(code, "train_gpu.py", "exec"), G)
    G["embed_all"] = run = runner(path)
    G["save"](G["evaluate"](True))
    D = run([b["text"] for b in L])
    np.save(f"vec/{tag}-{form}-description.npy", D)
    X = run(P)
    C = np.stack([X[O == i].mean(0) for i in range(len(L))])
    np.save(f"vec/{tag}-{form}-content.npy", C / np.linalg.norm(C, axis=1, keepdims=True))
    V[form] = np.concatenate([D, X[::8]])
c = (V["float"] * V["int8"]).sum(1)
print(
    "agreement of vectors: mean %.4f, lowest %.4f, 1st percentile %.4f"
    % (c.mean(), c.min(), np.percentile(c, 1)),
    len(c),
)
print("PACK8-DONE", tag, flush=True)
