/** Exercise actual on-disk Parquet and directory reads without any live writes. */
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { createHash } from "node:crypto";
import { remoteJoin, restoreJoin, restorePacked } from "./scripts/title-scratch.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { it } from "vitest";
import { INDEX_SHARDS, indexShard } from "./identifiers.ts";
import { joinedBooks } from "./scripts/search-source.ts";
import { formatId, openLibraryEditionId, openLibraryPersonId, openLibraryWorkId } from "./ids.ts";
import { NAME_KINDS, nameKeys } from "./names.ts";
import { writeNameFile } from "./name-files.ts";
import { writeIndexFile } from "./parquet-index.ts";
import { RECORD_KINDS, recordKey, recordAnswers } from "./records.ts";
import { indexPath, MANIFEST_KEY } from "./storage.ts";
import { buildTitles, summary, snapshotRecords } from "./scripts/title-pack.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import { readTitles } from "./title-index.ts";

it("joins an author and work, reuses unaffected shards across contributions and author changes", async () => {
  const folder = mkdtempSync(join(tmpdir(), "title-pack-"));
  try {
    const write = (key: string, bytes: Uint8Array) => {
      const path = join(folder, key);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, bytes);
    };
    const generation = "ol-2026-12-01";
    const work = await openLibraryWorkId("OL11W"),
      person = await openLibraryPersonId("OL12A");
    const [title] = await nameKeys("title", "Example");
    assert.ok(title);
    const row = { key: title.key, cid: work.bytes, scheme: NAME_KINDS.title };
    const shard = indexShard(row.key);
    const index = new Uint8Array(writeIndexFile([row]));
    write(indexPath(generation, shard), index);
    const indexSizes = Array<number>(INDEX_SHARDS).fill(0);
    indexSizes[shard] = index.length;
    const edition = await openLibraryEditionId("OL13M");
    const maybe = await openLibraryEditionId("OL14M");
    const entries = [
      ...[edition, maybe].map((id) => ({
        key: recordKey(id.bytes),
        cid: id.bytes,
        kind: RECORD_KINDS.edition,
        name: JSON.stringify({
          title: "Another name",
          authors: [],
          series: [],
          languages: [],
          publishers: [],
          identifiers: [],
          covers: [],
          inSeries: [],
          ...(id === edition ? { work: formatId(work) } : { maybeWorks: [formatId(work)] }),
        }),
      })),
      {
        key: recordKey(work.bytes),
        cid: work.bytes,
        kind: RECORD_KINDS.work,
        name: JSON.stringify({ title: "Example", authors: [formatId(person)], subjects: [] }),
      },
      {
        key: recordKey(person.bytes),
        cid: person.bytes,
        kind: RECORD_KINDS.person,
        name: JSON.stringify({ name: "A Writer", alternateNames: ["Alias"] }),
      },
    ].sort((a, b) => a.key.localeCompare(b.key));
    const records = new Uint8Array(writeNameFile(entries));
    const path = "records/" + generation + "/000-000.parquet";
    write(path, records);
    const manifest = Buffer.from(
      JSON.stringify({
        generation,
        version: 1,
        indexSizes,
        records: [{ path, size: records.length, first: entries[0]?.key }],
      }),
    );
    write(MANIFEST_KEY, manifest);
    const visible = [];
    for await (const item of snapshotRecords(folder, "work")) visible.push(item.id);
    assert.deepEqual(visible, [formatId(work)]);
    write("vectors/manifest.json", Buffer.from("untouched"));
    const objects = new Map<string, Uint8Array>([
      [MANIFEST_KEY, manifest],
      [path, records],
      [indexPath(generation, shard), index],
      ["vectors/manifest.json", Buffer.from("untouched")],
    ]);
    const bucket = memoryBucket(objects);
    const joined: string[] = [];
    for await (const book of joinedBooks(folder, bucket)) {
      joined.push(book.work.id);
      assert.equal(book.names.get(formatId(person)), "A Writer");
      assert.deepEqual(
        book.editions.map((x) => x.id),
        [formatId(edition)],
      );
    }
    assert.deepEqual(joined, visible);
    for await (const book of joinedBooks(folder, bucket, () => false))
      assert.fail("unexpected work " + book.work.id);
    assert.ok(![...objects.keys()].some((key) => key.startsWith("search/")));
    const writes: string[] = [];
    const temporary: string[] = [];
    const otherRun = "titles/scratch/v2/other/keep";
    objects.set(otherRun, Buffer.from("private"));
    const remote = {
      ...bucket,
      put: async (key: string, data: Uint8Array) => {
        if (key.startsWith("titles/scratch/")) temporary.push(key);
        else writes.push(key);
        await bucket.put(key, data);
      },
    };
    const scratch = join(folder, "remote");
    const broken = {
      ...remote,
      get: async (key: string) =>
        key.startsWith("titles/scratch/") ? Buffer.from("damaged") : bucket.get(key),
    };
    await assert.rejects(buildTitles(broken, scratch), /invalid title scratch chunk/);
    assert.equal(writes.length, 0);
    assert.ok(temporary.length > 0 && temporary.every((key) => !objects.has(key)));
    temporary.length = 0;
    const interrupted = {
      ...remote,
      put: async (key: string, bytes: Uint8Array) => {
        if (key.startsWith("titles/objects/")) throw new Error("upload interrupted");
        await remote.put(key, bytes);
      },
    };
    await assert.rejects(buildTitles(interrupted, scratch), /upload interrupted/);
    assert.ok([...objects.keys()].some((key) => key.endsWith("/joined.bin")));
    assert.equal(writes.length, 0);
    const retry = {
      ...remote,
      get: async (key: string) => {
        assert.ok(!key.endsWith(".parquet"), "resume must skip source data");
        return bucket.get(key);
      },
    };
    const uploaded = await buildTitles(retry, scratch);
    assert.ok(temporary.length > 0 && temporary.every((key) => !objects.has(key)));
    assert.ok(objects.has(otherRun));
    temporary.length = 0;
    assert.equal(uploaded.rebuilt, 1);
    assert.equal(writes.length, 2);
    assert.match(writes[0] ?? "", /^titles\/objects\/v2\/[0-9a-f]{64}\.bin$/);
    assert.equal(writes[1], uploaded.root + "/shards.bin");
    assert.equal((await buildTitles(remote, scratch)).unchanged, true);
    assert.equal(writes.length, 2);
    assert.equal(temporary.length, 0);
    assert.equal(objects.get(MANIFEST_KEY), manifest);
    assert.equal(Buffer.from(objects.get("vectors/manifest.json") ?? []).toString(), "untouched");
    const out = join(folder, "side");
    const result = await buildTitles(folder, out);
    assert.equal(result.packed, 1);
    for (const key of writes)
      assert.deepEqual(Buffer.from(objects.get(key) ?? []), readFileSync(join(out, key)));
    const prefix = recordKey(row.key).slice(0, 5);
    const page = await readTitles(result.root, prefix, generation, async (key, offset, length) =>
      readFileSync(join(out, key)).subarray(offset, offset + length),
    );
    assert.deepEqual(page, {
      generation,
      rows: { [prefix]: [[recordKey(row.key), 16, recordKey(work.bytes)]] },
      titles: [
        {
          id: formatId(work),
          type: "work",
          data: JSON.parse(entries.find((e) => e.cid === work.bytes)?.name ?? "null"),
        },
        {
          id: formatId(person),
          type: "person",
          data: { name: "A Writer", alternateNames: ["Alias"] },
        },
      ],
    });
    // An edition claim changes only the edition and links, never title summaries.
    write(
      "contributed/manifest.json",
      Buffer.from(
        JSON.stringify({ version: 1, sequence: 42, records: [], index: [], retired: [] }),
      ),
    );
    const same = await buildTitles(folder, out);
    assert.equal(same.root, result.root);
    assert.equal(same.unchanged, true);
    assert.equal(same.bytes, 0);
    assert.equal(same.rebuilt, 0);
    const next = "ol-2026-12-02";
    const other = await openLibraryWorkId("OL455W");
    const secondKey = row.key.slice();
    secondKey[0] = (row.key[0] ?? 0) ^ 1;
    const second = indexShard(secondKey);
    const otherIndex = new Uint8Array(
      writeIndexFile([{ ...row, key: secondKey, cid: other.bytes }]),
    );
    const sizes = [...indexSizes];
    sizes[second] = otherIndex.length;
    write(indexPath(next, second), otherIndex);
    write(indexPath(next, shard), index);
    const nextPath = path.replace(generation, next);
    write(nextPath, records);
    const revision = (name: string, size: number) =>
      Buffer.from(
        JSON.stringify({
          generation: name,
          version: 1,
          indexSizes: sizes,
          records: [{ path: path.replace(generation, name), size, first: entries[0]?.key }],
        }),
      );
    write(MANIFEST_KEY, revision(next, records.length));
    const added = await buildTitles(folder, out);
    assert.equal(added.reused, 1);
    assert.equal(added.rebuilt, 1);
    const last = "ol-2026-12-03";
    const changed = new Uint8Array(
      writeNameFile(entries.map((e) => ({ ...e, name: e.name.replace("Alias", "Pen name") }))),
    );
    write(path.replace(generation, last), changed);
    write(indexPath(last, second), otherIndex);
    write(indexPath(last, shard), index);
    write(MANIFEST_KEY, revision(last, changed.length));
    const updated = await buildTitles(folder, out);
    assert.equal(updated.rebuilt, 1);
    assert.equal(updated.reused, 1);
    const read = async (key: string, offset: number, length: number) =>
      readFileSync(join(out, key)).subarray(offset, offset + length);
    assert.match(JSON.stringify(await readTitles(updated.root, prefix, last, read)), /Pen name/);
    assert.deepEqual(await readTitles(result.root, prefix, generation, read), page);
    write(MANIFEST_KEY, manifest);
    assert.deepEqual(readFileSync(join(folder, MANIFEST_KEY)), manifest);
    assert.equal(readFileSync(join(folder, "vectors/manifest.json"), "utf8"), "untouched");
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
});

