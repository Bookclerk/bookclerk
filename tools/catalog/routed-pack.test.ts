/** End-to-end builds, reads, interrupted publication and rollbacks over private test buckets. */
import { hash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { writeNameFile } from "./name-files.ts";
import { RECORD_KINDS, recordKey } from "./records.ts";
import { INDEX_SHARDS } from "./identifiers.ts";
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, mkdirSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { it } from "vitest";
import { formatId, openLibraryEditionId, openLibraryPersonId, openLibraryWorkId } from "./ids.ts";
import { routedSearch, RoutingCache } from "./routed-search.ts";
import { routingKey, selection, MAX_CHANGES } from "./search-routing.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { vectorOf } from "./test-support/search-set.ts";
import { quantize, writeVectorFile, VECTOR_MANIFEST_KEY } from "./vector-files.ts";
import { routedFolder, stagingConfig } from "./scripts/routed-folder.ts";
import {
  packRouted,
  restoreShard,
  stageRouted,
  verifyGeneration,
  type Input,
} from "./scripts/routed-pack.ts";
import { fingerprint, inputs, packedSource, workKey } from "./scripts/routed-source.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import {
  affected,
  decodeDependencies,
  Dependencies,
  dependencyIndex,
} from "./scripts/routed-deps.ts";
import type { JoinedBook } from "./scripts/search-source.ts";

/** Single model with manufactured, easily distinguishable topics. */
const space = { dims: 16, model: "tiny", revision: "1".repeat(32) };
/** One real cluster per id partition in the test corpus. */
function row(slot: number, title: string, on: number, author = "A Novelist"): Input {
  const key = (slot * 4).toString(16).padStart(3, "0") + "a".repeat(29);
  return {
    work: {
      key,
      title,
      authors: [author],
      series: [],
      genres: [],
      description: "",
      names: { editions: 30, titles: [], series: [] },
    },
    vector: quantize([...vectorOf({ [on]: 1 })]).vector,
  };
}
/** A query about the first topic. */
const vector = Promise.resolve({ revision: space.revision, vector: vectorOf({ 0: 1 }) });

it("routes sparse words and semantic candidates under one budget, without touching unrelated shards", async () => {
  const objects = new Map<string, Uint8Array>();
  const bucket = memoryBucket(objects);
  const books = Array.from({ length: 48 }, (_, i) =>
    row(i, i === 3 ? "Watermark" : "Remainder " + i, i === 7 ? 0 : 1),
  );
  const { pin, shards } = await packRouted(bucket, space, books);
  assert.equal(shards, 48);
  const { manifest } = await verifyGeneration(bucket, pin);
  const layer = manifest.layers[0]!;
  const rows = new Set(layer.rows.map((r) => routingKey(r.id)));
  const reads: string[] = [];
  let active = 0,
    peak = 0,
    total = 0;
  const search = async (text: string, revision?: string) =>
    routedSearch(
      text,
      10,
      revision
        ? Promise.resolve({ revision, vector: vectorOf({ 0: 1 }) })
        : Promise.resolve(undefined),
      pin,
      async (path, offset, length, size) => {
        assert.equal(size, objects.get(path)?.length);
        assert.ok(offset >= 0 && size && offset + length <= size);
        total += length;
        reads.push(path);
        peak = Math.max(peak, ++active);
        await Promise.resolve();
        active--;
        return memoryRanges(objects)(path, offset, length);
      },
    );
  const first = await search("watermark novelist");
  assert.equal(first.books[0]?.title, "Watermark");
  assert.equal(first.meaning, false);
  const exact = await search("watermark", "different");
  assert.equal(exact.meaning, false);
  assert.equal(exact.books[0]?.title, "Watermark");
  reads.length = 0;
  assert.equal((await search("watermark")).books[0]?.title, "Watermark");
  assert.equal(reads.filter((x) => rows.has(x)).length, 1);
  assert.ok(!reads.includes(routingKey(layer.router!.leaves.id)));
  reads.length = 0;
  const meaning = await search("unmentioned", space.revision);
  assert.ok(meaning.meaning);
  assert.equal(meaning.books[0]?.title, "Remainder 7");
  assert.ok(reads.filter((x) => rows.has(x)).length <= 24);
  assert.ok(peak <= 6 && total < 24 * 1024 * 1024);
  assert.deepEqual((await search("watermark", space.revision)).books[0], exact.books[0]);
});

