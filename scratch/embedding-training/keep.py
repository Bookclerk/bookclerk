"""Which layers to leave in full precision so the 8-bit form passes the shipped check: keep.py <tag>"""
import json, os, sys
import numpy as np, onnx
from onnxruntime.quantization import QuantType, quantize_dynamic
import check64 as c
tag = sys.argv[1]; F = f"onnx/{tag}-float.onnx"; B = "/layers.3/mlp/Wo/MatMul"; ref = c.run(F); m = onnx.load(F); init = {i.name for i in m.graph.initializer}
N = [n.name for n in m.graph.node if n.op_type == "MatMul" and any(i in init for i in n.input)]; del m; print(len(N), N)
L = json.load(open("vec/books.json")); more = [c.T.encode(b["text"]).ids for b in L[:200]]
def go(keep, out="onnx/try.onnx"):
    quantize_dynamic(F, out, op_types_to_quantize=["MatMul"], weight_type=QuantType.QInt8, per_channel=True, reduce_range=True, nodes_to_exclude=keep, extra_options={"MatMulConstBOnly": True}); s = (ref * c.run(out)).sum(1); return s.min(), s.mean(), os.path.getsize(out) / 1e6
R = []
for n in N:
    if n != B: r = go([B, n]); R.append((r, n)); print("%.4f %.4f %.1f MB" % r, n, flush=True)
R.sort(reverse=True); a, b = R[0][1], R[1][1]; print("two more", a, b, go([B, a, b])); print("base", go([B]))
c.X = more; ref = c.run(F); print("200 library descriptions: base", go([B]), "with", a, go([B, a])); print("KEEP-DONE")