it("a vested edition changes the work links but leaves the title projection intact", async () => {
  const work = await openLibraryWorkId("OL11W");
  const key = recordKey(work.bytes);
  const own = {
    key,
    kind: RECORD_KINDS.work,
    cid: work.bytes,
    name: JSON.stringify({ title: "Example", authors: [], subjects: [] }),
  };
  const link = {
    key,
    kind: RECORD_KINDS.contributedEditionOf,
    cid: new Uint8Array(16).fill(3),
    name: JSON.stringify({ media: "audio", identifiers: [] }),
  };
  const [before] = recordAnswers([own]),
    [after] = recordAnswers([own, link]);
  assert.ok(before && after);
  assert.equal(after.editions?.length, 1);
  assert.equal(before.editions, undefined);
  assert.deepEqual(summary(after), summary(before));
});

it("restores checkpoint keys only in the exact build namespace", () => {
  const corpus = seeds("title_checkpoint");
  const scope = "titles/scratch/v2/test/";
  for (let i = 0; i < 1000 + corpus.length; i++) {
    const random = rng(i);
    const body =
      corpus[i]?.[1] ??
      mutate(random, choose(random, corpus)[1], ["../", "/", "00 ", "\n", "ff", "-"]);
    const marker = Buffer.from(
      createHash("sha256")
        .update(scope + body)
        .digest("hex") +
        "\n" +
        body,
    );
    assert.equal(restoreJoin(scope + "other/", marker), undefined);
    const files = restoreJoin(scope, marker);
    if (i < corpus.length) assert.equal(!!files, corpus[i]?.[0] === "valid.txt");
    if (files)
      for (const [part, keys] of files) {
        assert.ok(part >= 0 && part < 256);
        for (const key of keys) {
          assert.ok(key.startsWith(scope));
          const fields = key.slice(scope.length).split("/");
          assert.equal(fields.length, 2);
          assert.deepEqual(
            fields[0]?.split("-").map((x) => x.length),
            [8, 4, 4, 4, 12],
          );
          assert.match(fields[0] ?? "", /^[a-f0-9-]+$/);
          assert.match(fields[1] ?? "", /^\d{1,8}-[a-f0-9]{64}$/);
        }
      }
  }
});

