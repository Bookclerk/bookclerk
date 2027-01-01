// New episodes made ready for search, against a bucket in memory and a
// model that answers what a test says.

import assert from "node:assert/strict";
import { gunzipSync } from "node:zlib";
import { describe, it } from "vitest";

import {
  changesWork,
  EMBED_BATCH,
  EMBED_NOTES,
  embedPiece,
  embedShows,
  episodeKey,
  episodeOf,
  episodeText,
  FILES_AN_HOUR,
  monthOf,
  namedIn,
  PIECE_EPISODES,
  rowLine,
  waitingChanges,
  SHOW_TEXT,
  showKey,
  waitingShows,
  type TextVectorsService,
} from "./episode-embed.ts";
import { changesKeys } from "./feed-parts.ts";
import type { EpisodeTags } from "./podcast-tags.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";

/** An hour of 29 December 2026. */
const HOUR = Date.UTC(2026, 11, 29, 8) / 3_600_000;

/**
 * A line of a changes file.
 *
 * @param show - The show.
 * @param count - Its new episodes.
 * @param over - Fields that differ.
 * @returns The line.
 */
function change(show: number, count: number, over: Record<string, unknown> = {}): string {
  const episodes = Array.from({ length: count }, (_, i) => ({
    id: i.toString(16).padStart(16, "0"),
    guid: `g${i}`,
    title: `Episode ${i}`,
    notes: `About ${i}.`,
    at: 1_798_000_000 + i,
    kind: "full",
    explicit: false,
  }));
  return `${JSON.stringify({ show, title: `Show ${show}`, episodes, removed: [], ...over })}\n`;
}

/** What the fake model says it is. */
const MADE = { model: "bookclerk-a8m-1", revision: "0123456789abcdef0123456789abcdef" };

/**
 * A model whose vectors hold each text's length.
 *
 * @returns The model and the batches it was given.
 */
function fakeModel(): { service: TextVectorsService; batches: (readonly string[])[] } {
  const batches: (readonly string[])[] = [];
  const service: TextVectorsService = {
    embed: async (texts) => {
      batches.push(texts);
      const vectors = texts.map((text) => new Float32Array(16).fill(-1).fill(text.length, 0, 1));
      return { ok: true, ...MADE, vectors };
    },
  };
  return { service, batches };
}

/**
 * A bucket with changes files.
 *
 * @param files - Each file's text by its part.
 * @returns The objects and the bucket.
 */
function withChanges(files: Record<number, string>): {
  objects: Map<string, Uint8Array>;
  bucket: ReturnType<typeof memoryBucket>;
} {
  const objects = new Map(
    Object.entries(files).map(([part, text]) => [
      changesKeys(HOUR, Number(part), 0).changes,
      new TextEncoder().encode(text),
    ]),
  );
  return { objects, bucket: memoryBucket(objects) };
}

/**
 * The lines of a kept piece.
 *
 * @param objects - The bucket's objects.
 * @param key - The piece.
 * @returns Each line's value.
 */
function kept(objects: Map<string, Uint8Array>, key: string): Record<string, unknown>[] {
  const text = gunzipSync(objects.get(key) ?? new Uint8Array()).toString();
  return text
    .trimEnd()
    .split("\n")
    .map((line) => JSON.parse(line) as Record<string, unknown>);
}

describe("an episode in search", () => {
  it("has a key its show and id can be read from", () => {
    const key = episodeKey(7_000_123, "00ff00ff00ff00ff");
    assert.equal(key, "00000000006ad03b00ff00ff00ff00ff");
    assert.deepEqual(episodeOf(key), { show: 7_000_123, id: "00ff00ff00ff00ff" });
  });

  it("is embedded from its title, its show's and how its notes begin", () => {
    assert.equal(episodeText({ title: "One", notes: "" }, "Show"), "One\nShow");
    assert.equal(episodeText({ title: "", notes: " \n" }, ""), "");
    assert.equal(episodeText({ title: "A\u{1e}B\u{1f}C", notes: "x\ny" }, "S"), "A B C\nS\nx y");
    const long = episodeText({ title: "T", notes: "word ".repeat(1000) }, "S");
    assert.ok(long.length <= EMBED_NOTES + 4 && long.endsWith("word"), long);
    // Without a space the cut may fall inside a character.
    const face = episodeText({ title: "T", notes: `a${"😀".repeat(1000)}` }, "S");
    assert.ok(!/\p{Cs}/u.test(face) && face.length <= EMBED_NOTES + 5);
  });

  it("belongs to the month its change was found in", () => {
    assert.equal(monthOf(HOUR), "2026-12");
  });
});

