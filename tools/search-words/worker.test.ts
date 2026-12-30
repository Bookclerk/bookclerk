import assert from "node:assert/strict";

import { createExecutionContext, waitOnExecutionContext } from "cloudflare:test";
import { env as testEnv } from "cloudflare:workers";
import { beforeEach, describe, it } from "vitest";

import { MAX_BATCH_CHARS, MAX_BATCH_TEXTS } from "./batch.ts";
import module from "./build/search_words.wasm";
import { Engine, EngineError } from "./engine.ts";
import { MAX_BLOCKS, SearchModel } from "./model-files.ts";
import { MAX_WORDS, searchWords } from "./search-text.ts";
import worker, { SearchWords, TextVectors, type Env } from "./worker.ts";

/** What vitest.config.ts binds. */
interface TestEnv extends Env {
  /** The tiny model's files, in Base64 by name. */
  readonly TINY: Readonly<Record<string, string>>;
  /** SHA-256 of its `model.json`. */
  readonly TINY_SHA256: string;
  /** Texts and the vectors the tiny model's formula gives them. */
  readonly EXPECTED: readonly (readonly [string, readonly number[]])[];
  /** The embedder plugin's models. */
  readonly OFFERS: {
    readonly default: string;
    readonly models: Readonly<Record<string, { readonly model_json: { readonly sha256: string } }>>;
  };
}

const bindings = testEnv as unknown as TestEnv;

/** One file of the tiny model. */
const tiny = (name: string): Uint8Array<ArrayBuffer> =>
  Uint8Array.fromBase64(bindings.TINY[name] ?? "");

/** A bucket that also counts what is read from it. */
function counted(bucket: R2Bucket): { bucket: R2Bucket; reads: string[] } {
  const reads: string[] = [];
  const get = (key: string, options?: R2GetOptions): Promise<R2ObjectBody | null> => {
    reads.push(key);
    return bucket.get(key, options);
  };
  return { bucket: { get } as unknown as R2Bucket, reads };
}

/** Puts the tiny model in the bucket under a digest, with some files changed. */
async function publish(sha256: string, changed: Record<string, Uint8Array | null> = {}) {
  for (const name of Object.keys(bindings.TINY)) {
    const key = `tiny/${sha256}/${name}`;
    const bytes = changed[name] === undefined ? tiny(name) : changed[name];
    if (bytes === null) await bindings.MODELS.delete(key);
    else await bindings.MODELS.put(key, bytes);
  }
}

/** The entrypoint over the tiny model. */
function entrypoint(over: Partial<Env> = {}): { words: SearchWords; ctx: ExecutionContext } {
  const ctx = createExecutionContext();
  const env = {
    MODELS: bindings.MODELS,
    MODEL: "tiny",
    MODEL_SHA256: bindings.TINY_SHA256,
    ...over,
  };
  return { words: new SearchWords(ctx, env), ctx };
}

/** Asserts two vectors are equal within float rounding. */
function close(found: Float32Array, wanted: readonly number[]): void {
  assert.equal(found.length, wanted.length);
  wanted.forEach((n, i) => assert.ok(Math.abs(n - (found[i] ?? NaN)) < 1e-5));
}

/** A changed copy of some bytes. */
function flipped(bytes: Uint8Array, at: number): Uint8Array {
  const copy = bytes.slice();
  copy[at] = (copy[at] ?? 0) ^ 1;
  return copy;
}

beforeEach(() => publish(bindings.TINY_SHA256));

describe("SearchWords", () => {
  it("answers not_loaded until the bucket has the model, then loads it", async () => {
    await publish(bindings.TINY_SHA256, { "core.onnx": null });
    const before = entrypoint();
    assert.deepEqual(await before.words.vector("a ring"), { ok: false, reason: "not_loaded" });
    await waitOnExecutionContext(before.ctx);

    await publish(bindings.TINY_SHA256);
    const reply = await entrypoint().words.vector("a ring");
    assert.ok(reply.ok);
    assert.equal(reply.model, "tiny");
    assert.match(reply.revision, /./);
  });

  it("gives the vectors the model's formula defines, also side by side", async () => {
    const { words } = entrypoint();
    const texts = bindings.EXPECTED.filter(([text]) => text !== "");
    const replies = await Promise.all(texts.map(([text]) => words.vector(` ${text}\n`)));
    replies.forEach((reply, i) => {
      assert.ok(reply.ok);
      close(reply.vector, texts[i]?.[1] ?? []);
    });
  });

  it("refuses a search without words", async () => {
    assert.deepEqual(await entrypoint().words.vector(" \n"), { ok: false, reason: "invalid" });
  });

  it("reports a model.json that is not the pinned one, and loads again after", async () => {
    const other = "0".repeat(64);
    await publish(other);
    const { words, ctx } = entrypoint({ MODEL_SHA256: other });
    await assert.rejects(words.vector("a ring"), /pinned/);
    await waitOnExecutionContext(ctx);
    assert.ok((await entrypoint().words.vector("a ring")).ok);
  });

  it("loads the model afresh after the module stopped", async () => {
    const { load } = SearchModel;
    const sha256 = "1".repeat(64);
    const stopped = { vector: () => Promise.reject(new WebAssembly.RuntimeError("unreachable")) };
    SearchModel.load = () => Promise.resolve(stopped as unknown as SearchModel);
    try {
      await assert.rejects(entrypoint({ MODEL_SHA256: sha256 }).words.vector("a ring"), /unreach/);
    } finally {
      SearchModel.load = load;
    }
    // Read from the bucket again, where this digest has nothing.
    const { words, ctx } = entrypoint({ MODEL_SHA256: sha256 });
    assert.deepEqual(await words.vector("a ring"), { ok: false, reason: "not_loaded" });
    await waitOnExecutionContext(ctx);
  });

  it("cuts long searches between characters", () => {
    assert.equal(searchWords(`  ${"a".repeat(MAX_WORDS + 5)}`), "a".repeat(MAX_WORDS));
    assert.equal(searchWords(`${"a".repeat(MAX_WORDS - 1)}😀`), "a".repeat(MAX_WORDS - 1));
  });
});