it("applies replacements and pure deletions to both retrieval paths and preserves rollback", async () => {
  const objects = new Map<string, Uint8Array>();
  const bucket = memoryBucket(objects);
  const old = row(2, "Watermark", 0);
  const same = row(3, "Watermark", 1);
  const others = Array.from({ length: 20 }, (_, i) => row(i + 5, "Forms " + i, 1));
  const base = await packRouted(bucket, space, [old, same, ...others]);
  const updated = row(2, "Changed", 1);
  const extra = row(4, "New arrival", 0);
  const update = await packRouted(bucket, space, [updated, extra], {
    previous: base.pin,
    replaces: [old.work.key, extra.work.key],
  });
  const remove = await packRouted(bucket, space, [], {
    previous: update.pin,
    replaces: [same.work.key],
  });
  const search = async (text: string, pin: string) =>
    (await routedSearch(text, 10, vector, pin, memoryRanges(objects))).books.map((b) => b.title);
  assert.deepEqual(await search("Watermark", base.pin), ["Watermark"]);
  assert.equal((await search("Watermark", update.pin))[0], "Watermark");
  assert.deepEqual(await search("Watermark", remove.pin), ["New arrival"]);
  assert.equal((await search("Changed", remove.pin))[0], "Changed");
  await assert.rejects(
    packRouted(bucket, space, [], { previous: remove.pin, replaces: [old.work.key] }),
    /compact/,
  );
  await assert.rejects(
    packRouted(bucket, space, [], {
      previous: update.pin,
      replaces: Array.from({ length: MAX_CHANGES + 1 }, (_, i) => i.toString(16).padStart(32, "0")),
    }),
    /compact/,
  );
  const compact = await packRouted(bucket, space, [updated, extra, ...others]);
  assert.equal(compact.reused, others.length);
  assert.deepEqual(await search("Watermark", compact.pin), await search("Watermark", remove.pin));
  assert.deepEqual(await search("Watermark", base.pin), ["Watermark"]);
  assert.ok(!objects.has("search/manifest.json"));
});

it("rewards distinct plot clues while preserving shorter and indexed name searches", async () => {
  const objects = new Map<string, Uint8Array>();
  const bucket = memoryBucket(objects);
  // Keep these together so each term's BM25 length normalization uses the same corpus.
  const books = Array.from({ length: 32 }, (_, i) => {
    const book = row(1, "Volume " + i, 0);
    return {
      ...book,
      work: { ...book.work, key: i.toString(16).padStart(32, "0") },
    };
  });
  const plot = "astronaut stranded red planet rescue";
  const brief = "Red Red Red Planet Planet Planet";
  const tale = "The Voyage";
  books[1]!.work.title = brief;
  books[2]!.work.title = tale;
  books[2]!.work.description = plot + " " + "distance ".repeat(300);
  const { pin } = await packRouted(bucket, space, books);
  const first = async (text: string, selection: string, hybrid: boolean) =>
    (
      await routedSearch(
        text,
        10,
        hybrid ? vector : Promise.resolve(undefined),
        selection,
        memoryRanges(objects),
      )
    ).books[0]?.title;
  for (const hybrid of [false, true]) {
    assert.equal(await first(plot, pin, hybrid), tale);
    assert.equal(await first("red planet astronaut stranded", pin, hybrid), brief);
    assert.equal(await first("red planet astronaut stranded planet", pin, hybrid), brief);
  }
  books[3]!.work.title = plot;
  const named = await packRouted(bucket, space, books);
  for (const hybrid of [false, true]) {
    assert.equal(await first(plot, named.pin, hybrid), plot);
    assert.equal(await first(plot + " by A Novelist", named.pin, hybrid), plot);
  }
});

