/**
 * Tests streamed fetchTitle files: Response, stream, bytes and lazy bodies
 * register and open once, a 206 sets the start offset and size, a body that
 * starts elsewhere than promised is refused, bad keys are refused, the
 * reply capability table exports `fetchStream`, and the testkit drain cuts
 * and resumes like the host.
 */
import assert from "node:assert/strict";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "../dist");
const fs = await import(join(dist, "fetch-stream.js"));
const { drainTestFetch } = await import(join(dist, "testkit-fetch.js"));

const text = (s) => new TextEncoder().encode(s);
const decode = (b) => new TextDecoder().decode(b);
const base = { mediaKind: "audio", chapters: [], chapterKind: "tracks" };

// Every kind of body drains in order; a lazy body is not called before its read.
{
  fs.clearFetchStreams();
  let calls = 0;
  const out = await drainTestFetch({
    ...base,
    files: [
      { key: "part-0001", role: "part", body: text("one") },
      {
        key: "part-0002",
        role: "part",
        body: () =>
          new ReadableStream({
            start(c) {
              c.enqueue(text("two"));
              c.close();
            },
          }),
      },
      {
        key: "cover",
        role: "cover",
        body: () => {
          calls += 1;
          return new Response("jpeg", { headers: { "content-type": "image/jpeg" } });
        },
      },
    ],
  });
  assert.deepEqual(
    out.files.map((f) => [f.key, decode(f.bytes)]),
    [
      ["part-0001", "one"],
      ["part-0002", "two"],
      ["cover", "jpeg"],
    ],
  );
  assert.equal(calls, 1);
  assert.equal(out.cutAt, undefined);
}

// A lazy 206 at the promised offset streams; each id opens once.
{
  fs.clearFetchStreams();
  const wire = fs.toWireFetch({
    ...base,
    files: [
      {
        key: "whole",
        role: "whole",
        startOffset: 6,
        size: 11,
        body: () =>
          new Response("world", { status: 206, headers: { "content-range": "bytes 6-10/11" } }),
      },
    ],
  });
  const file = wire.files[0];
  assert.equal(file.startOffset, 6);
  assert.ok(file.body instanceof fs.FetchStreamRef);
  const stream = await fs.openFetchStream(file.body.id);
  assert.equal(await new Response(stream).text(), "world");
  await assert.rejects(fs.openFetchStream(file.body.id), /no such fetched file stream/);
}

// An already-made Response or stream is refused: workerd cannot read it in
// the later request that drains the file.
{
  fs.clearFetchStreams();
  for (const body of [new Response("x"), new ReadableStream()]) {
    assert.throws(
      () => fs.prepareFetchReply({ ...base, files: [{ key: "whole", role: "whole", body }] }),
      /return a function/,
    );
  }
}

// Reading one file keeps the rest of the reply alive for a day, past the original TTL.
{
  fs.clearFetchStreams();
  const realNow = Date.now;
  let now = realNow();
  Date.now = () => now;
  try {
    const wire = fs.toWireFetch({
      ...base,
      files: [
        { key: "part-0001", role: "part", body: text("a") },
        { key: "part-0002", role: "part", body: text("b") },
        { key: "part-0003", role: "part", body: text("c") },
      ],
    });
    now += fs.FETCH_STREAM_TTL_MS - 1000;
    await new Response(await fs.openFetchStream(wire.files[0].body.id)).text();
    // A slow first file: hours later the rest is still there.
    now += fs.FETCH_STREAM_READING_TTL_MS - 1000;
    assert.equal(await new Response(await fs.openFetchStream(wire.files[1].body.id)).text(), "b");
    now += fs.FETCH_STREAM_READING_TTL_MS + 1000;
    await assert.rejects(fs.openFetchStream(wire.files[2].body.id), /no such fetched file stream/);
  } finally {
    Date.now = realNow;
  }
}

// A lazy Response that starts elsewhere than promised, or fails, is refused.
{
  fs.clearFetchStreams();
  const wire = fs.toWireFetch({
    ...base,
    files: [
      {
        key: "part-0001",
        role: "part",
        startOffset: 5,
        body: async () => new Response("whole file"),
      },
      { key: "part-0002", role: "part", body: async () => new Response("gone", { status: 404 }) },
    ],
  });
  await assert.rejects(fs.openFetchStream(wire.files[0].body.id), /not the promised 5/);
  await assert.rejects(fs.openFetchStream(wire.files[1].body.id), /HTTP 404/);
}

