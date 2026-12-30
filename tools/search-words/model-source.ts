// Where a published model's files are (docs/internals/model-packs.md): blobs
// of a GitHub Container Registry repository, each named by its SHA-256. The
// Worker pins the digest of `model.json`, which lists every other file's, so
// one digest fixes the whole model. No input or output:
// scripts/publish-model.ts fetches and uploads.

/** A file of a model. */
export interface ModelFile {
  /** Its name. */
  readonly file: string;
  /** Its SHA-256, in lowercase hex. */
  readonly sha256: string;
}

/** The registry that holds the models. */
const REGISTRY = "https://ghcr.io";

/** The repository each model has one below. */
const REPOSITORY = "bookclerk/models";

/** A model's id. */
const MODEL_ID = /^[a-z0-9][a-z0-9-]{0,39}$/;

/** A file's name: no folder, and nothing a shell or a URL reads otherwise. */
const FILE_NAME = /^[A-Za-z0-9_][A-Za-z0-9._-]{0,99}$/;

/** A SHA-256 in lowercase hex. */
const SHA256 = /^[0-9a-f]{64}$/;

/**
 * The model wrangler.toml names.
 *
 * @param toml - Its text.
 * @returns The model's id, the digest of its `model.json` and the bucket.
 * @throws Error when one of them is missing or malformed.
 */
export function pinnedModel(toml: string): { model: string; sha256: string; bucket: string } {
  const setting = (name: string, pattern: RegExp): string => {
    const value = new RegExp(`^${name} = "([^"]*)"$`, "m").exec(toml)?.[1] ?? "";
    if (!pattern.test(value)) throw new Error(`wrangler.toml has no valid ${name}`);
    return value;
  };
  return {
    model: setting("MODEL", MODEL_ID),
    sha256: setting("MODEL_SHA256", SHA256),
    bucket: setting("bucket_name", /^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/),
  };
}

/**
 * The files `model.json` lists that the Worker reads.
 *
 * @param json - Its text, the digest already checked.
 * @returns The tokenizer, the graph and the base rows.
 * @throws Error when it does not list them.
 */
export function modelFiles(json: string): ModelFile[] {
  const description = JSON.parse(json) as {
    tokenizer?: { model?: Partial<ModelFile> };
    graph?: { model?: Partial<ModelFile> };
    base_rows?: { pack?: Partial<ModelFile> };
  };
  return [description.tokenizer?.model, description.graph?.model, description.base_rows?.pack].map(
    (listed) => {
      const { file = "", sha256 = "" } = listed ?? {};
      if (!FILE_NAME.test(file) || !SHA256.test(sha256))
        throw new Error("model.json does not list the model's files");
      return { file, sha256 };
    },
  );
}

/**
 * Where to ask for a token to read a model's files with. Anyone may.
 *
 * @param model - The model's id.
 * @returns The address.
 */
export function tokenUrl(model: string): string {
  return `${REGISTRY}/token?scope=repository:${REPOSITORY}/${model}:pull`;
}

/**
 * Where a file of a model is.
 *
 * @param model - The model's id.
 * @param sha256 - The file's SHA-256.
 * @returns The address.
 */
export function blobUrl(model: string, sha256: string): string {
  return `${REGISTRY}/v2/${REPOSITORY}/${model}/blobs/sha256:${sha256}`;
}
