// Turns texts into the vectors the catalog compares
// (docs/adr/global-catalog.md#search-words-to-a-vector): the words someone
// searches for (SearchWords), and the texts of books and episodes that
// changed (TextVectors). Only our other Workers reach it, through a service
// binding to one of the two entrypoints.
//
// A text is used for the one call and never logged or stored.

import { WorkerEntrypoint } from "cloudflare:workers";

import module from "./build/search_words.wasm";
import { embedTexts, MAX_BATCH_TEXTS, MAX_BATCH_CHARS } from "./batch.ts";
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

/**
 * What a batch answers: a vector a text and which model made them;
 * `invalid` for a batch over the limits; or `not_loaded` while the bucket
 * has no model.
 */
export type BatchReply =
  | {
      readonly ok: true;
      /** The model's id. */
      readonly model: string;
      /** Its revision. */
      readonly revision: string;
      /** One vector a text, in the texts' order. */
      readonly vectors: Float32Array<ArrayBuffer>[];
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

/**
 * Runs a call on the model.
 *
 * @param env - The Worker's settings.
 * @param ctx - The call's context.
 * @param use - The call.
 * @returns Its answer, or `not_loaded` while the bucket has no model.
 */
async function withModel<T>(
  env: Env,
  ctx: ExecutionContext,
  use: (model: SearchModel) => Promise<T>,
): Promise<T | { readonly ok: false; readonly reason: "not_loaded" }> {
  const model = loaded({ bucket: env.MODELS, model: env.MODEL, sha256: env.MODEL_SHA256 }, ctx);
  try {
    return await use(await model);
  } catch (error) {
    if (error instanceof MissingFile) return { ok: false, reason: "not_loaded" };
    // A stopped module cannot run again.
    if (error instanceof WebAssembly.RuntimeError) forget(model)();
    throw error;
  }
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
    return withModel(this.env, this.ctx, async (model) => {
      const vector = await model.vector(words);
      return {
        ok: true as const,
        model: model.files.model,
        revision: model.files.revision,
        vector,
      };
    });
  }
}

/** Texts to be found to vectors, a batch at a time, for our own Workers. */
export class TextVectors extends WorkerEntrypoint<Env> {
  /**
   * The vectors of some texts, each made as a library makes its own
   * books' (batch.ts).
   *
   * @param texts - 1 to MAX_BATCH_TEXTS texts, none blank, of at most
   *   MAX_BATCH_CHARS UTF-16 units together. A text may hold CHUNK_MARK and KIND_MARK.
   * @returns The vectors and their model.
   */
  async embed(texts: readonly string[]): Promise<BatchReply> {
    if (
      texts.length === 0 ||
      texts.length > MAX_BATCH_TEXTS ||
      texts.reduce((sum, text) => sum + text.length, 0) > MAX_BATCH_CHARS ||
      texts.some((text) => text.trim() === "")
    )
      return { ok: false, reason: "invalid" };
    return withModel(this.env, this.ctx, async (model) => {
      const vectors = await embedTexts(texts, (text) => model.vector(text, "document"));
      const { model: name, revision } = model.files;
      return { ok: true as const, model: name, revision, vectors };
    });
  }
}

export default {
  /** No page or route is served here. */
  fetch: () => new Response("Not found\n", { status: 404 }),
} satisfies ExportedHandler<Env>;