describe("TextVectors", () => {
  /** The batch entrypoint over the tiny model. */
  const batch = (over: Partial<Env> = {}): TextVectors =>
    new TextVectors(createExecutionContext(), {
      MODELS: bindings.MODELS,
      MODEL: "tiny",
      MODEL_SHA256: bindings.TINY_SHA256,
      ...over,
    });

  it("gives each text the vector the model's formula defines, in order", async () => {
    const texts = bindings.EXPECTED.filter(([text]) => text !== "");
    const reply = await batch().embed(texts.map(([text]) => text));
    assert.ok(reply.ok);
    assert.equal(reply.model, "tiny");
    assert.equal(reply.vectors.length, texts.length);
    reply.vectors.forEach((vector, i) => close(vector, texts[i]?.[1] ?? []));
  });

  it("adds a kind to its text", async () => {
    const [[a = "", va = []] = [], [b = "", vb = []] = []] = bindings.EXPECTED;
    const reply = await batch().embed([`${a}\u{1e}${b}`]);
    assert.ok(reply.ok);
    const sum = va.map((n, i) => n + (vb[i] ?? 0));
    const length = Math.hypot(...sum);
    close(
      reply.vectors[0] ?? new Float32Array(),
      sum.map((n) => n / length),
    );
  });

  it("refuses a batch over the limits, and one with a blank text", async () => {
    const invalid = { ok: false, reason: "invalid" };
    const words = batch();
    assert.deepEqual(await words.embed([]), invalid);
    assert.deepEqual(await words.embed(["a", " "]), invalid);
    assert.deepEqual(await words.embed(["a", "a".repeat(MAX_BATCH_CHARS)]), invalid);
    assert.deepEqual(await words.embed(Array(MAX_BATCH_TEXTS + 1).fill("a")), invalid);
  });

  it("answers not_loaded while the bucket has no model", async () => {
    const reply = await batch({ MODEL_SHA256: "2".repeat(64) }).embed(["a ring"]);
    assert.deepEqual(reply, { ok: false, reason: "not_loaded" });
  });
});

describe("SearchModel", () => {
  const place = () => ({ model: "tiny", sha256: bindings.TINY_SHA256 });

  it("reads a row block once", async () => {
    const { bucket, reads } = counted(bindings.MODELS);
    const model = await SearchModel.load(module, { bucket, ...place() });
    assert.equal(reads.length, 5);
    await model.vector("a ring");
    const after = reads.length;
    assert.ok(after > 5);
    await model.vector("a ring");
    assert.equal(reads.length, after);
    assert.ok(MAX_BLOCKS * 4096 <= 4 * 1024 * 1024);
  });

  it("lets go of the blocks used longest ago", async () => {
    const { bucket, reads } = counted(bindings.MODELS);
    const model = await SearchModel.load(module, { bucket, ...place() }, 0);
    const first = await model.vector("a ring");
    const after = reads.length;
    assert.deepEqual(await model.vector("a ring"), first);
    assert.ok(reads.length > after);
  });

  it("refuses files that are not the ones described", async () => {
    for (const name of ["tokenizer.spm.fb", "core.onnx", "base.rows"]) {
      await publish(bindings.TINY_SHA256, { [name]: flipped(tiny(name), 20) });
      await assert.rejects(
        SearchModel.load(module, { bucket: bindings.MODELS, ...place() }),
        EngineError,
      );
    }
  });

  it("refuses a row block that changed after the model loaded", async () => {
    const model = await SearchModel.load(module, { bucket: bindings.MODELS, ...place() });
    const rows = tiny("base.rows");
    await publish(bindings.TINY_SHA256, {
      "base.rows": flipped(rows, rows.length - 1).fill(0, 2700),
    });
    await assert.rejects(model.vector("a ring"), EngineError);
  });
});

describe("Engine", () => {
  it("refuses calls without a model", () => {
    const engine = new Engine(module);
    assert.throws(() => engine.plan("a ring", "query"), EngineError);
    assert.throws(() => engine.graph(new Uint8Array(3)), EngineError);
    assert.throws(() => engine.manifest(new Uint8Array(3)), EngineError);
  });
});

describe("the Worker", () => {
  it("serves nothing over HTTP", () => {
    assert.equal(worker.fetch().status, 404);
  });

  it("runs the model the embedder plugin offers by default", () => {
    // MODEL and MODEL_SHA256 come from wrangler.toml here.
    assert.equal(bindings.MODEL, bindings.OFFERS.default);
    assert.equal(
      bindings.MODEL_SHA256,
      bindings.OFFERS.models[bindings.OFFERS.default]?.model_json.sha256,
    );
  });
});
