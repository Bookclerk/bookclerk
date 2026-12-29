"""Transcribes samples of audio files with faster-whisper; resumable. Everything stays on this machine.

Usage: whisper_run.py <books.jsonl> <out folder> [limit]
Each line of books.jsonl: {"id", "parts": [[path, seconds], ...]}, parts in listening order. Two samples of
10 minutes are taken: from 5% in, and from the middle. Files are only read, through ffmpeg."""

import json, os, subprocess, sys, time, numpy as np

src, out = sys.argv[1:3]
limit = int(sys.argv[3]) if len(sys.argv) > 3 else 0
SAMPLE = 600


def clip(parts, start, want):
    """Audio of `want` seconds from `start` over the parts laid end to end, 16 kHz mono."""
    got = []
    at = 0.0
    for path, secs in parts:
        if start < at + secs and want > 0:
            off = max(0.0, start - at)
            n = min(want, secs - off)
            p = subprocess.run(
                [
                    "ffmpeg",
                    "-nostdin",
                    "-v",
                    "error",
                    "-threads",
                    "1",
                    "-ss",
                    f"{off:.2f}",
                    "-t",
                    f"{n:.2f}",
                    "-i",
                    path,
                    "-vn",
                    "-ac",
                    "1",
                    "-ar",
                    "16000",
                    "-f",
                    "f32le",
                    "-",
                ],
                capture_output=True,
            )
            if p.returncode:
                raise RuntimeError(p.stderr.decode(errors="replace")[-300:])
            got.append(np.frombuffer(p.stdout, np.float32))
            want -= n
            start += n
        at += secs
    return np.concatenate(got) if got else np.zeros(0, np.float32)


def spans(total):
    if total <= 2 * SAMPLE:
        return [(0.0, total)]
    a = 0.05 * total
    b = max(a + SAMPLE, total / 2 - SAMPLE / 2)
    return [(a, SAMPLE), (b, min(SAMPLE, total - b))]


def busy():
    """Free GPU memory in MiB, so a game or another job is never crowded out."""
    return int(
        subprocess.check_output(
            ["nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"]
        ).split()[0]
    )


if __name__ == "__main__":
    while busy() < 3500:
        print("GPU busy, waiting", flush=True)
        time.sleep(300)
    from faster_whisper import WhisperModel, BatchedInferencePipeline

    m = BatchedInferencePipeline(
        WhisperModel("large-v3-turbo", device="cuda", compute_type="int8_float16", cpu_threads=2)
    )
    books = [json.loads(l) for l in open(src)]
    t0 = time.time()
    n = audio = 0
    for b in books:
        path = f"{out}/{b['id'].replace('/', '_')}.json"
        if os.path.exists(path):
            continue
        try:
            total = sum(s for _, s in b["parts"])
            r = {"id": b["id"], "seconds": total, "samples": []}
            for start, want in spans(total):
                x = clip(b["parts"], start, want)
                audio += len(x) / 16000
                seg, info = m.transcribe(x, batch_size=8, vad_filter=True)
                r["samples"].append(
                    {
                        "start": start,
                        "seconds": want,
                        "language": info.language,
                        "text": " ".join(s.text.strip() for s in seg),
                    }
                )
            open(path + ".tmp", "w").write(json.dumps(r, ensure_ascii=False))
            os.replace(path + ".tmp", path)
            n += 1
        except Exception as e:
            print("failed", b["id"], type(e).__name__, str(e)[:200], flush=True)
            continue
        print(
            n,
            "books",
            f"{n / (time.time() - t0) * 3600:.0f} books/h, {audio / (time.time() - t0):.0f}x real time",
            flush=True,
        )
        while busy() < 700:
            print("GPU tight, pausing", flush=True)
            time.sleep(120)
        if limit and n >= limit:
            break
    print("done", n, f"{time.time() - t0:.0f}s", flush=True)
