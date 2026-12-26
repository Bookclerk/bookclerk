/**
 * Tests streamed fetchTitle files: Response, stream, bytes and lazy bodies
 * register and open once, a 206 sets the start offset and size, a body that
 * starts elsewhere than promised is refused, bad keys are refused, the
 * reply capability table exports `fetchStream`, and the testkit drain cuts
 * and resumes like the host.
 */
import assert from "node:assert/strict";
import { join, dirname } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "../dist");
// File URLs, so the imports also work with Windows paths.
const load = (name) => import(pathToFileURL(join(dist, name)).href);
const fs = await load("fetch-stream.js");
const { drainTestFetch } = await load("testkit-fetch.js");
const abi = await load("abi.js");
const { PluginError } = await load("errors.js");

const text = (s) => new TextEncoder().encode(s);
const decode = (b) => new TextDecoder().decode(b);
const base = { mediaKind: "audio", chapters: [], chapterKind: "tracks" };
// Each file in a reply of its own (a body that fails drops the rest of its
// reply), returning one wire handle per file.
const separately = (files) =>
  files.map((file) => fs.toWireFetch({ ...base, files: [file] }).files[0]);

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
            type: "bytes",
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

// Reading one file keeps the rest of the reply until the host opens or
// releases them, however long that file takes; an unread reply still expires.
{
  fs.clearFetchStreams();
  const realNow = Date.now;
  let now = realNow();
  Date.now = () => now;
  try {
    const files = [
      { key: "part-0001", role: "part", body: text("a") },
      { key: "part-0002", role: "part", body: text("b") },
      { key: "part-0003", role: "part", body: text("c") },
    ];
    const wire = fs.toWireFetch({ ...base, files });
    const unread = fs.toWireFetch({ ...base, files });
    now += fs.FETCH_STREAM_TTL_MS - 1000;
    await new Response(await fs.openFetchStream(wire.files[0].body.id)).text();
    // A slow first file: three days later the rest is still there.
    now += 3 * 24 * 60 * 60 * 1000;
    assert.equal(await new Response(await fs.openFetchStream(wire.files[1].body.id)).text(), "b");
    await assert.rejects(
      fs.openFetchStream(unread.files[0].body.id),
      /no such fetched file stream/,
    );
    // The host lets go of the last file unopened: it is gone.
    await fs.releaseFetchStream(wire.files[2].body.id);
    await assert.rejects(fs.openFetchStream(wire.files[2].body.id), /no such fetched file stream/);
  } finally {
    Date.now = realNow;
  }
}

// The adapter forwards releases to the storefront isolate: one file the host
// lets go of, and the rest of a reply whose body fails to open.
{
  fs.clearFetchStreams();
  const released = [];
  const marked = {
    ...base,
    files: ["s1", "s2", "s3", "s4"].map((id, i) => ({
      key: `part-000${i + 1}`,
      role: "part",
      startOffset: 0,
      body: { fetchStream: id },
    })),
  };
  const wire = fs.adoptFetchReply(
    marked,
    async (id) => {
      if (id === "s2") throw new Error("store went away");
      return new Response(id).body;
    },
    async (ids) => {
      released.push(ids);
    },
  );
  await new Response(await fs.openFetchStream(wire.files[0].body.id)).text();
  await fs.releaseFetchStream(wire.files[3].body.id);
  await fs.releaseFetchStream("unknown");
  assert.deepEqual(released, [["s4"]]);
  await assert.rejects(fs.openFetchStream(wire.files[1].body.id), /store went away/);
  // The body that failed to open is released too: the storefront may still
  // hold it.
  assert.deepEqual(released, [["s4"], ["s2", "s3"]]);
  await assert.rejects(fs.openFetchStream(wire.files[2].body.id), /no such fetched file stream/);
}

// A body that fails to open drops the rest of its reply, so replies whose
// first body keeps failing never fill the registry.
{
  fs.clearFetchStreams();
  const full = (open) =>
    Array.from({ length: abi.MAX_FETCHED_FILES }, () => ({ open, startOffset: 0 }));
  const failing = () => {
    throw new Error("store refused");
  };
  for (let i = 0; i < 3 * (fs.MAX_PENDING_FETCH_STREAMS / abi.MAX_FETCHED_FILES); i++) {
    const [first] = fs.registerFetchReply(full(failing));
    await assert.rejects(fs.openFetchStream(first.id), /store refused/);
  }
  const later = fs.registerFetchReply(full(() => text("ok")));
  assert.equal(await new Response(await fs.openFetchStream(later[0].id)).text(), "ok");
  fs.clearFetchStreams();
}