// A resumed file the host already holds whole: the store's 416 for a range
// from the end reads as an empty body, not a failure; any other 416 fails.
{
  fs.clearFetchStreams();
  const wire = fs.toWireFetch({
    ...base,
    files: [
      {
        key: "part-0001",
        role: "part",
        startOffset: 10,
        body: async () =>
          new Response(null, { status: 416, headers: { "content-range": "bytes */10" } }),
      },
      {
        key: "part-0002",
        role: "part",
        startOffset: 4,
        body: async () =>
          new Response(null, { status: 416, headers: { "content-range": "bytes */10" } }),
      },
    ],
  });
  const done = await fs.openFetchStream(wire.files[0].body.id);
  assert.equal((await new Response(done).arrayBuffer()).byteLength, 0);
  await assert.rejects(fs.openFetchStream(wire.files[1].body.id), /HTTP 416/);
}

// Bad and repeated keys, and too many files, are refused before anything registers.
{
  fs.clearFetchStreams();
  for (const files of [
    [{ key: "Part 1", role: "part", body: text("") }],
    [
      { key: "a", role: "part", body: text("") },
      { key: "a", role: "part", body: text("") },
    ],
    Array.from({ length: 1025 }, (_, i) => ({ key: `p-${i}`, role: "part", body: text("") })),
  ]) {
    assert.throws(() => fs.toWireFetch({ ...base, files }), /key|more than/);
  }
  assert.equal(fs.isValidFetchKey("x".repeat(64)), true);
  assert.equal(fs.isValidFetchKey("x".repeat(65)), false);
}

// The testkit drain cuts a file; the resume list then restarts it at the cut.
{
  fs.clearFetchStreams();
  const full = "0123456789";
  const seen = [];
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (_url, init) => {
    const range = new Headers(init?.headers).get("range");
    seen.push(range);
    if (range) {
      const start = Number(/bytes=(\d+)-/.exec(range)[1]);
      return new Response(full.slice(start), {
        status: 206,
        headers: { "content-range": `bytes ${start}-9/10` },
      });
    }
    return new Response(full);
  };
  try {
    const params = { titleId: "t", resume: [] };
    const first = await drainTestFetch(
      {
        ...base,
        files: [
          { key: "whole", role: "whole", ...fs.resumableBody(params, "whole", "https://x/a") },
        ],
      },
      { cut: { key: "whole", afterBytes: 4 } },
    );
    assert.equal(first.cutAt, "whole");
    assert.deepEqual(first.resume, [{ key: "whole", offset: 4, validator: undefined }]);
    const retry = { titleId: "t", resume: first.resume };
    const second = await drainTestFetch({
      ...base,
      files: [{ key: "whole", role: "whole", ...fs.resumableBody(retry, "whole", "https://x/a") }],
    });
    assert.equal(second.files[0].startOffset, 4);
    assert.equal(decode(first.files[0].bytes) + decode(second.files[0].bytes), full);
    assert.deepEqual(seen, [null, "bytes=4-"]);
    // A changed validator restarts the file.
    const changed = fs.resumableBody(
      { titleId: "t", resume: [{ key: "whole", offset: 4, validator: '"old"' }] },
      "whole",
      "https://x/a",
      {},
      '"new"',
    );
    assert.equal(changed.startOffset, 0);
  } finally {
    globalThis.fetch = realFetch;
  }
}

// Across the storefront/adapter boundary only plain markers travel; the
// adapter opens the storefront's body through the callback on first read.
{
  fs.clearFetchStreams();
  const marked = fs.prepareFetchReply({
    ...base,
    files: [{ key: "whole", role: "whole", size: 3, body: () => text("abc") }],
  });
  const crossed = structuredClone(marked);
  assert.deepEqual(Object.keys(crossed.files[0].body), ["fetchStream"]);
  const opened = [];
  const wire = fs.adoptFetchReply(crossed, async (id) => {
    opened.push(id);
    return fs.openFetchStream(id);
  });
  assert.equal(opened.length, 0, "nothing opens before the host reads");
  const stream = await fs.openFetchStream(wire.files[0].body.id);
  assert.equal(await new Response(stream).text(), "abc");
  assert.deepEqual(opened, [crossed.files[0].body.fetchStream]);
  assert.throws(
    () =>
      fs.adoptFetchReply(
        { ...base, files: [{ key: "x", role: "part", body: {} }] },
        async () => null,
      ),
    /has no body/,
  );
}

// The registry is bounded.
{
  fs.clearFetchStreams();
  for (let i = 0; i < fs.MAX_PENDING_FETCH_STREAMS; i++) {
    fs.registerFetchStream(() => text(""), 0);
  }
  assert.throws(() => fs.registerFetchStream(() => text(""), 0), /waiting for the host/);
  fs.clearFetchStreams();
}

console.log("fetch-stream: ok");