it("resumes shards after an interrupted build and stages only verified serving objects", async () => {
  const objects = new Map<string, Uint8Array>();
  const bucket = memoryBucket(objects);
  const works = [row(1, "Act one", 0), row(2, "Act two", 1)];
  let seen = 0;
  await assert.rejects(
    packRouted(
      {
        ...bucket,
        put: async (key, data) => {
          if (key.startsWith("search/scratch/shards/") && ++seen === 2)
            throw new Error("interrupted");
          await bucket.put(key, data);
        },
      },
      space,
      works,
    ),
    /interrupted/,
  );
  const { pin, reused } = await packRouted(bucket, space, works);
  assert.equal(reused, 1);
  assert.equal((await packRouted(bucket, space, works)).pin, pin);
  const output = new Map<string, Uint8Array>();
  const target = memoryBucket(output);
  const key = routingKey(selection(pin).id);
  await assert.rejects(
    stageRouted(
      bucket,
      {
        ...target,
        put: async (k, data) => {
          await target.put(k, data.subarray(1));
        },
      },
      pin,
    ),
    /corrupt/,
  );
  assert.ok(!output.has(key));
  const restored = new Map<string, Uint8Array>();
  await stageRouted(bucket, memoryBucket(restored), pin);
  assert.equal([...restored.keys()].at(-1), key);
  assert.ok([...restored.keys()].every((key) => key.startsWith("search/routed/v1/")));
  const { manifest } = await verifyGeneration(memoryBucket(restored), pin);
  await stageRouted(
    bucket,
    { ...memoryBucket(restored), put: async () => assert.fail("must not overwrite staged blocks") },
    pin,
  );
  // A well-hashed but incomplete centroid directory still fails staging.
  const base = manifest.layers[0]!;
  const root = Buffer.alloc(base.router!.root.bytes);
  const id = hash("sha256", root);
  const invalid = Buffer.from(
    JSON.stringify({
      ...manifest,
      layers: [{ ...base, router: { ...base.router, root: { id, bytes: root.length } } }],
    }),
  );
  const digest = hash("sha256", invalid);
  const bad = new Map(restored);
  bad.set(routingKey(id), root);
  bad.set(routingKey(digest), invalid);
  await assert.rejects(
    stageRouted(memoryBucket(bad), memoryBucket(restored), digest + "." + invalid.length),
    /root centers/,
  );
  assert.ok(!restored.has(routingKey(digest)));
  restored.get(key)![0] = 0;
  await assert.rejects(
    routedSearch("act", 10, vector, pin, memoryRanges(restored), new RoutingCache()),
    /invalid search generation/,
  );
  const [checkpoint, saved] = [...objects].find(([key]) =>
    key.startsWith("search/scratch/shards/"),
  )!;
  const input = checkpoint.split("/").at(-1)!;
  assert.ok(restoreShard(input, saved));
  for (let i = 0; i < saved.length; i++) {
    const damaged = Uint8Array.from(saved);
    damaged[i] = damaged[i]! ^ 1;
    assert.equal(restoreShard(input, damaged), undefined);
  }
});