// A lazy Response from another file version, or a failing one, is refused
// (each in a reply of its own: a failure drops the rest of its reply).
{
  fs.clearFetchStreams();
  const one = (file) => fs.toWireFetch({ ...base, files: [file] }).files[0].body.id;
  const otherVersion = one({
    key: "part-0001",
    role: "part",
    startOffset: 5,
    validator: '"v1"',
    body: async () => new Response("whole file", { headers: { etag: '"v2"' } }),
  });
  const gone = one({
    key: "part-0002",
    role: "part",
    body: async () => new Response("gone", { status: 404 }),
  });
  const again = one({
    key: "part-0003",
    role: "part",
    startOffset: 6,
    body: async () => new Response("whole file"),
  });
  await assert.rejects(fs.openFetchStream(otherVersion), /another version of the file/);
  await assert.rejects(fs.openFetchStream(gone), /HTTP 404/);
  // The same file again from byte 0 (no validator either side): the held
  // prefix is skipped.
  assert.equal(await new Response(await fs.openFetchStream(again)).text(), "file");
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
    Array.from({ length: abi.MAX_FETCHED_FILES + 1 }, (_, i) => ({
      key: `p-${i}`,
      role: "part",
      body: text(""),
    })),
  ]) {
    assert.throws(() => fs.toWireFetch({ ...base, files }), /key|more than/);
  }
  assert.equal(fs.isValidFetchKey("x".repeat(64)), true);
  assert.equal(fs.isValidFetchKey("x".repeat(65)), false);
  for (const device of ["con", "nul", "com1", "lpt9"]) {
    assert.equal(fs.isValidFetchKey(device), false);
  }
  assert.equal(fs.isValidFetchKey("com10"), true);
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

// The registry is bounded: a full one drops the oldest replies nobody is
// reading, and refuses only when replies being read fill it.
{
  fs.clearFetchStreams();
  const replies = Math.floor(fs.MAX_PENDING_FETCH_STREAMS / abi.MAX_FETCHED_FILES);
  const reply = () =>
    Array.from({ length: abi.MAX_FETCHED_FILES }, () => ({ open: () => text(""), startOffset: 0 }));
  const groups = Array.from({ length: replies }, () => fs.registerFetchReply(reply()));
  const extra = fs.registerFetchReply(reply());
  await assert.rejects(fs.openFetchStream(groups[0][0].id), /no such fetched file stream/);
  assert.equal(await new Response(await fs.openFetchStream(groups[1][0].id)).text(), "");
  // Every remaining reply is being read: nothing can be dropped for a new one.
  for (const g of [...groups.slice(2), extra]) await fs.openFetchStream(g[0].id);
  assert.throws(() => fs.registerFetchReply(reply()), /waiting for the host/);
  fs.clearFetchStreams();
}

// A reply refused for room drops nothing: an unread reply that could not make
// enough room stays usable.
{
  fs.clearFetchStreams();
  const replies = Math.floor(fs.MAX_PENDING_FETCH_STREAMS / abi.MAX_FETCHED_FILES);
  const body = () => ({ open: () => text("kept"), startOffset: 0 });
  const full = () => Array.from({ length: abi.MAX_FETCHED_FILES }, body);
  const reading = Array.from({ length: replies }, () => fs.registerFetchReply(full()));
  for (const g of reading) await fs.openFetchStream(g[0].id);
  const unread = fs.registerFetchReply([body(), body()]);
  assert.throws(() => fs.registerFetchReply(full()), /waiting for the host/);
  assert.equal(await new Response(await fs.openFetchStream(unread[0].id)).text(), "kept");
  assert.equal(await new Response(await fs.openFetchStream(unread[1].id)).text(), "kept");
  fs.clearFetchStreams();
}

// A reply refused part-way registers nothing: with the registry full of
// unread replies, the refused one leaves every earlier handle in place.
{
  fs.clearFetchStreams();
  const opened = [];
  const full = () =>
    Array.from({ length: abi.MAX_FETCHED_FILES }, () => ({
      open: () => text("kept"),
      startOffset: 0,
    }));
  const groups = Array.from(
    { length: Math.floor(fs.MAX_PENDING_FETCH_STREAMS / abi.MAX_FETCHED_FILES) },
    () => fs.registerFetchReply(full()),
  );
  assert.throws(
    () =>
      fs.prepareFetchReply({
        ...base,
        files: [
          { key: "a", role: "part", body: () => (opened.push("a"), text("a")) },
          { key: "a", role: "part", body: text("b") },
        ],
      }),
    /repeated/,
  );
  assert.deepEqual(opened, []);
  // Had the refused reply left an entry, the full registry would have
  // dropped the oldest unread reply for it.
  for (const g of groups) {
    assert.equal(await new Response(await fs.openFetchStream(g[0].id)).text(), "kept");
  }
  fs.clearFetchStreams();
}

// Adopting a reply in the same isolate never drops the reply it adopts,
// even when the registry has room for only one of the two.
{
  fs.clearFetchStreams();
  const reading = Array.from({ length: 3 }, () =>
    fs.registerFetchReply(
      Array.from({ length: abi.MAX_FETCHED_FILES }, () => ({
        open: () => text(""),
        startOffset: 0,
      })),
    ),
  );
  for (const g of reading) await fs.openFetchStream(g[0].id);
  // An older unread reply: a refused adoption that left its storefront ids
  // behind would see it dropped first to make room for the retry.
  const [sentinel] = fs.registerFetchReply([{ open: () => text("s"), startOffset: 0 }]);
  // 3 x 511 held and the sentinel: room for 514, so a 300-file reply fits
  // once, not twice.
  const files = Array.from({ length: 300 }, (_, i) => ({
    key: `p-${i}`,
    role: "part",
    body: text(`${i}`),
  }));
  assert.throws(() => fs.toWireFetch({ ...base, files }), /waiting for the host/);
  // Nothing of the refused reply stays: a reply that fits once still does.
  const fits = fs.toWireFetch({ ...base, files: files.slice(0, 257) });
  assert.equal(await new Response(await fs.openFetchStream(fits.files[0].body.id)).text(), "0");
  assert.equal(await new Response(await fs.openFetchStream(sentinel.id)).text(), "s");
  fs.clearFetchStreams();
}

