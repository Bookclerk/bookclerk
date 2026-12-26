import "./sdk.ts";
import { NOTHING, book, section, serve, type Answer } from "./fake.ts";

import assert from "node:assert/strict";
import { afterEach, beforeEach, mock, test } from "node:test";

import type { FetchTitleParams } from "@bookclerk/plugin-sdk/workerd";
import {
  answerStep,
  responseValidator,
} from "../node_modules/@bookclerk/plugin-sdk/dist/fetch-stream.js";

const { chapterMarkers, fetchTitle, qualityOf } = await import("../src/fetch.ts");
const client = await import("../src/client.ts");

beforeEach(() => client.resetClient());
afterEach(() => mock.restoreAll());

const MD5 = "088983d01f03953a007ac8e8bb93ae21";

/** The archive's item: each section in both qualities. */
const ITEM = {
  files: [1, 2].flatMap((n) => [
    { name: `part_${n}.mp3`, length: "119.5", size: "2000", md5: MD5 },
    {
      name: `part_${n}_64kb.mp3`,
      original: `part_${n}.mp3`,
      length: "1:59",
      size: "1000",
      md5: MD5.toUpperCase(),
    },
  ]),
};

/** Serves one book and its archive item; anything else is audio. */
function store(given: object, item: Answer = ITEM) {
  return serve((url) => {
    if (url.hostname === "librivox.org") return { books: [given] };
    if (url.pathname.startsWith("/metadata/")) return item;
    return new Response("audio");
  });
}

/** A fetch as the host asks for one. */
function wanted(titleId: string, resume: object[] = []): FetchTitleParams {
  return { titleId, accountId: "a", resume } as unknown as FetchTitleParams;
}

const EMMA = book({ id: "86", title: "Emma" });

test("each section is a part from the readers' own MP3, with its chapter", async () => {
  const seen = store(EMMA);
  const got = await fetchTitle(wanted("86"), "128");
  assert.equal(got.mediaKind, "audio");
  assert.equal(got.chapterKind, "chapters");
  assert.deepEqual(got.chapters, [
    { title: "Chapter 1", startMs: 0 },
    { title: "Chapter 2", startMs: 119_500 },
  ]);
  assert.deepEqual(
    got.files.map(({ key, role, title, size, durationMs, validator }) => ({
      key,
      role,
      title,
      size,
      durationMs,
      validator,
    })),
    [
      {
        key: "part-0001",
        role: "part",
        title: "Chapter 1",
        size: 2000,
        durationMs: 119_500,
        validator: MD5,
      },
      {
        key: "part-0002",
        role: "part",
        title: "Chapter 2",
        size: 2000,
        durationMs: 119_500,
        validator: MD5,
      },
      {
        key: "cover",
        role: "cover",
        title: undefined,
        size: undefined,
        durationMs: undefined,
        validator: undefined,
      },
    ],
  );
  assert.equal(seen.urls.length, 2, "nothing is downloaded before the host reads it");
  const body = got.files[0]?.body;
  assert.ok(typeof body === "function");
  await body();
  assert.equal(seen.urls[2]?.href, "https://archive.org/download/some_item/part_1.mp3");
  assert.equal(seen.ranges[2], null);
});

test("the smaller files are used when asked for, or when there is nothing else", async () => {
  const seen = store(EMMA);
  const small = await fetchTitle(wanted("86"), "64");
  assert.equal(small.files[0]?.size, 1000);
  assert.equal(small.files[0]?.durationMs, 119_000);
  assert.equal(seen.urls[1]?.href, "https://archive.org/metadata/some_item");
  mock.restoreAll();
  store(EMMA, {});
  const unlisted = await fetchTitle(wanted("86"), "128");
  assert.equal(unlisted.files[0]?.size, undefined);
  // The archive says nothing, so chapters come from LibriVox's lengths.
  assert.equal(unlisted.chapters?.[1]?.startMs, 120_000);
});

