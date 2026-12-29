// Turns search words into the vector the catalog's own vectors are compared
// with (docs/adr/global-catalog.md#search-words-to-a-vector). Only our other
// Workers reach it, through a service binding to the SearchWords entrypoint.
//
// The words are used for the one call and never logged or stored.

import { WorkerEntrypoint } from "cloudflare:workers";

import module from "./build/search_words.wasm";
import { MissingFile, SearchModel, type ModelPlace } from "./model-files.ts";
import { searchWords } from "./search-text.ts";

/** The Worker's bindings and settings (wrangler.toml). */
export interface Env {
  /** The bucket that holds the model. */
  readonly MODELS: R2Bucket;
  /** The model's id. */
  readonly MODEL: string;
  /** SHA-256 of its `model.json`. */
  readonly MODEL_SHA256: string;
}

/**
 * What a call answers: the vector and which model made it; `invalid` for a
 * search without words; or `not_loaded` while the bucket has no model.
 */
export type VectorReply =
  | {
      readonly ok: true;
      /** The model's id. */
      readonly model: string;
      /** Its revision, which the compared vectors must share. */
      readonly revision: string;
      /** The vector, of length one. */
      readonly vector: Float32Array<ArrayBuffer>;
    }
  | { readonly ok: false; readonly reason: "invalid" | "not_loaded" };

/** The model this isolate runs, loading or loaded. */
let live: { readonly sha256: string; readonly model: Promise<SearchModel> } | undefined;

/**
 * The model, loaded on an isolate's first call and kept.
 *
 * @param place - Where it is.
 * @param ctx - The call's context, which keeps a load going when its own
 *   caller leaves, since other calls may wait for it.
 * @returns The model.
 */
function loaded(place: ModelPlace, ctx: ExecutionContext): Promise<SearchModel> {
  if (live?.sha256 === place.sha256) return live.model;
  const model = SearchModel.load(module, place);
  live = { sha256: place.sha256, model };
  ctx.waitUntil(model.catch(forget(model)));
  return model;
}

/**
 * Drops a model that failed, so the next call loads it afresh.
 *
 * @param model - The model.
 * @returns A handler for its failure.
 */
function forget(model: Promise<SearchModel>): () => void {
  return () => {
    if (live?.model === model) live = undefined;
  };
}

/** Search words to vectors, for our own Workers. */
export class SearchWords extends WorkerEntrypoint<Env> {
  /**
   * The vector of some search words.
   *
   * @param text - The words, in any language.
   * @returns The vector and its model.
   */
  async vector(text: string): Promise<VectorReply> {
    const words = searchWords(text);
    if (words === "") return { ok: false, reason: "invalid" };
    const { MODELS: bucket, MODEL: name, MODEL_SHA256: sha256 } = this.env;
    const model = loaded({ bucket, model: name, sha256 }, this.ctx);
    try {
      const { files, vector } = await model.then(async (m) => ({
        files: m.files,
        vector: await m.vector(words),
      }));
      return { ok: true, model: files.model, revision: files.revision, vector };
    } catch (error) {
      if (error instanceof MissingFile) return { ok: false, reason: "not_loaded" };
      // A stopped module cannot run again.
      if (error instanceof WebAssembly.RuntimeError) forget(model)();
      throw error;
    }
  }
}

export default {
  /** No page or route is served here. */
  fetch: () => new Response("Not found\n", { status: 404 }),
} satisfies ExportedHandler<Env>;
