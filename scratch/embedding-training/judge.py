"""Judge trial: judge.py <reranker|chat> <tag> <model> <fp16|4bit> <teacher vectors, e.g. q4-genre>

For 300 dev books, re-ranks each one's 30 nearest (other authors only) by the teacher and compares
same-label precision at 10. Pair scores go to vec/judge-<tag>.npy, so a stopped run goes on."""
import sys
from gpu import *
kind, tag, name, quant, teacher = sys.argv[1:6]; NQ, NC, B = 300, 30, 4
lab = np.array([x["label"] for x in DEV]); D = [x["text"] for x in DEV]
V = np.load(f"vec/{teacher}-dev.npy").astype(np.float32); V /= np.linalg.norm(V, axis=1, keepdims=True)
S = block_same_author(V @ V.T, [x["authors"] for x in DEV])
Q = np.random.RandomState(11).choice(len(DEV), NQ, replace=False); C = np.argsort(-S[Q], 1)[:, :NC]
pairs = [(int(q), int(c)) for q, row in zip(Q, C) for c in row]
path = f"vec/judge-{tag}-{teacher}.npy"
out = np.load(path) if os.path.exists(path) else np.full(len(pairs), np.nan, np.float32)
guard()
from transformers import AutoTokenizer, AutoModelForCausalLM, BitsAndBytesConfig
tok = AutoTokenizer.from_pretrained(name, padding_side="left")
if tok.pad_token_id is None: tok.pad_token = tok.eos_token
kw = {"dtype": torch.float16 if quant == "fp16" else torch.bfloat16, "device_map": {"": 0}}
if quant == "4bit": kw["quantization_config"] = BitsAndBytesConfig(load_in_4bit=True, bnb_4bit_quant_type="nf4", bnb_4bit_compute_dtype=torch.bfloat16)
if kind == "chat" and "gemma-4" in name:
    from transformers import AutoModelForImageTextToText as Auto
else: Auto = AutoModelForCausalLM
m = Auto.from_pretrained(name, **kw).eval()
RP = '<|im_start|>system\nJudge whether the Document meets the requirements based on the Query and the Instruct provided. Note that the answer can only be "yes" or "no".<|im_end|>\n<|im_start|>user\n'
RS = "<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"
def prompt(a, b):
    if kind == "reranker": return f"{RP}<Instruct>: Given a book, find books that a reader of it would also enjoy\n<Query>: {a}\n<Document>: {b}{RS}"
    msg = f"Two books are described below.\n\nBOOK A\n{a}\n\nBOOK B\n{b}\n\nA reader enjoyed Book A. How much would the same reader enjoy Book B? Judge by genre, themes, tone and audience. Answer with one digit from 1 (not at all) to 9 (very much) and nothing else."
    return tok.apply_chat_template([{"role": "user", "content": msg}], tokenize=False, add_generation_prompt=True, enable_thinking=False)
ids = [tok.encode(d, add_special_tokens=False)[-1] for d in (["no", "yes"] if kind == "reranker" else list("123456789"))]
val = torch.tensor([0.0, 1.0] if kind == "reranker" else [float(i) for i in range(1, 10)], device="cuda")
todo = [i for i in range(len(pairs)) if np.isnan(out[i])]; todo.sort(key=lambda i: -len(D[pairs[i][0]]) - len(D[pairs[i][1]]))
t0 = time.time(); mass = []
with torch.inference_mode():
    for k in range(0, len(todo), B):
        idx = todo[k:k + B]; b = tok([prompt(D[pairs[i][0]], D[pairs[i][1]]) for i in idx], padding=True, return_tensors="pt", add_special_tokens=False).to("cuda")
        L = m(**b, logits_to_keep=1, use_cache=False).logits[:, -1].float(); P = L[:, ids].softmax(-1); out[idx] = (P * val).sum(-1).cpu().numpy()
        mass.append(float(L.softmax(-1)[:, ids].sum(-1).mean()))
        if k // B % 50 == 49: np.save(path, out); print(k, len(todo), f"{(k + B) / (time.time() - t0):.1f} pairs/s", flush=True); guard()
np.save(path, out); dt = time.time() - t0
J = out.reshape(NQ, NC); hit = lab[C] == lab[Q][:, None]; T = np.take_along_axis(S[Q], C, 1)
z = lambda X: (X - X.mean(1, keepdims=True)) / (X.std(1, keepdims=True) + 1e-6)
p = lambda X: round(float(np.mean(np.take_along_axis(hit, np.argsort(-X, 1, kind="stable")[:, :10], 1))), 4)
r = {"tag": tag, "model": name, "quant": quant, "teacher": teacher, "before_p10": p(T), "after_p10": p(J), "blend_p10": p(z(J) + z(T)), "all30": round(float(hit.mean()), 4), "ceiling_p10": round(float(np.minimum(hit.sum(1), 10).mean() / 10), 4),
     "answer_mass": round(float(np.mean(mass)), 3) if mass else None, "pairs_s": round(len(todo) / dt, 2) if todo else None, "peak_mib": torch.cuda.max_memory_reserved() >> 20}
open("judge.jsonl", "a").write(json.dumps(r) + "\n"); print(json.dumps(r), flush=True)