// The host releasing a file retries a storefront release that failed.
{
  fs.clearFetchStreams();
  const released = [];
  let failNext = true;
  const marked = (ids) => ({
    ...base,
    files: ids.map((id, i) => ({
      key: `part-000${i + 1}`,
      role: "part",
      startOffset: 0,
      body: { fetchStream: id },
    })),
  });
  const release = async (ids) => {
    if (failNext) {
      failNext = false;
      throw new Error("storefront busy");
    }
    released.push(ids);
  };
  const first = fs.adoptFetchReply(marked(["s1"]), async () => new Response("").body, release);
  const second = fs.adoptFetchReply(marked(["s2"]), async () => new Response("").body, release);
  await fs.releaseFetchStream(first.files[0].body.id);
  assert.deepEqual(released, []);
  await fs.releaseFetchStream(second.files[0].body.id);
  assert.deepEqual(released, [["s1", "s2"]]);
  fs.clearFetchStreams();
}

// A failed storefront release is retried by the host releasing the same id
// again, and by other registry calls, without a new remote release.
{
  fs.clearFetchStreams();
  const released = [];
  let failures = 2;
  const marked = (ids) => ({
    ...base,
    files: ids.map((id, i) => ({
      key: `part-000${i + 1}`,
      role: "part",
      startOffset: 0,
      body: { fetchStream: id },
    })),
  });
  const release = async (ids) => {
    if (failures > 0) {
      failures -= 1;
      throw new Error("storefront busy");
    }
    released.push(ids);
  };
  const first = fs.adoptFetchReply(marked(["s1"]), async () => new Response("").body, release);
  // The host's DELETE fails twice; its retry of the same id sends it again.
  await fs.releaseFetchStream(first.files[0].body.id);
  await fs.releaseFetchStream(first.files[0].body.id);
  assert.deepEqual(released, []);
  await fs.releaseFetchStream(first.files[0].body.id);
  assert.deepEqual(released, [["s1"]]);
  // Once confirmed, the id is unknown and nothing more is sent.
  await fs.releaseFetchStream(first.files[0].body.id);
  assert.deepEqual(released, [["s1"]]);

  // A release that failed is retried by the next registration or open.
  failures = 1;
  const second = fs.adoptFetchReply(marked(["s2"]), async () => new Response("x").body, release);
  await fs.releaseFetchStream(second.files[0].body.id);
  assert.deepEqual(released, [["s1"]]);
  const third = fs.adoptFetchReply(marked(["s3"]), async () => new Response("x").body, release);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(released, [["s1"], ["s2"]]);
  assert.equal(await new Response(await fs.openFetchStream(third.files[0].body.id)).text(), "x");

  // An open alone retries a failed release: both replies are registered
  // before the release fails, so no registration retries it.
  failures = 1;
  const fourth = fs.adoptFetchReply(marked(["s4"]), async () => new Response("y").body, release);
  const fifth = fs.adoptFetchReply(marked(["s5"]), async () => new Response("z").body, release);
  await fs.releaseFetchStream(fourth.files[0].body.id);
  assert.deepEqual(released, [["s1"], ["s2"]]);
  assert.equal(await new Response(await fs.openFetchStream(fifth.files[0].body.id)).text(), "z");
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(released, [["s1"], ["s2"], ["s4"]]);
  fs.clearFetchStreams();
}

// An open settles its outcome for the RPC hop, and the reader on the far
// side throws a failure again with its code and details.
{
  fs.clearFetchStreams();
  const [good, bad] = fs.registerFetchReply([
    { open: () => text("ok"), startOffset: 0 },
    {
      open: () => {
        throw new PluginError("rate_limited", "slow down", { retryAfterMs: 30000 });
      },
      startOffset: 0,
    },
  ]);
  const ok = await fs.settleOpenFetchStream(good.id);
  assert.equal(await new Response(fs.openedFetchBody(ok)).text(), "ok");
  const settled = await fs.settleOpenFetchStream(bad.id);
  assert.deepEqual(settled, {
    err: { code: "rate_limited", message: "slow down", details: '{"retryAfterMs":30000}' },
  });
  assert.throws(
    () => fs.openedFetchBody(settled),
    (err) => err.wireCode === "rate_limited" && err.details?.retryAfterMs === 30000,
  );
  // A foreign error keeps its code and details too.
  const foreign = Object.assign(new Error("gone"), { code: "not_found", details: { why: "x" } });
  assert.deepEqual(fs.settledFailure(foreign), {
    code: "not_found",
    message: "gone",
    details: '{"why":"x"}',
  });
  assert.throws(() => fs.openedFetchBody({}), /neither a body nor an error/);
  assert.throws(() => fs.openedFetchBody(null), /neither a body nor an error/);
  fs.clearFetchStreams();
}

