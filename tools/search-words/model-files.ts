// The model the Worker runs: loaded from its bucket once, then only the
// token rows some words need are read, a 4 KB block at a time.

import { Engine, ROWS_START_BYTES, type Block, type ModelFiles, type Role } from "./engine.ts";

/** Row blocks kept in memory: at most 4 MB, the rows of the commonest tokens. */
export const MAX_BLOCKS = 1024;

/** Where a model is. */
export interface ModelPlace {
  /** The bucket. */
  readonly bucket: R2Bucket;
  /** The model's id. */
  readonly model: string;
  /** SHA-256 of its `model.json`, in lowercase hex. */
  readonly sha256: string;
}

/** A file of the model is not in the bucket. */
export class MissingFile extends Error {
  override readonly name = "MissingFile";
}

/**
 * Reads an object, or a stretch of one.
 *
 * @param place - Where the model is.
 * @param file - The file's name.
 * @param range - The stretch wanted; without it, the whole file.
 * @returns The bytes.
 * @throws MissingFile when the bucket has no such object.
 */
async function read(
  place: ModelPlace,
  file: string,
  range?: { offset: number; length: number },
): Promise<Uint8Array> {
  const key = `${place.model}/${place.sha256}/${file}`;
  const object = await place.bucket.get(key, range === undefined ? {} : { range });
  if (object === null) throw new MissingFile(`the bucket has no ${key}`);
  return new Uint8Array(await object.arrayBuffer());
}

/**
 * SHA-256 of some bytes.
 *
 * @param bytes - The bytes.
 * @returns The digest in lowercase hex.
 */
async function sha256(bytes: Uint8Array): Promise<string> {
  return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)).toHex();
}

/** A model ready to turn words into vectors. */
export class SearchModel {
  readonly #engine: Engine;
  readonly #place: ModelPlace;
  readonly #maxBlocks: number;
  /** The row blocks read last, oldest first, by offset. */
  readonly #blocks = new Map<number, Uint8Array>();
  /** What the model is. */
  readonly files: ModelFiles;

  private constructor(engine: Engine, place: ModelPlace, files: ModelFiles, maxBlocks: number) {
    this.#engine = engine;
    this.#place = place;
    this.files = files;
    this.#maxBlocks = maxBlocks;
  }

  /**
   * Loads a model.
   *
   * @param module - The compiled Wasm module.
   * @param place - Where the model is.
   * @param maxBlocks - Row blocks kept in memory.
   * @returns The model.
   * @throws MissingFile when the bucket lacks a file, EngineError when a
   *   file is not the one described.
   */
  static async load(
    module: WebAssembly.Module,
    place: ModelPlace,
    maxBlocks: number = MAX_BLOCKS,
  ): Promise<SearchModel> {
    const manifest = await read(place, "model.json");
    if ((await sha256(manifest)) !== place.sha256)
      throw new Error("model.json is not the pinned one");
    const engine = new Engine(module);
    const files = engine.manifest(manifest);
    const head = async (): Promise<void> => {
      const start = await read(place, files.rows, { offset: 0, length: ROWS_START_BYTES });
      const length = engine.rowsHeadBytes(start);
      engine.rowsHead(await read(place, files.rows, { offset: 0, length }));
    };
    // Each file goes to the module as it arrives and is then let go.
    await Promise.all([
      head(),
      read(place, files.tokenizer).then((bytes) => engine.tokenizer(bytes)),
      read(place, files.graph).then((bytes) => engine.graph(bytes)),
    ]);
    engine.finish();
    return new SearchModel(engine, place, files, maxBlocks);
  }

  /**
   * One row block, from memory or the bucket.
   *
   * @param block - Which block.
   * @returns Its bytes. The module checks them.
   */
  async #block({ offset, bytes }: Block): Promise<Uint8Array> {
    const held = this.#blocks.get(offset);
    const found = held ?? (await read(this.#place, this.files.rows, { offset, length: bytes }));
    // Set last, so the block dropped first is the one used longest ago.
    this.#blocks.delete(offset);
    this.#blocks.set(offset, found);
    for (const oldest of this.#blocks.keys()) {
      if (this.#blocks.size <= this.#maxBlocks) break;
      this.#blocks.delete(oldest);
    }
    return found;
  }

  /**
   * The vector of a text.
   *
   * @param words - The text.
   * @param role - What it is to the model.
   * @returns The vector, of length one.
   */
  async vector(words: string, role: Role = "query"): Promise<Float32Array<ArrayBuffer>> {
    const blocks = await Promise.all(
      this.#engine.plan(words, role).map((block) => this.#block(block)),
    );
    return this.#engine.vector(words, role, blocks);
  }
}
