// Sans-IO reader of what the embedding Container answers (text-embedder.ts).
// The Container works on texts anyone may have written, so its answer is
// checked like any other input.

import type { TextVectorsService } from "./episode-embed.ts";
import { MAX_DIMS, MIN_DIMS, MODEL_PATTERN, REVISION_PATTERN } from "./vector-files.ts";

/** Longest answer read, in bytes: 64 vectors of MAX_DIMS numbers. */
export const MAX_EMBED_REPLY = 64 * MAX_DIMS * 4;

/** An answer of the model's service. */
type Answer = Awaited<ReturnType<TextVectorsService["embed"]>>;

/**
 * Reads the vectors of an answer: little-endian 32-bit floats, one vector
 * after another, with the model named in the headers.
 *
 * @param headers - The answer's headers.
 * @param bytes - Its body; undefined when it was longer than MAX_EMBED_REPLY.
 * @param count - How many texts were sent.
 * @returns The vectors, or that the answer is malformed.
 */
export function embedAnswer(
  headers: Pick<Headers, "get">,
  bytes: Uint8Array | undefined,
  count: number,
): Answer {
  const malformed: Answer = { ok: false, reason: "the Container's answer is malformed" };
  const model = headers.get("x-model") ?? "";
  const revision = headers.get("x-revision") ?? "";
  if (bytes === undefined || !MODEL_PATTERN.test(model) || !REVISION_PATTERN.test(revision))
    return malformed;
  if (count === 0)
    return bytes.length === 0 ? { ok: true, model, revision, vectors: [] } : malformed;
  const dims = bytes.length / 4 / count;
  if (!Number.isInteger(dims) || dims < MIN_DIMS || dims > MAX_DIMS) return malformed;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  const vectors = Array.from({ length: count }, (_, text) =>
    Float32Array.from({ length: dims }, (_, i) => view.getFloat32((text * dims + i) * 4, true)),
  );
  return vectors.every((vector) => vector.every(Number.isFinite))
    ? { ok: true, model, revision, vectors }
    : malformed;
}
