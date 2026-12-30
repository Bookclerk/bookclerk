// The Wasm module (crates/bookclerk-search-words) as a typed object: a model
// loaded from its files, the blocks of the token table some words need, and
// their vector. No input or output: worker.ts and model-files.ts read.

/** The functions the module exports (src/exports.rs says what each does). */
interface Exports {
  /** The module's memory. */
  readonly memory: WebAssembly.Memory;
  /** Makes room for a call's input and says where. */
  readonly words_input: (length: number) => number;
  /** Where the last answer starts. */
  readonly words_output: () => number;
  /** The last answer's length in bytes. */
  readonly words_output_len: () => number;
  /** Takes one part of a model. */
  readonly words_load: (part: number) => number;
  /** Answers the blocks a text needs. */
  readonly words_plan: (role: number) => number;
  /** Answers a text's vector. */
  readonly words_vector: (role: number) => number;
}

/** The parts of a model `words_load` takes, by number. */
const PART = { manifest: 0, rowsStart: 1, rowsHead: 2, tokenizer: 3, graph: 4, finish: 5 } as const;

/** What a text is to the model, by the number the calls take. */
const ROLE = { query: 0, document: 1 } as const;

/** What a text is to the model: search words, or a text to be found. */
export type Role = keyof typeof ROLE;

/** Bytes at the start of the base rows that say how long their head is. */
export const ROWS_START_BYTES = 16;

/** What a model's description says about its files. */
export interface ModelFiles {
  /** The model's id. */
  readonly model: string;
  /** The model's revision, as the embedder plugin reports it. */
  readonly revision: string;
  /** Numbers per vector. */
  readonly dimensions: number;
  /** Name of the tokenizer file. */
  readonly tokenizer: string;
  /** Name of the graph file. */
  readonly graph: string;
  /** Name of the base rows file. */
  readonly rows: string;
}

/** A stretch of the base rows file. */
export interface Block {
  /** Where it starts, in bytes. */
  readonly offset: number;
  /** Its length in bytes. */
  readonly bytes: number;
}

/** The module refused a call; the message is its reason. */
export class EngineError extends Error {
  override readonly name = "EngineError";
}

const utf8 = new TextEncoder();
const text8 = new TextDecoder();

/** One instance of the module and the model in it. */
export class Engine {
  readonly #exports: Exports;

  /**
   * Starts the module without a model.
   *
   * @param module - The compiled module.
   */
  constructor(module: WebAssembly.Module) {
    // The module imports nothing, and its exports are the crate's.
    this.#exports = new WebAssembly.Instance(module, {}).exports as unknown as Exports;
  }

  /**
   * Writes a call's input, makes the call and copies its answer out.
   *
   * @param parts - The input, in pieces.
   * @param call - The call.
   * @returns The answer.
   * @throws EngineError with the module's reason when it refuses.
   */
  #call(parts: readonly Uint8Array[], call: () => number): Uint8Array<ArrayBuffer> {
    const length = parts.reduce((sum, part) => sum + part.length, 0);
    let at = this.#exports.words_input(length);
    // The memory's buffer changes when it grows, so it is looked up anew.
    const memory = new Uint8Array(this.#exports.memory.buffer);
    for (const part of parts) {
      memory.set(part, at);
      at += part.length;
    }
    const refused = call() !== 0;
    const start = this.#exports.words_output();
    const answer = new Uint8Array(this.#exports.memory.buffer).slice(
      start,
      start + this.#exports.words_output_len(),
    );
    if (refused) throw new EngineError(text8.decode(answer));
    return answer;
  }

  /**
   * Takes one part of a model.
   *
   * @param part - Which part.
   * @param bytes - Its bytes.
   * @returns The answer, as text.
   */
  #load(part: keyof typeof PART, bytes: Uint8Array): string {
    return text8.decode(this.#call([bytes], () => this.#exports.words_load(PART[part])));
  }

  /**
   * Starts loading a model with its description.
   *
   * @param bytes - `model.json`, its digest already checked.
   * @returns The files to read.
   */
  manifest(bytes: Uint8Array): ModelFiles {
    // The module wrote it from a checked description.
    return JSON.parse(this.#load("manifest", bytes)) as ModelFiles;
  }

  /**
   * Length of the base rows' head.
   *
   * @param start - The file's first ROWS_START_BYTES bytes.
   * @returns The length in bytes.
   */
  rowsHeadBytes(start: Uint8Array): number {
    return Number(this.#load("rowsStart", start));
  }

  /**
   * Takes the base rows' head.
   *
   * @param bytes - The head.
   */
  rowsHead(bytes: Uint8Array): void {
    this.#load("rowsHead", bytes);
  }

  /**
   * Takes the tokenizer.
   *
   * @param bytes - The file.
   */
  tokenizer(bytes: Uint8Array): void {
    this.#load("tokenizer", bytes);
  }

  /**
   * Takes the graph.
   *
   * @param bytes - The file.
   */
  graph(bytes: Uint8Array): void {
    this.#load("graph", bytes);
  }

  /** Ends loading: every part is in. */
  finish(): void {
    this.#load("finish", new Uint8Array());
  }

  /**
   * The blocks of the base rows a text needs.
   *
   * @param words - The text.
   * @param role - What it is.
   * @returns The blocks, each once, in file order.
   */
  plan(words: string, role: Role): Block[] {
    const answer = this.#call([utf8.encode(words)], () => this.#exports.words_plan(ROLE[role]));
    return JSON.parse(text8.decode(answer)) as Block[];
  }

  /**
   * The vector of a text.
   *
   * @param words - The text, as `plan` got it.
   * @param role - What it is, as `plan` got it.
   * @param blocks - The bytes of the blocks `plan` named, in its order.
   * @returns The vector, of length one.
   */
  vector(words: string, role: Role, blocks: readonly Uint8Array[]): Float32Array<ArrayBuffer> {
    const text = utf8.encode(words);
    const length = new Uint8Array(4);
    new DataView(length.buffer).setUint32(0, text.length, true);
    const answer = this.#call([length, text, ...blocks], () =>
      this.#exports.words_vector(ROLE[role]),
    );
    // Workers run on little-endian machines, as Wasm memory is.
    return new Float32Array(answer.buffer);
  }
}
