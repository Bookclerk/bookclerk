"""The shipped pack's own check on its 64 texts: least cosine of the 8-bit graph against the 32-bit one. check64.py <tag>..."""

import json, sys
import numpy as np, onnxruntime as ort
from tokenizers import Tokenizer

T = Tokenizer.from_file("onnx/tokenizer.json")
T.no_padding()
T.enable_truncation(512)
X = [T.encode(x["text"]).ids for x in json.load(open("check-texts.json"))]


def run(p):
    o = ort.SessionOptions()
    o.intra_op_num_threads = 1
    s = ort.InferenceSession(p, o, providers=["CPUExecutionProvider"])
    n = {i.name for i in s.get_inputs()}
    V = []
    for i in X:
        f = {
            "input_ids": np.array([i], np.int64),
            "attention_mask": np.ones((1, len(i)), np.int64),
            "token_type_ids": np.zeros((1, len(i)), np.int64),
        }
        v = s.run(["last_hidden_state"], {k: f[k] for k in n})[0][0].mean(0)
        V.append(v / np.linalg.norm(v))
    return np.stack(V)


for t in sys.argv[1:] if __name__ == "__main__" else []:
    c = (run(f"onnx/{t}-float.onnx") * run(f"onnx/{t}-int8.onnx")).sum(1)
    print(
        t,
        "texts",
        len(c),
        "least %.4f mean %.4f" % (c.min(), c.mean()),
        "under 0.992:",
        int((c < 0.992).sum()),
        "under 0.99:",
        int((c < 0.99).sum()),
        "lowest at",
        np.argsort(c)[:3].tolist(),
    )