// Releases that dropping unread replies would queue count against the
// limit before anything is dropped.
{
  fs.clearFetchStreams();
  let down = true;
  const release = async () => {
    if (down) throw new Error("storefront busy");
  };
  const marked = (ids) => ({
    ...base,
    files: ids.map((id, i) => ({
      key: `part-000${i + 1}`,
      role: "part",
      startOffset: 0,
      body: { fetchStream: id },
    })),
  });
  for (let i = 0; i < fs.MAX_PENDING_FETCH_STREAMS - 1; i += 1) {
    const wire = fs.adoptFetchReply(marked([`s${i}`]), async () => new Response("").body, release);
    await fs.releaseFetchStream(wire.files[0].body.id);
  }
  const old = fs.adoptFetchReply(marked(["a", "b"]), async () => new Response("a").body, release);
  fs.registerFetchReply(
    Array.from({ length: fs.MAX_PENDING_FETCH_STREAMS - 2 }, () => ({
      open: () => text(""),
      startOffset: 0,
    })),
  );
  assert.throws(
    () => fs.adoptFetchReply(marked(["c"]), async () => new Response("").body, release),
    /has not confirmed releasing/,
  );
  // A local reply, with no release of its own, is held to the same limit
  // when making room for it would drop a reply the storefront must release.
  assert.throws(
    () => fs.registerFetchReply([{ open: () => text(""), startOffset: 0 }]),
    /has not confirmed releasing/,
  );
  // Nothing was dropped for the refused replies.
  assert.equal(await new Response(await fs.openFetchStream(old.files[0].body.id)).text(), "a");
  down = false;
  fs.clearFetchStreams();
}

// Unconfirmed releases are never given up: past the limit, new replies are
// refused until the storefront confirms them.
{
  fs.clearFetchStreams();
  const released = [];
  let down = true;
  const release = async (ids) => {
    if (down) throw new Error("storefront busy");
    released.push(...ids);
  };
  const marked = (id) => ({
    ...base,
    files: [{ key: "part-0001", role: "part", startOffset: 0, body: { fetchStream: id } }],
  });
  for (let i = 0; i < fs.MAX_PENDING_FETCH_STREAMS; i += 1) {
    const wire = fs.adoptFetchReply(marked(`s${i}`), async () => new Response("").body, release);
    await fs.releaseFetchStream(wire.files[0].body.id);
  }
  assert.throws(
    () => fs.adoptFetchReply(marked("late"), async () => new Response("").body, release),
    /has not confirmed releasing/,
  );
  down = false;
  await fs.releaseFetchStream("unknown");
  assert.equal(released.length, fs.MAX_PENDING_FETCH_STREAMS);
  assert.equal(new Set(released).size, fs.MAX_PENDING_FETCH_STREAMS);
  fs.adoptFetchReply(marked("late"), async () => new Response("").body, release);
  fs.clearFetchStreams();
}

// A 206 is held to the length its range states, and resumed answers come
// back as byte streams.
{
  fs.clearFetchStreams();
  const wire = separately([
    {
      key: "short",
      role: "part",
      startOffset: 4,
      body: async () =>
        new Response("456", { status: 206, headers: { "content-range": "bytes 4-9/10" } }),
    },
    {
      key: "long",
      role: "part",
      startOffset: 4,
      body: async () =>
        new Response("4567890", { status: 206, headers: { "content-range": "Bytes 4-9/10" } }),
    },
    {
      key: "exact",
      role: "part",
      startOffset: 4,
      body: async () =>
        new Response("456789", { status: 206, headers: { "content-range": "bytes 4-9/*" } }),
    },
    {
      key: "skip",
      role: "part",
      startOffset: 4,
      body: async () =>
        new Response("0123456789", { status: 206, headers: { "content-range": "bytes 0-9/10" } }),
    },
    {
      key: "done",
      role: "part",
      startOffset: 10,
      body: async () =>
        new Response(null, { status: 416, headers: { "content-range": "BYTES */10" } }),
    },
  ]);
  const read = async (ref) => new Response(await fs.openFetchStream(ref.body.id)).text();
  await assert.rejects(read(wire[0]), /3 of the 6 bytes it promised/);
  await assert.rejects(read(wire[1]), /more than the 6 bytes/);
  assert.equal(await read(wire[2]), "456789");
  const skipped = await fs.openFetchStream(wire[3].body.id);
  assert.equal(await new Response(skipped).text(), "456789");
  const empty = await fs.openFetchStream(wire[4].body.id);
  // Byte streams (the only kind workerd sends over RPC) take a BYOB reader.
  const byob = empty.getReader({ mode: "byob" });
  assert.equal((await byob.read(new Uint8Array(4))).done, true);
  const again = separately([
    {
      key: "skip",
      role: "part",
      startOffset: 4,
      body: async () => new Response("0123456789"),
    },
  ]);
  const skipStream = await fs.openFetchStream(again[0].body.id);
  skipStream.getReader({ mode: "byob" }).releaseLock();
  // A BYOB reader that took the whole suffix gets `done` on its next read.
  const whole = separately([
    {
      key: "skip",
      role: "part",
      startOffset: 4,
      body: async () => new Response("0123456789"),
    },
  ]);
  const byobWhole = (await fs.openFetchStream(whole[0].body.id)).getReader({ mode: "byob" });
  let got = "";
  for (;;) {
    const { done, value } = await byobWhole.read(new Uint8Array(16));
    if (done) break;
    got += new TextDecoder().decode(value);
  }
  assert.equal(got, "456789");
  fs.clearFetchStreams();
}

