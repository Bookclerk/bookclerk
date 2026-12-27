// Answers the audio element: from audio saved on the device, or by asking the
// page to fetch it over WebRTC. It never falls back to ordinary web audio.
const CHUNK = 1024 * 1024;
const ASK_MS = 25_000; // Long enough for the page to connect again.

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

function log(event) {
  return fetch("log", { method: "POST", body: JSON.stringify({ worker: true, ...event }) }).catch(
    () => {},
  );
}

/** Asks an open page for bytes. */
async function askPage(clientId, message) {
  const page =
    (clientId && (await self.clients.get(clientId))) ||
    (await self.clients.matchAll({ type: "window" }))[0];
  if (!page) throw new Error("no page");
  const { port1, port2 } = new MessageChannel();
  return new Promise((done, fail) => {
    const timer = setTimeout(() => fail(new Error("the page did not answer")), ASK_MS);
    port1.onmessage = ({ data }) => {
      clearTimeout(timer);
      port1.close();
      if (data instanceof ArrayBuffer) done(data);
      else fail(new Error(String(data)));
    };
    page.postMessage(message, [port2]);
  });
}

/** The bytes from `start` to `end` or the end of start's chunk. */
async function piece(clientId, mode, book, size, start, end) {
  const i = Math.floor(start / CHUNK);
  const from = i * CHUNK;
  const last = Math.min(end, from + CHUNK - 1, size - 1);
  if (mode === "ahead") {
    const cache = await caches.open("audio");
    const hit = await cache.match(new URL(`saved/${book}/${i}`, self.registration.scope).href);
    if (hit)
      return {
        body: (await hit.arrayBuffer()).slice(start - from, last - from + 1),
        last,
        how: "saved",
      };
  }
  return { body: await askPage(clientId, { book, start, end: last }), last, how: "page" };
}

async function answer(event, mode, book, size, long) {
  const range = /^bytes=(\d+)-(\d*)$/.exec(event.request.headers.get("range") ?? "bytes=0-");
  const start = Number(range?.[1] ?? 0);
  if (!range || start >= size) return new Response(null, { status: 416 });
  const end = range[2] ? Math.min(Number(range[2]), size - 1) : size - 1;
  const began = Date.now();
  let first;
  try {
    first = await piece(event.clientId, mode, book, size, start, end);
  } catch (e) {
    event.waitUntil(log({ range: [start, end], failed: String(e) }));
    return Response.error();
  }
  event.waitUntil(log({ range: [start, end], how: first.how, ms: Date.now() - began }));
  const headers = (last) => ({
    "content-type": book.endsWith(".mp3") ? "audio/mpeg" : "audio/mp4",
    "accept-ranges": "bytes",
    "content-range": `bytes ${start}-${last}/${size}`,
    "content-length": String(last - start + 1),
  });
  if (!long) return new Response(first.body, { status: 206, headers: headers(first.last) });
  let next = first;
  const body = new ReadableStream(
    {
      async pull(controller) {
        controller.enqueue(new Uint8Array(next.body));
        if (next.last >= end) return controller.close();
        const at = next.last + 1;
        try {
          next = await piece(event.clientId, mode, book, size, at, end);
          void log({ range: [at, end], how: next.how, long: true });
        } catch (e) {
          void log({ range: [at, end], failed: String(e), long: true });
          controller.error(e);
        }
      },
    },
    { highWaterMark: 0 },
  );
  return new Response(body, { status: 206, headers: headers(end) });
}

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  const path = url.href.split("?")[0].slice(self.registration.scope.length);
  const m = /^(ahead|live)\/([\w.]+)\/(\d+)$/.exec(path);
  if (m) event.respondWith(answer(event, m[1], m[2], Number(m[3]), url.search === "?long"));
});
