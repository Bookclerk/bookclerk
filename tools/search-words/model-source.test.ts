import assert from "node:assert/strict";

import { describe, it } from "vitest";

import { blobUrl, modelFiles, pinnedModel, tokenUrl } from "./model-source.ts";

const SHA = "ab".repeat(32);
const toml = `[vars]\nMODEL = "m-1"\nMODEL_SHA256 = "${SHA}"\n\nbucket_name = "models"\n`;

/** A description listing one digest for each file. */
const description = (over: Record<string, unknown> = {}): string =>
  JSON.stringify({
    tokenizer: { model: { file: "t.fb", sha256: SHA } },
    graph: { model: { file: "core.onnx", sha256: SHA } },
    base_rows: { pack: { file: "base.rows", sha256: SHA } },
    ...over,
  });

describe("pinnedModel", () => {
  it("reads the model, its digest and the bucket", () => {
    assert.deepEqual(pinnedModel(toml), { model: "m-1", sha256: SHA, bucket: "models" });
  });

  it("refuses a missing or malformed setting", () => {
    assert.throws(() => pinnedModel(toml.replace(SHA, "ab")), /MODEL_SHA256/);
    assert.throws(() => pinnedModel(toml.replace("m-1", "../m")), /MODEL/);
    assert.throws(() => pinnedModel(toml.replace("bucket_name", "name")), /bucket_name/);
  });
});

describe("modelFiles", () => {
  it("lists the files the Worker reads", () => {
    const files = modelFiles(description()).map(({ file }) => file);
    assert.deepEqual(files, ["t.fb", "core.onnx", "base.rows"]);
  });

  it("refuses a description without one, or with a name that is a path", () => {
    assert.throws(() => modelFiles(description({ graph: {} })));
    const model = { file: "../core.onnx", sha256: SHA };
    assert.throws(() => modelFiles(description({ graph: { model } })));
  });
});

describe("the registry's addresses", () => {
  it("name the model's repository", () => {
    assert.equal(
      tokenUrl("m-1"),
      "https://ghcr.io/token?scope=repository:bookclerk/models/m-1:pull",
    );
    assert.equal(
      blobUrl("m-1", SHA),
      `https://ghcr.io/v2/bookclerk/models/m-1/blobs/sha256:${SHA}`,
    );
  });
});