it("resolves old and new dependencies and queues only missing or changed text", async () => {
  const folder = mkdtempSync(join(tmpdir(), "routed-test-"));
  try {
    const id = formatId(await openLibraryWorkId("OL1W"));
    const author = formatId(await openLibraryPersonId("OL2A"));
    const old: JoinedBook = {
      work: { type: "work", id, data: { title: "A Title", authors: [author], subjects: [] } },
      editions: [],
      names: new Map([[author, "Original"]]),
    };
    const newer = { ...old, names: new Map([[author, "Corrected"]]) };
    async function* one(book: JoinedBook) {
      yield book;
    }

    const bytes = new Uint8Array(
      writeVectorFile([{ key: workKey(id), ...quantize([...vectorOf({ 0: 1 })]) }], space.dims),
    );
    const path = "vectors/seed/tiny/000-000.parquet";
    mkdirSync(join(folder, "vectors/seed/tiny"), { recursive: true });
    writeFileSync(join(folder, path), bytes);
    writeFileSync(
      join(folder, VECTOR_MANIFEST_KEY),
      JSON.stringify({
        version: 1,
        generation: "seed",
        models: {
          tiny: {
            dims: 16,
            revision: space.revision,
            text_format: 4,
            files: [{ path, first: workKey(id), size: bytes.length }],
          },
        },
      }),
    );
    const source = packedSource(folder, space.model);
    const bucket = routedFolder(folder);
    const deps = new Dependencies(bucket);
    const queue: string[] = [];
    const base = await packRouted(
      bucket,
      space,
      inputs(deps.track(one(old), true), source.vectors(), () =>
        assert.fail("seed vector missing"),
      ),
      undefined,
      () => deps.finish("a".repeat(64), source.seed),
    );
    const index = await dependencyIndex(bucket, base.pin, source.seed);
    assert.deepEqual(
      (await affected(new Set([author.toLowerCase()]), index, async () => undefined)).ids,
      [id],
    );
    const previous = index.original;
    for (const book of [old, newer]) {
      const items = inputs(one(book), source.vectors(), (i) => queue.push(i.text), previous);
      const result = await packRouted(routedFolder(folder), space, items);
      assert.equal(result.count, 1);
      await verifyGeneration(routedFolder(folder), result.pin);
    }
    assert.deepEqual(queue, ["A Title\nCorrected"]);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
});

it("publishes incremental generations from real Parquet, checking old owners and immutable text provenance", async () => {
  const tmp = mkdtempSync(join(tmpdir(), "book-changes-"));
  const output = join(tmp, "artifacts");
  const author = await openLibraryPersonId("OL2A");
  const edition = await openLibraryEditionId("OL4M");
  const translated = await openLibraryEditionId("OL5M");
  const writer = await openLibraryPersonId("OL8A");
  const translator = await openLibraryPersonId("OL9A");
  const first = await openLibraryWorkId("OL11W");
  const second = await openLibraryWorkId("OL27W");
  const documents = (
    generation: string,
    updated: boolean,
    includeFresh: boolean,
    omitFirst = false,
  ) => {
    const source = join(tmp, generation);
    const write = (key: string, data: string | Uint8Array) => {
      mkdirSync(dirname(join(source, key)), { recursive: true });
      writeFileSync(join(source, key), data);
    };
    const docs = [
      {
        key: recordKey(first.bytes),
        cid: first.bytes,
        kind: RECORD_KINDS.work,
        name: JSON.stringify({ title: "Orchard", authors: [formatId(author)], subjects: [] }),
      },
      {
        key: recordKey(second.bytes),
        cid: second.bytes,
        kind: RECORD_KINDS.work,
        name: JSON.stringify({ title: "Garden", authors: [], subjects: [] }),
      },
      {
        key: recordKey(author.bytes),
        cid: author.bytes,
        kind: RECORD_KINDS.person,
        name: JSON.stringify({ name: updated ? "Corrected" : "Original", alternateNames: [] }),
      },
      ...[writer, translator].map((person) => ({
        key: recordKey(person.bytes),
        cid: person.bytes,
        kind: RECORD_KINDS.person,
        name: JSON.stringify({ name: person === writer ? "Ada" : "Bo", alternateNames: [] }),
      })),
      {
        key: recordKey(translated.bytes),
        cid: translated.bytes,
        kind: RECORD_KINDS.edition,
        name: JSON.stringify({
          title: "Jardín",
          work: formatId(second),
          authors: [formatId(writer)],
          translators: [formatId(translator)],
          series: [],
          languages: [],
          publishers: [],
          identifiers: [],
          covers: [],
          inSeries: [],
        }),
      },
      {
        key: recordKey(edition.bytes),
        cid: edition.bytes,
        kind: RECORD_KINDS.edition,
        name: JSON.stringify({
          title: "Frutales",
          work: formatId(updated ? second : first),
          authors: [],
          series: [],
          languages: [],
          publishers: [],
          identifiers: [],
          covers: [],
          inSeries: [],
        }),
      },
    ]
      .filter((entry) => !omitFirst || entry.key !== recordKey(first.bytes))
      .sort((a, b) => a.key.localeCompare(b.key));
    const bytes = new Uint8Array(writeNameFile(docs));
    const path = "records/" + generation + "/000-000.parquet";
    write(path, bytes);
    const linked = new Uint8Array(
      writeNameFile([
        {
          key: recordKey(second.bytes),
          cid: second.bytes,
          kind: RECORD_KINDS.workFacts,
          name: JSON.stringify({
            qid: "Q3",
            authors: [],
            series: [{ qid: "Q4", label: "Harvest" }],
            genres: [],
            awards: [],
          }),
        },
      ]),
    );
    const factsPath = "wikidata/tiny/records/000-000.parquet";
    write(factsPath, linked);
    write(
      "wikidata/manifest.json",
      JSON.stringify({
        version: 1,
        generation: "tiny",
        files: [],
        records: [{ path: factsPath, size: linked.length, first: recordKey(second.bytes) }],
      }),
    );
    write(
      "manifest.json",
      JSON.stringify({
        version: 1,
        generation,
        indexSizes: Array.from({ length: INDEX_SHARDS }, () => 0),
        records: [{ path, first: docs[0]!.key, size: bytes.length }],
      }),
    );
    const vectors = [first, second]
      .map((work) => ({ key: recordKey(work.bytes), ...quantize([...vectorOf({ 0: 1 })]) }))
      .sort((a, b) => a.key.localeCompare(b.key));
    const packed = new Uint8Array(writeVectorFile(vectors, space.dims));
    const vectorPath = "vectors/seed/tiny/000-000.parquet";
    write(vectorPath, packed);
    const freshPath = "vectors/latest/tiny/000-000.parquet";
    const fresh = new Uint8Array(
      writeVectorFile(
        [
          {
            key: recordKey(first.bytes),
            text: fingerprint("Orchard\nCorrected"),
            ...quantize([...vectorOf({ 1: 1 })]),
          },
        ],
        space.dims,
      ),
    );
    if (includeFresh) write(freshPath, fresh);
    write(
      VECTOR_MANIFEST_KEY,
      JSON.stringify({
        version: 1,
        generation: "seed",
        models: {
          tiny: {
            dims: space.dims,
            revision: space.revision,
            text_format: 4,
            files: [{ path: vectorPath, size: packed.length, first: vectors[0]!.key }],
            ...(includeFresh
              ? {
                  changes: {
                    generation: "latest",
                    records: generation,
                    files: [{ path: freshPath, size: fresh.length, first: recordKey(first.bytes) }],
                  },
                }
              : {}),
          },
        },
      }),
    );
    return source;
  };
  const build = (mode: string, source: string, queue: string, ...args: string[]) =>
    JSON.parse(
      execFileSync(
        process.execPath,
        [
          join(import.meta.dirname, "scripts/build-routed.ts"),
          mode,
          output,
          source,
          "tiny",
          join(tmp, queue),
          ...args,
        ],
        { encoding: "utf8", stdio: "pipe" },
      ),
    ) as { pin: string; count: number; missing: number; metadata?: boolean };
  try {
    const start = documents("start", false, false);
    const updated = documents("updated", true, false);
    const fresh = documents("fresh", true, true);
    const base = build("base", start, "q0");
    const bucket = routedFolder(output);
    // Only the vested contribution files differ. No D1 intake rows or manually
    // prepared work lists take part in this build.
    const claim = await openLibraryEditionId("OL700M");
    const facts = {
      facts: { title: "Orchard voices", media: "audio" },
      identifiers: [],
      sources: [],
    };
    const manifest = { version: 1, sequence: 1, retired: [], index: [] };
    const contribution = (name: string, target: typeof translated, owner?: string) => {
      const folder = join(tmp, name);
      cpSync(start, folder, { recursive: true });
      mkdirSync(join(folder, "contributed"));
      const key = recordKey(target.bytes);
      const path = "contributed/r-" + key.slice(0, 2) + "-1.parquet";
      const data = new Uint8Array(
        writeNameFile([
          {
            key,
            cid: target.bytes,
            kind: RECORD_KINDS.contributedEdition,
            name: JSON.stringify({ ...facts, work: owner }),
          },
        ]),
      );
      writeFileSync(join(folder, path), data);
      writeFileSync(
        join(folder, "contributed/manifest.json"),
        JSON.stringify({
          ...manifest,
          records: [{ path, first: key, size: data.length }],
        }),
      );
      return folder;
    };
    const claimed = contribution("claimed", claim, formatId(first));
    const result = build("claims", claimed, "vested", start, base.pin);
    assert.equal(result.count, 1);
    assert.equal(result.missing, 0);
    const editionLine = JSON.parse(readFileSync(join(tmp, "vested.edition.jsonl"), "utf8"));
    assert.equal(editionLine.record.id, formatId(claim));
    const workLine = JSON.parse(readFileSync(join(tmp, "vested.work.jsonl"), "utf8"));
    assert.equal(workLine.record.id, formatId(first));
    assert.ok(workLine.editions.some((row: { id: string }) => row.id === formatId(claim)));
    assert.deepEqual(build("claims", claimed, "same", claimed, result.pin), { unchanged: true });
    assert.throws(() => build("claims", updated, "unrelated", start, base.pin));
    assert.throws(() => build("claims", start, "incomplete", claimed, result.pin));
    const withdrawn = join(tmp, "withdrawn");
    cpSync(start, withdrawn, { recursive: true });
    mkdirSync(join(withdrawn, "contributed"));
    writeFileSync(
      join(withdrawn, "contributed/manifest.json"),
      JSON.stringify({ ...manifest, sequence: 2, records: [] }),
    );
    build("claims", withdrawn, "withdrawn-queue", claimed, result.pin);
    assert.deepEqual(JSON.parse(readFileSync(join(tmp, "withdrawn-queue.edition.jsonl"), "utf8")), {
      remove: formatId(claim),
    });
    const restored = JSON.parse(readFileSync(join(tmp, "withdrawn-queue.work.jsonl"), "utf8"));
    assert.equal(restored.editions.length, 1);
    assert.equal(restored.editions[0].id, formatId(edition));
    // Both work and edition rows must retain the imported credits after a claim.
    const correction = contribution("correction", translated, formatId(second));
    build("claims", correction, "credited", start, base.pin);
    const corrected = JSON.parse(readFileSync(join(tmp, "credited.edition.jsonl"), "utf8"));
    assert.deepEqual(corrected.names.authors, ["Ada"]);
    assert.deepEqual(corrected.names.translators, ["Bo"]);
    assert.deepEqual(corrected.names.series, ["Harvest"]);
    const joined = JSON.parse(readFileSync(join(tmp, "credited.work.jsonl"), "utf8"));
    assert.deepEqual(joined.people, { [formatId(writer)]: "Ada", [formatId(translator)]: "Bo" });
    // Unlinked editions still advance the snapshot. A later withdrawal must
    // produce a deletion even though neither snapshot changes a work row.
    const detached = contribution("detached", claim);
    const added = build("claims", detached, "detached-in", start, base.pin);
    assert.equal(added.metadata, true);
    assert.equal(added.count, 0);
    assert.notEqual(added.pin, base.pin);
    assert.equal(
      JSON.parse(readFileSync(join(tmp, "detached-in.edition.jsonl"), "utf8")).record.id,
      formatId(claim),
    );
    assert.throws(() => build("claims", withdrawn, "wrong-parent", start, added.pin));
    const deleted = build("claims", withdrawn, "detached-out", detached, added.pin);
    assert.equal(deleted.metadata, true);
    assert.deepEqual(JSON.parse(readFileSync(join(tmp, "detached-out.edition.jsonl"), "utf8")), {
      remove: formatId(claim),
    });
    const initial = (await verifyGeneration(bucket, base.pin)).manifest.layers[0]!;
    for (const { pin } of [added, deleted]) {
      const { manifest } = await verifyGeneration(bucket, pin);
      assert.equal(manifest.layers.length, 1);
      assert.deepEqual(manifest.layers[0], {
        ...initial,
        dependencies: manifest.layers[0]!.dependencies,
      });
    }
    const changes = join(tmp, "published.txt");
    writeFileSync(changes, formatId(edition) + "\n" + formatId(author) + "\n");
    const delta = build("delta", updated, "q1", start, base.pin, changes);
    assert.equal(delta.count, 2);
    assert.equal(delta.missing, 1);
    assert.deepEqual(JSON.parse(readFileSync(join(tmp, "q1"), "utf8")), {
      id: recordKey(first.bytes),
      text: "Orchard\nCorrected",
    });
    const answer = async (pin: string, text: string) =>
      (
        await routedSearch(
          text,
          10,
          Promise.resolve(undefined),
          pin,
          async (path, offset, length) => {
            const bytes = await bucket.get(path, { offset, length });
            assert.ok(bytes);
            return bytes;
          },
        )
      ).books[0];
    assert.equal((await answer(base.pin, "Frutales"))?.title, "Orchard");
    assert.equal((await answer(delta.pin, "Frutales"))?.title, "Garden");
    assert.deepEqual((await answer(delta.pin, "Orchard"))?.authors, ["Corrected"]);
    assert.throws(() => build("delta", fresh, "qbad", start, delta.pin, changes));
    writeFileSync(changes, formatId(author));
    const stillWaiting = build("delta", updated, "q2", updated, delta.pin, changes);
    assert.equal(stillWaiting.count, 1);
    assert.equal(stillWaiting.missing, 1);
    // A historical edition candidate must stay with its new owner on revalidation.
    assert.equal((await answer(stillWaiting.pin, "Frutales"))?.title, "Garden");
    const retried = build("delta", fresh, "q3", updated, delta.pin, changes);
    assert.equal(retried.missing, 0);
    const compact = build("compact", updated, "q4", updated, stillWaiting.pin);
    assert.equal(compact.missing, 1);
    assert.equal((await verifyGeneration(bucket, compact.pin)).manifest.layers.length, 1);
    assert.equal((await answer(compact.pin, "Frutales"))?.title, "Garden");
    assert.equal((await answer(base.pin, "Frutales"))?.title, "Orchard");
    // A work can disappear independently of its linked edition. Only the work
    // id changes on restoration, even after compacting the deleted snapshot.
    const absent = documents("absent", false, false, true);
    writeFileSync(changes, formatId(first));
    const removal = build("delta", absent, "drop-owner", start, base.pin, changes);
    const without = build("compact", absent, "compact-absent", absent, removal.pin);
    for (const [i, before] of [removal, without].entries()) {
      assert.equal(await answer(before.pin, "Frutales"), undefined);
      const back = build("delta", start, "restore-" + i, absent, before.pin, changes);
      assert.equal(back.count, 1);
      assert.equal(back.missing, 0);
      assert.equal((await answer(back.pin, "Frutales"))?.title, "Orchard");
    }
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}, 30000);

it("validates private dependency checkpoints independently before accepting any object ids", () => {
  const corpus = seeds("search_dependencies"),
    random = rng(786);
  const check = (text: string) => {
    const data = Buffer.from(text);
    const decoded = decodeDependencies(data);
    const digits = "0123456789ABCDEF".toLowerCase();
    const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    const hex = (part: string) => [...part].every((c) => digits.includes(c));
    let valid = text.length >= 128 && (text.length - 128) % 66 === 0 && hex(text.slice(0, 128));
    for (let i = 128; valid && i < text.length; i += 66)
      valid =
        alphabet.slice(0, 8).includes(text[i]!) &&
        alphabet.includes(text[i + 1]!) &&
        hex(text.slice(i + 2, i + 66));
    assert.equal(!!decoded, valid);
    if (decoded)
      for (const ids of decoded.prefixes.values())
        for (const id of ids) assert.match(id, /^[0-9a-f]{64}$/);
  };
  for (const [, text] of corpus) check(text);
  for (let i = 0; i < 1000; i++)
    check(
      mutate(random, choose(random, corpus)[1], ["../", "1", "00", "7I", "4Y", "0".repeat(64)]),
    );
});

it("uses a complete credentials pair, rejects mixed keys and never reports their values", () => {
  const workstation = { KEY_ID: "test-id", APP_KEY: "private-secret", BUCKET_ID: "test-bucket" };
  assert.deepEqual(stagingConfig(workstation), {
    keyId: "test-id",
    key: "private-secret",
    bucket: "bookclerk-catalog",
    bucketId: "test-bucket",
  });
  assert.equal(
    stagingConfig({ B2_KEY_ID: "test-id", B2_APPLICATION_KEY: "worker-secret" }).key,
    "worker-secret",
  );
  for (const env of [
    { ...workstation, B2_KEY_ID: "test-id" },
    { ...workstation, BUCKET_ID: "" },
    { ...workstation, KEY_ID: "" },
  ])
    assert.throws(
      () => stagingConfig(env),
      (error: Error) => !error.message.includes("private-secret"),
    );
});
