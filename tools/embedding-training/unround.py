"""Which matrices to leave in full precision so every check text agrees: unround.py <tag>  (needs onnx/<tag>-float.onnx)."""

import os, sys
from onnxruntime.quantization import QuantType, quantize_dynamic
from check64 import run

t = sys.argv[1]
F = run(f"onnx/{t}-float.onnx")
B = ["/layers.3/mlp/Wo/MatMul"]
import onnx

N = [n.name for n in onnx.load(f"onnx/{t}-float.onnx").graph.node if n.op_type == "MatMul"]
M = [n for n in N if "/layers." in n]
print(len(M), "matrices")


def go(x):
    q = f"onnx/{t}-try.onnx"
    quantize_dynamic(
        f"onnx/{t}-float.onnx",
        q,
        op_types_to_quantize=["MatMul"],
        weight_type=QuantType.QInt8,
        per_channel=True,
        reduce_range=True,
        nodes_to_exclude=B + x,
        extra_options={"MatMulConstBOnly": True},
    )
    c = (F * run(q)).sum(1)
    return c.min(), c.mean(), os.path.getsize(q) / 2**20


print("standard least %.4f mean %.4f MB %.1f" % go([]))
R = []
for m in M:
    if m in B or not m.endswith(
        ("Wo/MatMul", "Wi/MatMul", "Wqkv/MatMul", "out_proj/MatMul", "attn/Wqkv/MatMul")
    ):
        continue
    R.append((*go([m]), m))
for r in sorted(R, reverse=True)[:6]:
    print("%.4f %.4f %.1f %s" % r)
top = [r[3] for r in sorted(R, reverse=True)]
best = [top[0]]
for k in range(4):  # greedy: add the matrix that helps the worst text most
    c = go(best)
    print("%d left %.4f mean %.4f MB %.1f" % (len(best), *c), best, flush=True)
    if c[0] >= 0.991:
        break
    best.append(max((go(best + [m]), m) for m in top if m not in best)[1])
