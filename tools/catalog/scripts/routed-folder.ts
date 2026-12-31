/** Local rehearsal of the private B2 build, with create-only atomic object publication. */
import {
  closeSync,
  existsSync,
  linkSync,
  mkdirSync,
  openSync,
  readFileSync,
  readSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { randomUUID } from "node:crypto";
import { dirname, resolve, sep } from "node:path";
import type { CatalogBucket } from "../bucket.ts";

/** Only builder-generated search keys in the dedicated output directory. */
export function routedFolder(folder: string): CatalogBucket {
  const path = (key: string) => {
    const file = resolve(folder, key);
    if (
      !/^search\/(?:scratch|routed)\/[a-zA-Z0-9/-]+$/.test(key) ||
      !file.startsWith(resolve(folder) + sep)
    )
      throw new Error("invalid staging key");
    return file;
  };
  return {
    async get(key, range) {
      const file = path(key);
      if (!existsSync(file)) return undefined;
      if (!range) return readFileSync(file);
      const fd = openSync(file, "r");
      try {
        const bytes = Buffer.alloc(range.length);
        if (readSync(fd, bytes, 0, bytes.length, range.offset) !== bytes.length)
          throw new Error("short staged read");
        return bytes;
      } finally {
        closeSync(fd);
      }
    },
    async put(key, data) {
      const file = path(key);
      mkdirSync(dirname(file), { recursive: true });
      const temp = file + "-" + randomUUID();
      writeFileSync(temp, data, { flag: "wx" });
      try {
        linkSync(temp, file);
      } finally {
        unlinkSync(temp);
      }
    },
    async list(key) {
      // The packer only checks presence of a single exact content digest.
      return { keys: existsSync(path(key)) ? [key] : [] };
    },
    async delete(keys) {
      for (const key of keys) {
        if (!/^search\/scratch\/(editions|merge)\//.test(key))
          throw new Error("outside transient scratch");
        const file = path(key);
        if (existsSync(file)) unlinkSync(file);
      }
    },
  };
}