describe("what an episode's tags name", () => {
  const tags = {
    people: [{ name: "Ada Guest", role: "guest" }, { name: "Bo Host" }, { name: "Ada Guest" }],
    places: [{ name: "Oslo" }],
    seasonName: "The North",
    soundbites: [
      { start: 1, seconds: 2, title: "On whales" },
      { start: 9, seconds: 2 },
    ],
  } as unknown as EpisodeTags;

  it("is found by its words and is no part of the vector", () => {
    assert.equal(namedIn({ tags }), "Ada Guest\nBo Host\nOslo\nThe North\nOn whales");
    assert.equal(namedIn({}), "");
    const [work] = changesWork(change(1, 1)).episodes;
    assert.ok(work !== undefined);
    const plain = JSON.parse(rowLine(work, "AA")) as { notes: string };
    assert.equal(plain.notes, "About 0.");
    const named = { ...work, episode: { ...work.episode, tags } };
    const row = JSON.parse(rowLine(named, "AA")) as { notes: string };
    assert.equal(row.notes, `${namedIn({ tags })}\nAbout 0.`);
    assert.equal(episodeText(named.episode, "S"), episodeText(work.episode, "S"));
  });
});

describe("changes waiting to be embedded", () => {
  it("say what is gone and what is new", () => {
    const work = changesWork(
      change(1, 1, { removed: ["00112233445566aa"] }) +
        change(2, 0, { replaced: true, title: undefined }) +
        change(3, 1, { title: "", episodes: [{ id: "0".repeat(16), title: "", notes: "" }] }),
    );
    assert.deepEqual(work.gone, [episodeKey(1, "00112233445566aa"), episodeKey(2, "")]);
    assert.deepEqual(
      work.episodes.map(({ key, show }) => [key, show]),
      [[episodeKey(1, "0".repeat(16)), "Show 1"]],
    );
  });

  it("are taken oldest first, and only so many an hour", async () => {
    const objects = new Map<string, Uint8Array>();
    for (let i = 0; i < 300; i++)
      objects.set(changesKeys(99_900 + i, i % 64, 0).changes, new Uint8Array());
    objects.set(changesKeys(1, 0, 0).shows, new Uint8Array());
    const files = await waitingChanges(memoryBucket(objects));
    assert.equal(files.length, FILES_AN_HOUR);
    assert.equal(files[0], "podcasts/changes/99900/00-0.jsonl");
    assert.equal(files[100], "podcasts/changes/100000/24-0.jsonl");
  });

  it("are kept piece by piece and then deleted", async () => {
    const { objects, bucket } = withChanges({
      1: change(65, PIECE_EPISODES + 1, { removed: ["f".repeat(16)] }),
    });
    const key = changesKeys(HOUR, 1, 0).changes;
    const { service, batches } = fakeModel();
    const first = await embedPiece(bucket, key, 0, () => HOUR * 3_600_000, service, true);
    assert.deepEqual(first, { embedded: PIECE_EPISODES, more: true });
    assert.ok(objects.has(key));
    assert.ok(batches.every((batch) => batch.length === EMBED_BATCH));
    assert.deepEqual(await embedPiece(bucket, key, 1, () => HOUR * 3_600_000, service, true), {
      embedded: 1,
      more: false,
    });
    assert.ok(!objects.has(key));

    const at = `podcasts/found/2026-12/${HOUR}-01-0`;
    assert.deepEqual([...objects.keys()].sort(), [`${at}-0.jsonl.gz`, `${at}-1.jsonl.gz`]);
    const [head, row] = kept(objects, `${at}-0.jsonl.gz`);
    assert.deepEqual(head, { ...MADE, gone: [episodeKey(65, "f".repeat(16))], shows: [] });
    const { vector, ...rest } = row ?? {};
    assert.deepEqual(rest, {
      key: episodeKey(65, "0".repeat(16)),
      title: "Episode 0",
      show: "Show 65",
      at: 1_798_000_000,
      notes: "About 0.",
    });
    const bytes = new Int8Array(Uint8Array.from(atob(String(vector)), (c) => c.charCodeAt(0)));
    assert.deepEqual([bytes.length, bytes[0]], [16, 127]);
    assert.deepEqual(kept(objects, `${at}-1.jsonl.gz`)[0], { ...MADE, gone: [] });
    // Done again after its file was deleted, a piece does nothing.
    assert.deepEqual(await embedPiece(bucket, key, 1, () => HOUR * 3_600_000, service, true), {
      embedded: 0,
      more: false,
    });
  });

  it("say what the feeds tell of their shows and which language they are in", async () => {
    const tags = {
      people: [
        { name: "Bo Host", role: "host", group: "cast" },
        { name: "Cy", role: "guest", group: "cast" },
      ],
      recommends: [{ guid: "g-1", feed: "https://A.example/x/" }],
    };
    const { bucket, objects } = withChanges({
      1: change(65, 1, { tags, language: "nb-NO" }) + change(66, 0, { tags: {} }),
    });
    await embedPiece(
      bucket,
      changesKeys(HOUR, 1, 0).changes,
      0,
      () => HOUR * 3_600_000,
      fakeModel().service,
      true,
    );
    const [head, row] = kept(objects, `podcasts/found/2026-12/${HOUR}-01-0-0.jsonl.gz`);
    assert.deepEqual(head?.["shows"], [
      { show: 65, hosts: ["Bo Host"], recommends: ["g-1", "a.example/x"] },
      { show: 66, hosts: [], recommends: [] },
    ]);
    assert.equal(row?.["language"], "nb-NO");
  });

  it("give way to a changed episode's newer row", () => {
    const id = "1".padStart(16, "0");
    const { gone, episodes } = changesWork(change(3, 2, { changed: [id] }));
    assert.deepEqual([gone, episodes.length], [[episodeKey(3, id)], 2]);
  });

  it("need no model when episodes only went", async () => {
    const { objects, bucket } = withChanges({ 1: change(2, 0, { replaced: true }) });
    const refuse: TextVectorsService = { embed: () => Promise.reject(new Error("asked")) };
    await embedPiece(
      bucket,
      changesKeys(HOUR, 1, 0).changes,
      0,
      () => HOUR * 3_600_000,
      refuse,
      true,
    );
    const lines = kept(objects, `podcasts/found/2026-12/${HOUR}-01-0-0.jsonl.gz`);
    assert.deepEqual(lines, [{ gone: [episodeKey(2, "")], shows: [] }]);
  });

  it("leave no transcripts while those are turned off", async () => {
    const tags = { transcripts: [{ page: "https://example.com/1.vtt", type: "text/vtt" }] };
    for (const transcripts of [true, false]) {
      const line = JSON.parse(change(1, 1)) as { episodes: object[] };
      line.episodes = line.episodes.map((episode) => ({ ...episode, tags }));
      const { objects, bucket } = withChanges({ 1: `${JSON.stringify(line)}\n` });
      const file = changesKeys(HOUR, 1, 0).changes;
      await embedPiece(bucket, file, 0, () => HOUR * 3_600_000, fakeModel().service, transcripts);
      const left = [...objects.keys()].filter((key) => key.startsWith("podcasts/transcripts/"));
      assert.equal(left.length, transcripts ? 1 : 0);
    }
  });

  it("stay when the model gives no vectors, or wrong ones", async () => {
    const { objects, bucket } = withChanges({ 1: change(1, 65) });
    const key = changesKeys(HOUR, 1, 0).changes;
    const vector = new Float32Array(16).fill(1);
    let calls = 0;
    const answers: [TextVectorsService["embed"], RegExp][] = [
      [async () => ({ ok: false, reason: "not_loaded" }), /not_loaded/],
      [async () => ({ ok: true, ...MADE, vectors: [vector] }), /vector a text/],
      [
        async (texts) => ({ ok: true, ...MADE, vectors: texts.map(() => new Float32Array(1)) }),
        /vector a text/,
      ],
      [
        async (texts) => ({
          ok: true,
          model: "m",
          revision: String(calls++).padStart(32, "0"),
          vectors: texts.map(() => vector),
        }),
        /changed on the way/,
      ],
    ];
    for (const [embed, why] of answers)
      await assert.rejects(
        embedPiece(bucket, key, 0, () => HOUR * 3_600_000, { embed }, true),
        why,
      );
    assert.deepEqual([...objects.keys()], [key]);
    await assert.rejects(
      embedPiece(bucket, "podcasts/x", 0, () => HOUR * 3_600_000, fakeModel().service, true),
      /no changes/,
    );
  });
});