// Opening one reply renews only its own siblings.
{
  fs.clearFetchStreams();
  const realNow = Date.now;
  let now = realNow();
  Date.now = () => now;
  try {
    const a = fs.toWireFetch({
      ...base,
      files: [
        { key: "part-0001", role: "part", body: text("a1") },
        { key: "part-0002", role: "part", body: text("a2") },
      ],
    });
    const b = fs.toWireFetch({
      ...base,
      files: [
        { key: "part-0001", role: "part", body: text("b1") },
        { key: "part-0002", role: "part", body: text("b2") },
      ],
    });
    now += fs.FETCH_STREAM_TTL_MS - 1000;
    await new Response(await fs.openFetchStream(a.files[0].body.id)).text();
    now += 2000;
    assert.equal(await new Response(await fs.openFetchStream(a.files[1].body.id)).text(), "a2");
    await assert.rejects(fs.openFetchStream(b.files[1].body.id), /no such fetched file stream/);
  } finally {
    Date.now = realNow;
  }
}

// A 206 that stops before the stated end is refused; one to the end streams.
{
  fs.clearFetchStreams();
  const wire = {
    files: separately([
      {
        key: "part-0001",
        role: "part",
        startOffset: 4,
        body: async () =>
          new Response("456", { status: 206, headers: { "content-range": "bytes 4-6/10" } }),
      },
      {
        key: "part-0002",
        role: "part",
        startOffset: 4,
        body: async () =>
          new Response("456789", { status: 206, headers: { "content-range": "bytes 4-9/10" } }),
      },
    ]),
  };
  await assert.rejects(fs.openFetchStream(wire.files[0].body.id), /not the rest of the file/);
  assert.equal(
    await new Response(await fs.openFetchStream(wire.files[1].body.id)).text(),
    "456789",
  );
}

// resumableBody: a store that ignores Range for the same file has the held
// prefix skipped; caller Range headers never reach the store.
{
  fs.clearFetchStreams();
  const realFetch = globalThis.fetch;
  const sent = [];
  globalThis.fetch = async (_url, init) => {
    const h = new Headers(init?.headers);
    sent.push([h.get("range"), h.get("if-range"), h.get("authorization")]);
    return new Response("0123456789", { headers: { etag: '"v1"' } });
  };
  try {
    const params = { titleId: "t", resume: [{ key: "whole", offset: 4, validator: '"v1"' }] };
    const out = await drainTestFetch({
      ...base,
      files: [
        {
          key: "whole",
          role: "whole",
          ...fs.resumableBody(
            params,
            "whole",
            "https://x/a",
            { headers: { Range: "bytes=0-", Authorization: "Bearer t" } },
            '"v1"',
          ),
        },
      ],
    });
    assert.equal(decode(out.files[0].bytes), "456789");
    assert.deepEqual(sent, [["bytes=4-", '"v1"', "Bearer t"]]);
    // A changed file restarts at 0 and drops the caller's Range.
    sent.length = 0;
    const restart = await drainTestFetch({
      ...base,
      files: [
        {
          key: "whole",
          role: "whole",
          ...fs.resumableBody(
            params,
            "whole",
            "https://x/a",
            { headers: { Range: "bytes=4-" } },
            '"v2"',
          ),
        },
      ],
    });
    assert.equal(decode(restart.files[0].bytes), "0123456789");
    assert.deepEqual(sent, [[null, null, null]]);
  } finally {
    globalThis.fetch = realFetch;
  }
}

// The testkit refuses a body that ends before or after its declared size,
// copies chunks a storefront reuses, and releases what it did not open.
{
  fs.clearFetchStreams();
  await assert.rejects(
    drainTestFetch({
      ...base,
      files: [{ key: "whole", role: "whole", size: 5, body: text("abc") }],
    }),
    /declared size 5/,
  );
  // Like the host, a body past its declared size is the guest's error.
  await assert.rejects(
    drainTestFetch({
      ...base,
      files: [{ key: "whole", role: "whole", size: 2, body: text("abc") }],
    }),
    (err) => err.code === "invalid_params" && /longer than its declared size 2/.test(err.message),
  );
  // An overlong body is refused at the chunk that overflows, even when the
  // body then stalls.
  await assert.rejects(
    drainTestFetch({
      ...base,
      files: [
        {
          key: "whole",
          role: "whole",
          size: 2,
          body: () =>
            new ReadableStream({
              start(c) {
                c.enqueue(text("abc"));
              },
            }),
        },
      ],
    }),
    (err) => err.code === "invalid_params",
  );
  // A cut at zero bytes does not wait for a body that never yields.
  const zero = await drainTestFetch(
    {
      ...base,
      files: [
        {
          key: "whole",
          role: "whole",
          startOffset: 0,
          body: () => new ReadableStream({ start() {} }),
        },
      ],
    },
    { cut: { key: "whole", afterBytes: 0 } },
  );
  assert.equal(zero.cutAt, "whole");
  assert.deepEqual(zero.resume, [{ key: "whole", offset: 0, validator: undefined }]);
  // Nor does any cut wait for a source whose cancel never settles.
  const stuck = () =>
    new ReadableStream({
      start(c) {
        c.enqueue(text("abc"));
      },
      cancel: () => new Promise(() => {}),
    });
  for (const afterBytes of [0, 1]) {
    const cut = await drainTestFetch(
      { ...base, files: [{ key: "whole", role: "whole", startOffset: 0, body: stuck }] },
      { cut: { key: "whole", afterBytes } },
    );
    assert.equal(cut.cutAt, "whole");
    assert.equal(cut.files[0].bytes.length, afterBytes);
  }
  // A storefront that enqueues the same Node Buffer again and again.
  const buffer = Buffer.alloc(2);
  let step = 0;
  const reusedBuffer = await drainTestFetch({
    ...base,
    files: [
      {
        key: "whole",
        role: "whole",
        body: () =>
          // Pulled only when read, so each refill follows the testkit's read.
          new ReadableStream(
            {
              pull(c) {
                if (step === 3) return c.close();
                buffer.set([step * 2, step * 2 + 1]);
                step += 1;
                c.enqueue(buffer);
              },
            },
            { highWaterMark: 0 },
          ),
      },
    ],
  });
  assert.deepEqual([...reusedBuffer.files[0].bytes], [0, 1, 2, 3, 4, 5]);
  const shared = new Uint8Array(2);
  const reused = await drainTestFetch({
    ...base,
    files: [
      {
        key: "whole",
        role: "whole",
        body: () =>
          new ReadableStream({
            type: "bytes",
            pull(c) {
              if (shared[0] === 3) return c.close();
              shared.set(shared[0] === 1 ? [3, 4] : [1, 2]);
              c.enqueue(shared.slice());
            },
          }),
      },
    ],
  });
  assert.deepEqual([...reused.files[0].bytes], [1, 2, 3, 4]);
  // A cut drain leaves nothing registered: a full reply still fits afterwards.
  for (let i = 0; i < 8; i++) {
    await drainTestFetch(
      {
        ...base,
        files: Array.from({ length: abi.MAX_FETCHED_FILES }, (_, j) => ({
          key: `p-${j}`,
          role: "part",
          body: text("x"),
        })),
      },
      { cut: { key: "p-0", afterBytes: 0 } },
    );
  }
  fs.clearFetchStreams();
}

