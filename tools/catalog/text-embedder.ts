// The Durable Object whose Container turns texts into vectors for the
// podcasts' queues (docs/adr/global-catalog.md#the-embedding-container).
//
// The Container runs the model as native code (crates/bookclerk-text-vectors,
// embed.Dockerfile), which takes a fraction of the computing the same model
// needs as Wasm in a Worker. It starts with the first call and stops once
// none came for a while. It has no network and no credentials.

import { Container } from "@cloudflare/containers";

import { embedAnswer, MAX_EMBED_REPLY } from "./embed-answer.ts";
import type { TextVectorsService } from "./episode-embed.ts";
import { JOB_PORT } from "./import-object.ts";
import { readBounded } from "./wikidata-job-protocol.ts";
import type { Env } from "./worker.ts";

/** The embedding Container. */
export class TextEmbedder extends Container<Env> implements TextVectorsService {
  /** The server's port. */
  override defaultPort = JOB_PORT;
  /** Memory is paid for while it waits, and a start takes only seconds. */
  override sleepAfter = "1m";
  /** The model is in the image. */
  override enableInternet = false;

  /**
   * The vectors of some texts.
   *
   * @param texts - At most 64 texts, together at most 400,000 UTF-16 units.
   * @returns One vector a text, or why there are none. While the Container
   *   starts or its instances are all in use that is an answer like any other,
   *   and the queue asks again later.
   */
  async embed(texts: readonly string[]): ReturnType<TextVectorsService["embed"]> {
    const response = await this.containerFetch(
      "http://embedder/embed",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ texts }),
      },
      JOB_PORT,
    );
    if (!response.ok) {
      await response.body?.cancel();
      return { ok: false, reason: `the Container answered HTTP ${response.status}` };
    }
    const bytes = await readBounded(response, MAX_EMBED_REPLY);
    return embedAnswer(response.headers, bytes, texts.length);
  }
}

/**
 * The service over the Container's binding. All callers share one instance.
 *
 * @param namespace - The binding; undefined where it is not deployed.
 * @returns The service, or undefined without a binding.
 */
export function textEmbedder(
  namespace: DurableObjectNamespace<TextEmbedder> | undefined,
): TextVectorsService | undefined {
  return namespace === undefined
    ? undefined
    : { embed: async (texts) => namespace.getByName("embedder").embed(texts) };
}