describe("shows the weekly list left", () => {
  const folder = "podcasts/show-changes/2026-12-26";
  const exported = Date.UTC(2026, 11, 26) / 3_600_000;
  const text = (show: number, more = ""): string =>
    `${JSON.stringify({ id: "0".repeat(32), show, title: `Show ${show}`, author: "Ann Host", words: "About.", text: `Show ${show}\u001fAbout.${more}` })}\n`;

  it("keeps the words of a pending export from before the separate words field", async () => {
    const key = `${folder}/texts-000.jsonl`;
    const old = {
      id: "0".repeat(32),
      show: 7,
      author: "Ann Host",
      title: "Seas",
      text: "Seas\u001f\u001fSeashore.",
    };
    const objects = new Map([[key, new TextEncoder().encode(JSON.stringify(old))]]);
    const { service, batches } = fakeModel();
    await embedShows(memoryBucket(objects), key, 0, service);
    assert.equal(batches[0]?.[0], old.text);
    const [, row] = kept(objects, `podcasts/found/shows/${exported}-ff-0-0.jsonl.gz`) as [
      unknown,
      Record<string, unknown>,
    ];
    assert.equal(row.author, old.author);
    assert.equal(row.notes, "Seas\nSeashore.");
    assert.ok(!objects.has(key));
  });

  it("are kept as rows of their own set, a piece at a time, and their file goes", async () => {
    const texts = Array.from({ length: PIECE_EPISODES + 1 }, (_, i) => text(i + 1));
    texts[0] = text(1, "x".repeat(10_000));
    const objects = new Map([
      [`${folder}/texts-000.jsonl`, new TextEncoder().encode(texts.join(""))],
      [`${folder}/removed.txt`, new TextEncoder().encode(`${"0".repeat(32)} 900\n`)],
      ["podcasts/show-changes/x.txt", new Uint8Array(1)],
      ["podcasts/show-changes/2026-02-29/texts-000.jsonl", new Uint8Array(1)],
    ]);
    const bucket = memoryBucket(objects);
    const files = await waitingShows(bucket);
    assert.deepEqual(files, [`${folder}/removed.txt`, `${folder}/texts-000.jsonl`]);
    const { service, batches } = fakeModel();
    const embed = (file: number, piece: number): Promise<{ embedded: number; more: boolean }> =>
      embedShows(bucket, files[file] ?? "", piece, service);
    await assert.rejects(embed(2, 0), /no show changes/);
    assert.deepEqual(await embed(0, 0), { embedded: 0, more: false });
    assert.deepEqual(await embed(1, 0), { embedded: PIECE_EPISODES, more: true });
    assert.deepEqual(await embed(1, 1), { embedded: 1, more: false });
    assert.equal(batches[0]?.[0]?.length, SHOW_TEXT);
    assert.equal(batches[0]?.[1], "Show 2\u001fAbout.");
    assert.deepEqual(await waitingShows(bucket), []);
    assert.deepEqual(kept(objects, `podcasts/found/shows/${exported}-fe-0-0.jsonl.gz`), [
      { gone: [showKey(900)] },
    ]);
    const [head, row] = kept(objects, `podcasts/found/shows/${exported}-ff-0-1.jsonl.gz`) as [
      unknown,
      Record<string, unknown>,
    ];
    assert.deepEqual(head, { ...MADE, gone: [] });
    const { vector, ...rest } = row;
    assert.ok(typeof vector === "string");
    const show = PIECE_EPISODES + 1;
    assert.deepEqual(rest, {
      key: showKey(show),
      title: `Show ${show}`,
      show: "",
      author: "Ann Host",
      notes: "About.",
    });
    // Done again after its file went, nothing is left to do.
    assert.deepEqual(await embed(1, 0), { embedded: 0, more: false });
  });
});