it("resumes only completed title partitions whose final objects still exist", async () => {
  const objects = new Map<string, Uint8Array>();
  const bucket = memoryBucket(objects);
  const state = () => ({ map: Buffer.alloc(4096 * 32), present: () => true, restored: 0 });
  const first = state();
  const source: [number, [string, number, string][]][] = [0, 16].map((shard) => [
    shard,
    [[shard.toString(16).padStart(3, "0") + "0".repeat(29), NAME_KINDS.title, "0".repeat(32)]],
  ]);
  for await (const { shard } of remoteJoin(bucket, source, [], 6, "trial", first)) {
    if (shard === 16) break;
    first.map.fill(1, 0, 32);
  }
  const [path, marker] = [...objects.entries()].find(([key]) => key.includes("/packed-"))!;
  const replay = state();
  assert.equal(restorePacked(path, marker, 0, { ...replay, present: () => false }), false);
  assert.equal(restorePacked(path + "wrong", marker, 0, replay), false);
  for (let i = 0; i < marker.length; i++) {
    const changed = Uint8Array.from(marker);
    changed[i] = changed[i]! ^ 1;
    assert.equal(restorePacked(path, changed, 0, replay), false);
  }
  assert.equal(replay.restored, 0);
  let chunks = 0;
  const reads = {
    ...bucket,
    get: async (key: string) => {
      if (!key.endsWith(".bin")) chunks++;
      return bucket.get(key);
    },
  };
  const pending = [];
  for await (const { shard } of remoteJoin(reads, [], [], 6, "trial", replay)) pending.push(shard);
  assert.deepEqual(pending, [16]);
  assert.equal(chunks, 1);
  assert.equal(replay.restored, 1);
  assert.deepEqual(replay.map, first.map);
  assert.equal(objects.size, 0);
});