test("a download resumes only the version it began with", async () => {
  const seen = store(EMMA);
  const got = await fetchTitle(
    wanted("86", [
      { key: "part-0001", offset: 500, validator: MD5 },
      { key: "part-0002", offset: 500, validator: "0".repeat(32) },
    ]),
    "128",
  );
  assert.equal(got.files[0]?.startOffset, 500);
  assert.equal(got.files[1]?.startOffset ?? 0, 0);
  for (const file of got.files.slice(0, 2)) {
    assert.ok(typeof file.body === "function");
    await file.body();
  }
  assert.deepEqual(seen.ranges.slice(2), ["bytes=500-", null]);
});

test("the SDK accepts the archive's answer to a resumed download", async () => {
  // What the SDK does with the answer, whose ETag is never the listed MD5.
  const resumed = async (status: number, range?: string) => {
    client.resetClient();
    serve((url) => {
      if (url.hostname === "librivox.org") return { books: [EMMA] };
      if (url.pathname.startsWith("/metadata/")) return ITEM;
      const headers = new Headers({ etag: '"451ecdff-9e59a3"' });
      if (range !== undefined) headers.set("content-range", range);
      return new Response("audio", { status, headers });
    });
    const got = await fetchTitle(
      wanted("86", [{ key: "part-0001", offset: 500, validator: MD5 }]),
      "128",
    );
    const body = got.files[0]?.body;
    assert.ok(typeof body === "function");
    const answer = await body();
    assert.ok(answer instanceof Response);
    assert.equal(await answer.clone().text(), "audio");
    mock.restoreAll();
    return answerStep(
      {
        status: answer.status,
        contentRange: answer.headers.get("content-range"),
        validator: responseValidator(answer),
      },
      500,
      MD5,
    );
  };
  assert.deepEqual(await resumed(206, "bytes 500-1999/2000"), { kind: "body", length: 1500 });
  assert.deepEqual(await resumed(200), { kind: "skip", count: 500 });
  // A file of another size is another version.
  assert.equal((await resumed(206, "bytes 500-2999/3000")).kind, "fail");
});

test("chapters are left out when a length before the last is unknown", () => {
  const read = (seconds: (number | undefined)[]) =>
    seconds.map((s) => ({ readers: [], ...(s === undefined ? {} : { seconds: s }) }));
  assert.deepEqual(chapterMarkers(read([undefined, 60]), []), []);
  assert.deepEqual(chapterMarkers(read([60, undefined]), []), [
    { title: "Section 1", startMs: 0 },
    { title: "Section 2", startMs: 60_000 },
  ]);
});

test("a book that cannot be downloaded says why", async () => {
  const cases: [object, string][] = [
    [book({ id: "86", title: "Emma", sections: [] }), "not_found"],
    [book({ id: "86", title: "Emma", sections: [section(1, { listen_url: "" })] }), "not_found"],
    [
      book({
        id: "86",
        title: "Emma",
        sections: Array.from({ length: 512 }, (_, i) => section(i + 1)),
      }),
      "unsupported",
    ],
    [
      book({
        id: "86",
        title: "Emma",
        sections: Array.from({ length: 9 }, (_, i) =>
          section(i + 1, { listen_url: `https://archive.org/download/item${i}/a.mp3` }),
        ),
      }),
      "unsupported",
    ],
  ];
  for (const [given, code] of cases) {
    client.resetClient();
    store(given);
    await assert.rejects(fetchTitle(wanted("86"), "128"), { code });
    mock.restoreAll();
  }
  client.resetClient();
  serve(() => NOTHING);
  await assert.rejects(fetchTitle(wanted("86"), "128"), { code: "not_found" });
  await assert.rejects(fetchTitle(wanted("no"), "128"), { code: "not_found" });
});

test("the archive failing fails the download instead of lowering its quality", async () => {
  store(EMMA, new Response("busy", { status: 503 }));
  await assert.rejects(fetchTitle(wanted("86"), "128"), { code: "unavailable" });
});

test("the quality setting defaults to the readers' own files", () => {
  assert.equal(qualityOf({ quality: "64" }), "64");
  assert.equal(qualityOf({ quality: "128" }), "128");
  assert.equal(qualityOf({ quality: 7 }), "128");
  assert.equal(qualityOf(undefined), "128");
});