// The store-answer boundary (`fetch_answer` in docs/contributing/fuzzing.md):
// every seed in fuzz/corpus/fetch_answer/ gives its named step, and random
// answers mutated from the seeds give the step an independent reading of
// the rules works out without regular expressions. `FUZZ_ITERATIONS` sets
// the number of random answers (default 20000) and `FUZZ_SEED` the
// generator seed (default: a fixed seed, so pull request runs repeat).
{
  const corpusDir = join(
    dirname(fileURLToPath(import.meta.url)),
    "../../../fuzz/corpus/fetch_answer",
  );
  const { readdirSync, readFileSync } = await import("node:fs");
  const seeds = readdirSync(corpusDir)
    .filter((name) => name.endsWith(".json"))
    .sort()
    .map((name) => ({ name, ...JSON.parse(readFileSync(join(corpusDir, name), "utf8")) }));
  assert.ok(seeds.length >= 25, "fetch_answer corpus is incomplete");

  const isDigits = (t) =>
    t.length >= 1 && t.length <= 15 && [...t].every((c) => c >= "0" && c <= "9");
  const trim = (v) => {
    let a = 0;
    let b = v.length;
    while (a < b && (v[a] === " " || v[a] === "\t")) a += 1;
    while (b > a && (v[b - 1] === " " || v[b - 1] === "\t")) b -= 1;
    return v.slice(a, b);
  };
  // The unit in ASCII lower case, letter by letter (no locale or Unicode
  // case folding: "ſ" is not "s").
  const asciiLower = (t) =>
    [...t]
      .map((c) => (c >= "A" && c <= "Z" ? String.fromCharCode(c.charCodeAt(0) + 32) : c))
      .join("");
  const oracleRange = (value) => {
    if (!value) return undefined;
    const v = trim(value);
    if (asciiLower(v.slice(0, 6)) !== "bytes ") return undefined;
    const parts = v.slice(6).split("/");
    if (parts.length !== 2) return undefined;
    const span = parts[0].split("-");
    if (span.length !== 2 || !isDigits(span[0]) || !isDigits(span[1])) return undefined;
    if (parts[1] !== "*" && !isDigits(parts[1])) return undefined;
    const start = BigInt(span[0]);
    const end = BigInt(span[1]);
    const total = parts[1] === "*" ? undefined : BigInt(parts[1]);
    if (end < start || (total !== undefined && end >= total)) return undefined;
    return { start, end, total };
  };
  const oracleHeld = (value) => {
    const v = trim(value ?? "");
    if (asciiLower(v.slice(0, 8)) !== "bytes */") return undefined;
    const n = v.slice(8);
    return isDigits(n) ? BigInt(n) : undefined;
  };
  const oracle = ({ status, contentRange, answerValidator, startOffset, validator }) => {
    const offset = BigInt(startOffset);
    if (
      offset > 0n &&
      answerValidator != null &&
      validator != null &&
      answerValidator !== validator
    )
      return { kind: "fail" };
    if (status === 416 && offset > 0n && oracleHeld(contentRange) === offset)
      return { kind: "empty" };
    let begins = 0n;
    let length;
    if (status === 206) {
      const range = oracleRange(contentRange);
      if (!range) return { kind: "fail" };
      if (range.total !== undefined && range.end + 1n !== range.total) return { kind: "fail" };
      begins = range.start;
      length = range.end - range.start + 1n;
    } else if (status !== 200) {
      return { kind: "fail" };
    }
    if (
      begins === 0n &&
      offset > 0n &&
      (answerValidator ?? undefined) === (validator ?? undefined)
    ) {
      if (length === undefined) return { kind: "skip", count: startOffset };
      if (length < offset) return { kind: "fail" };
      return { kind: "skip", count: startOffset, length: Number(length - offset) };
    }
    if (begins !== offset) return { kind: "fail" };
    return length === undefined ? { kind: "body" } : { kind: "body", length: Number(length) };
  };
  const run = (c) =>
    fs.answerStep(
      { status: c.status, contentRange: c.contentRange, validator: c.answerValidator ?? undefined },
      c.startOffset,
      c.validator ?? undefined,
    );
  const same = (got, want) =>
    got.kind === want.kind &&
    (want.kind !== "skip" || got.count === want.count) &&
    got.length === want.length;

  // The fixed corpus covers every step, so a short random run need not.
  const seedKinds = new Set();
  for (const seed of seeds) {
    const got = run(seed);
    assert.equal(got.kind, seed.step, seed.name);
    if (seed.step === "skip") assert.equal(got.count, seed.count, seed.name);
    assert.equal(got.length, seed.length, `${seed.name}: length`);
    assert.ok(same(got, oracle(seed)), `${seed.name}: oracle disagrees`);
    seedKinds.add(got.kind);
  }
  assert.deepEqual([...seedKinds].sort(), ["body", "empty", "fail", "skip"]);

  // mulberry32: a seeded generator whose low bits are as random as its high ones.
  let state = Number(process.env.FUZZ_SEED ?? 20261129) | 0;
  const rand = (n) => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) % n;
  };
  const alphabet = [
    "0",
    "1",
    "9",
    "-",
    "/",
    "*",
    " ",
    "\t",
    "\n",
    "b",
    "B",
    "s",
    "S",
    "ſ",
    "١",
    "+",
    "e",
    ".",
    "\u00a0",
    "\x1c",
  ];
  const mutate = (text) => {
    const chars = [...text];
    for (let i = rand(4); i >= 0; i -= 1) {
      const at = rand(chars.length + 1);
      const op = rand(3);
      if (op === 0) chars.splice(at, 0, alphabet[rand(alphabet.length)]);
      else if (op === 1) chars.splice(at, 1);
      else chars[at] = alphabet[rand(alphabet.length)];
    }
    return chars.join("");
  };
  const statuses = [200, 206, 206, 206, 416, 416, 403, 500, 0];
  const validators = [null, '"a"', '"b"'];
  const kinds = new Set();
  const iterations = Number(process.env.FUZZ_ITERATIONS ?? 20000);
  for (let i = 0; i < iterations; i += 1) {
    const seed = seeds[rand(seeds.length)];
    const offsets = [0, 1, 5, 9, 10, 100, 999999999999998, seed.startOffset];
    const off = offsets[rand(offsets.length)];
    const ranges = [
      seed.contentRange,
      `bytes ${rand(12)}-${rand(12)}/${rand(14)}`,
      `bytes */${rand(12)}`,
      `bytes */${off}`,
      `bytes ${off}-${off + rand(3)}/${off + rand(4)}`,
      `bytes 0-${off + rand(3)}/${rand(2) ? "*" : off + rand(4)}`,
    ];
    let contentRange = ranges[rand(ranges.length)];
    if (contentRange !== null && rand(2) === 0) contentRange = mutate(contentRange);
    const c = {
      status: rand(3) === 0 ? statuses[rand(statuses.length)] : seed.status,
      contentRange,
      answerValidator: validators[rand(3)],
      startOffset: rand(4) === 0 ? offsets[rand(offsets.length)] : off,
      validator: validators[rand(3)],
    };
    const got = run(c);
    const want = oracle(c);
    assert.ok(
      same(got, want),
      `${JSON.stringify(c)}: got ${JSON.stringify(got)}, oracle ${JSON.stringify(want)}`,
    );
    if (got.kind === "fail") assert.equal(typeof got.message, "string");
    kinds.add(got.kind);
  }
  // A full-length run should still reach every step; a short replay
  // (FUZZ_ITERATIONS) only compares what it draws.
  if (iterations >= 10000) {
    assert.deepEqual(
      [...kinds].sort(),
      ["body", "empty", "fail", "skip"],
      "random answers reach every step",
    );
  }
}

// A body that fails after sending bytes records its error by id, answered
// once; the far side of an RPC hop reads it back and fails with it.
{
  fs.clearFetchStreams();
  const [ref] = fs.registerFetchReply([
    {
      open: () =>
        new ReadableStream({
          type: "bytes",
          start(c) {
            c.enqueue(text("par"));
          },
          pull() {
            throw new PluginError("rate_limited", "slow down", { retryAfterMs: 30000 });
          },
        }),
      startOffset: 0,
    },
  ]);
  const opened = await fs.openFetchStream(ref.id);
  // As it crosses the hop: the bytes, then a plain error with no code.
  const plain = opened.getReader();
  const crossed = new ReadableStream({
    async pull(c) {
      try {
        const { done, value } = await plain.read();
        if (done) c.close();
        else c.enqueue(value);
      } catch {
        throw new Error("Network connection lost.");
      }
    },
  });
  const typed = fs.withRemoteFailure(crossed, async () => fs.takeFetchStreamFailure(ref.id));
  const reader = typed.getReader();
  const first = await reader.read();
  assert.equal(decode(first.value), "par");
  await assert.rejects(
    reader.read(),
    (err) => err.wireCode === "rate_limited" && err.details?.retryAfterMs === 30000,
  );
  assert.equal(fs.takeFetchStreamFailure(ref.id), null, "answered once");
  // With nothing recorded, the error as it arrived stands.
  const bare = fs.withRemoteFailure(
    new ReadableStream({
      pull() {
        throw new Error("Network connection lost.");
      },
    }),
    async () => null,
  );
  await assert.rejects(bare.getReader().read(), /Network connection lost/);
  // A lookup that fails itself leaves the arriving error too.
  const failingLookup = fs.withRemoteFailure(
    new ReadableStream({
      pull() {
        throw new Error("gone");
      },
    }),
    async () => {
      throw new Error("lookup failed");
    },
  );
  await assert.rejects(failingLookup.getReader().read(), /gone/);
  // A Python storefront answers bytes or a `Response`, not always a stream:
  // both reach the host, and a `Response` is still held to the file's offset.
  const answered = async (body, startOffset) => {
    const wire = fs.adoptFetchReply(
      {
        ...base,
        files: [{ key: "part-0001", role: "part", startOffset, body: { fetchStream: "py" } }],
      },
      async () => fs.withRemoteFailure(fs.openedFetchBody({ ok: body }), async () => null),
    );
    return new Response(await fs.openFetchStream(wire.files[0].body.id)).text();
  };
  assert.equal(await answered(text("bytes"), 0), "bytes");
  assert.equal(await answered(new Response("whole"), 0), "whole");
  assert.equal(await answered(new Response("whole"), 2), "ole", "an ignored range is skipped");
  await assert.rejects(answered(new Response("no", { status: 503 }), 0), /503/);
  // An untyped failure (a dropped connection) records nothing, so the host
  // keeps the transport error its read failed with.
  const [untyped] = fs.registerFetchReply([
    {
      open: () =>
        new ReadableStream({
          type: "bytes",
          start(c) {
            c.enqueue(text("par"));
          },
          pull() {
            throw new TypeError("Network connection lost.");
          },
        }),
      startOffset: 0,
    },
  ]);
  const untypedReader = (await fs.openFetchStream(untyped.id)).getReader();
  assert.equal(decode((await untypedReader.read()).value), "par");
  await assert.rejects(untypedReader.read(), /Network connection lost/);
  assert.equal(fs.takeFetchStreamFailure(untyped.id), null, "nothing recorded");
  // A body that ends cleanly records nothing.
  const [clean] = fs.registerFetchReply([{ open: () => text("whole"), startOffset: 0 }]);
  assert.equal(await new Response(await fs.openFetchStream(clean.id)).text(), "whole");
  assert.equal(fs.takeFetchStreamFailure(clean.id), null);
  fs.clearFetchStreams();
}

console.log("fetch-stream: ok");

// A pinned reply (a committed database write's frames) registers past a
// full registry and is never dropped to make room for a later reply.
{
  fs.clearFetchStreams();
  const fill = (length) =>
    fs.registerFetchReply(
      Array.from({ length }, () => ({
        open: () => text(""),
        startOffset: 0,
      })),
    );
  fill(fs.MAX_PENDING_FETCH_STREAMS);
  const [pinned] = fs.registerFetchReply(
    [{ open: () => text("committed"), startOffset: 0 }],
    undefined,
    undefined,
    true,
  );
  assert.ok(pinned, "a pinned reply registers past a full registry");
  // Making room for the rest of the registry drops every unpinned reply;
  // the pinned one still counts against the room.
  fill(fs.MAX_PENDING_FETCH_STREAMS - 1);
  assert.equal(
    await new Response(await fs.openFetchStream(pinned.id)).text(),
    "committed",
    "a pinned reply is never dropped for room",
  );
  fs.clearFetchStreams();
}

// Committed frames past one scalar cross pinned; a read's function does
// not, and the bridge registers the marker the same way.
{
  fs.clearFetchStreams();
  const reply = await load("db-stream-reply.js");
  const big = reply.prepareStreamedFrames(new Uint8Array(abi.MAX_SCALAR_BYTES + 1));
  assert.equal(big.pinned, true);
  const lazy = reply.prepareStreamedFrames(() => new Uint8Array([1]));
  assert.equal(lazy.pinned, undefined);
  let released = [];
  const ref = reply.adoptStreamedFrames(
    big,
    async () => new Response("x").body,
    async (ids) => {
      released = ids;
    },
  );
  assert.ok(ref instanceof fs.FetchStreamRef);
  assert.deepEqual(released, []);
  // A bridge registration that fails releases the adapter-side body.
  fs.registerFetchReply(
    Array.from({ length: fs.MAX_PENDING_FETCH_STREAMS }, () => ({
      open: () => text(""),
      startOffset: 0,
    })),
    undefined,
    undefined,
    true,
  );
  assert.throws(
    () =>
      reply.adoptStreamedFrames(
        { fetchStream: "adapter-read" },
        async () => new Response("").body,
        async (ids) => {
          released = ids;
        },
      ),
    (err) => err.wireCode === "unavailable",
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(released, ["adapter-read"]);
  // A pinned marker still registers.
  assert.ok(
    reply.adoptStreamedFrames(big, async () => new Response("x").body) instanceof fs.FetchStreamRef,
  );
  fs.clearFetchStreams();
}

console.log("fetch-stream pinned: ok");
