// The test page: one WebRTC connection, answers for the service worker, and
// a record of how far playback got while the page was paused.
const $ = (id) => document.getElementById(id);
const audio = $("audio");
const CHUNK = 1024 * 1024;
const AHEAD_SECONDS = 70 * 60;
const run = Math.random().toString(36).slice(2, 8);
let config,
  pc,
  connecting,
  book,
  mode,
  saving = false;

/** Shows a line and sends it to the host's results. */
function log(event) {
  $("log").textContent =
    `${new Date().toLocaleTimeString()} ${JSON.stringify(event)}\n${$("log").textContent}`.slice(
      0,
      6000,
    );
  fetch("log", { method: "POST", keepalive: true, body: JSON.stringify({ run, ...event }) }).catch(
    () => {},
  );
}

/** Opens the WebRTC connection, once for any number of callers. */
function connect() {
  if (pc?.connectionState === "connected") return Promise.resolve();
  connecting ??= until(25000, (done, fail) => open().then(done, fail)).finally(
    () => (connecting = undefined),
  );
  return connecting;
}

async function open() {
  pc?.close();
  const began = performance.now();
  const next = new RTCPeerConnection({
    iceServers: config.iceServers,
    iceTransportPolicy: $("relay").checked ? "relay" : "all",
  });
  pc = next;
  // Kinds and address families only, never an address.
  const mine = new Set();
  next.addEventListener("icecandidate", ({ candidate: c }) => {
    if (c?.candidate) mine.add(kind(c.candidate));
  });
  next.addEventListener("iceconnectionstatechange", () =>
    log({ ice: next.iceConnectionState, ms: Math.round(performance.now() - began) }),
  );
  next.createDataChannel("hold");
  await next.setLocalDescription(await next.createOffer());
  await until(6000, (done) => {
    const check = () => next.iceGatheringState === "complete" && done();
    next.addEventListener("icegatheringstatechange", check);
    check();
  }).catch(() => {}); // Offer what was found so far.
  const res = await fetch("offer", { method: "POST", body: JSON.stringify(next.localDescription) });
  if (!res.ok) throw new Error(`offer refused: ${res.status}`);
  const answer = await res.json();
  const theirs = new Set((answer.sdp.match(/candidate:.*/g) ?? []).map(kind));
  log({ phone_candidates: [...mine], host_candidates: [...theirs] });
  await next.setRemoteDescription(answer);
  await until(15000, (done, fail) => {
    const check = () => {
      if (next.connectionState === "connected") done();
      if (["failed", "closed"].includes(next.connectionState))
        fail(new Error(next.connectionState));
    };
    next.addEventListener("connectionstatechange", check);
    check();
  });
  next.addEventListener("connectionstatechange", () => {
    $("state").textContent = `Connection: ${next.connectionState}`;
    log({ connection: next.connectionState });
    // A change between Wi-Fi and mobile data ends the old path.
    if (pc === next && ["disconnected", "failed"].includes(next.connectionState)) {
      next.close();
      void reconnect();
    }
  });
  const how = await path(next);
  $("state").textContent = `Connected (${how})`;
  log({ connected: how, ms: Math.round(performance.now() - began) });
}

/** The kind and address family of an ICE candidate, such as "srflx v4". */
function kind(line) {
  const [, , , , address = "", , , type] = line.split(" ");
  const family = address.endsWith(".local") ? "hidden" : address.includes(":") ? "v6" : "v4";
  return `${type} ${family}`;
}

/** Connects again after a drop, a few times. */
async function reconnect() {
  for (let i = 0; i < 4; i++) {
    try {
      return await connect();
    } catch (e) {
      log({ reconnect_failed: String(e), attempt: i });
      $("state").textContent = `Could not connect: ${e.message}`;
      await new Promise((r) => setTimeout(r, 2000));
    }
  }
}

/** Starts the audio again where it stopped, once the connection is back. */
let restarts = 0;
async function resume() {
  if (mode === "plain" || restarts >= 5) return;
  restarts++;
  const at = audio.currentTime;
  await reconnect();
  audio.addEventListener("loadedmetadata", () => (audio.currentTime = at), { once: true });
  audio.load();
  log({ resumed_at: at });
  await audio.play().catch((e) => log({ play_failed: String(e) }));
}
audio.addEventListener("error", () => void resume());

/** Names the kind of path in use: host, srflx, prflx or relay. */
async function path(conn) {
  const stats = await conn.getStats();
  const all = [...stats.values()];
  const id = all.find((s) => s.type === "transport")?.selectedCandidatePairId;
  const pair =
    stats.get(id) ??
    all.find((s) => s.type === "candidate-pair" && s.nominated && s.state === "succeeded");
  if (!pair) return "unknown";
  const [here, there] = [stats.get(pair.localCandidateId), stats.get(pair.remoteCandidateId)];
  // Browsers may hide the address. The host's log then has the IP version.
  const address = there?.address ?? there?.ip ?? "";
  const family = !address ? "IP version hidden" : address.includes(":") ? "IPv6" : "IPv4";
  return `${here?.candidateType} to ${there?.candidateType}, ${family}`;
}

/** A promise with a time limit. */
function until(ms, start) {
  return new Promise((done, fail) => {
    const timer = setTimeout(() => fail(new Error("timed out")), ms);
    start(
      (v) => (clearTimeout(timer), done(v)),
      (e) => (clearTimeout(timer), fail(e)),
    );
  });
}

/** Fetches bytes over one data channel, connecting again once if needed. */
async function range(id, start, end) {
  for (let attempt = 0; ; attempt++) {
    let used;
    try {
      await connect();
      used = pc;
      return await ask(id, start, end);
    } catch (e) {
      log({ range_failed: String(e), start, attempt });
      // Another request may have opened a new connection already: keep that one.
      if (used && used === pc) used.close();
      if (attempt === 1) throw e;
    }
  }
}

function ask(id, start, end) {
  const channel = pc.createDataChannel("range");
  channel.binaryType = "arraybuffer";
  const out = new Uint8Array(end - start + 1);
  let at = 0;
  let quiet;
  return until(30000, (done, fail) => {
    // A dead path can look connected, so give up after 6 s without data.
    const alive = () => {
      clearTimeout(quiet);
      quiet = setTimeout(() => fail(new Error("no data for 6 s")), 6000);
    };
    alive();
    channel.onopen = () => channel.send(JSON.stringify({ book: id, start, end }));
    channel.onclose = channel.onerror = () => fail(new Error("channel closed"));
    channel.onmessage = ({ data }) => {
      if (typeof data === "string" || at + data.byteLength > out.length)
        return fail(new Error("bad answer"));
      alive();
      out.set(new Uint8Array(data), at);
      at += data.byteLength;
      if (at === out.length) done(out.buffer);
    };
  }).finally(() => {
    clearTimeout(quiet);
    channel.onclose = channel.onerror = null;
    channel.close();
  });
}

const key = (id, i) => new URL(`saved/${id}/${i}`, location.href).href;

/** Keeps the next stretch of the book on the device. */
async function saveAhead() {
  if (window.asleep || saving || mode !== "ahead" || !audio.duration) return;
  saving = true;
  try {
    const cache = await caches.open("audio");
    const perSecond = book.size / audio.duration;
    const first = Math.floor((audio.currentTime * perSecond) / CHUNK);
    const last = Math.min(
      Math.floor((book.size - 1) / CHUNK),
      Math.ceil(((audio.currentTime + AHEAD_SECONDS) * perSecond) / CHUNK),
    );
    let have = 0;
    for (let i = first; i <= last; i++) {
      if (!(await cache.match(key(book.id, i)))) {
        const start = i * CHUNK;
        const body = await range(book.id, start, Math.min(start + CHUNK, book.size) - 1);
        await cache.put(key(book.id, i), new Response(body));
        if (i === last) log({ saved_until_chunk: i, chunks: last - first + 1 });
      }
      have++;
      $("saved").textContent =
        `Saved ahead: about ${Math.round((have * CHUNK) / perSecond / 60)} minutes`;
    }
  } catch (e) {
    log({ save_failed: String(e) });
  } finally {
    saving = false;
  }
}

navigator.serviceWorker.addEventListener("message", async ({ data, ports }) => {
  if (window.asleep) return; // Set by check.js: a page that never answers.
  try {
    const body = await range(data.book, data.start, data.end);
    ports[0].postMessage(body, [body]);
  } catch (e) {
    ports[0].postMessage(String(e));
  }
});

// The page may be paused while audio plays, so compare the clock with the
// book's position whenever the page runs again.
let mark;
const place = () => (mark = { wall: Date.now(), book: audio.currentTime });
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    place();
    log({ hidden: true, at: audio.currentTime, playing: !audio.paused });
    return;
  }
  if (!mark) return;
  const away = (Date.now() - mark.wall) / 1000;
  const played = (audio.currentTime - mark.book) / audio.playbackRate;
  const lost = Math.max(0, away - played);
  $("result").textContent =
    `Away ${Math.round(away)} s, played ${Math.round(played)} s, lost ${Math.round(lost)} s.`;
  log({ back: true, away, played, lost, playing: !audio.paused });
});

let ticks = 0;
setInterval(() => {
  if (++ticks % 6 === 0 && !audio.paused)
    log({ page_awake: true, hidden: document.hidden, at: audio.currentTime });
  void saveAhead();
}, 10_000);

for (const name of ["playing", "pause", "waiting", "stalled", "error", "ended", "seeked"]) {
  audio.addEventListener(name, () =>
    log({ audio: name, at: audio.currentTime, code: audio.error?.code }),
  );
}

$("start").onclick = async () => {
  mode = $("mode").value;
  restarts = 0;
  book = config.books.find((b) => b.id === $("book").value);
  const flags = $("long").checked ? "?long" : "";
  audio.src = mode === "plain" ? `plain/${book.id}` : `${mode}/${book.id}/${book.size}${flags}`;
  log({
    start: mode,
    book: book.id,
    relay: $("relay").checked,
    long: $("long").checked,
    agent: navigator.userAgent,
  });
  if ("mediaSession" in navigator) {
    navigator.mediaSession.metadata = new MediaMetadata({
      title: "Locked phone test",
      artist: mode,
    });
  }
  // Called inside the tap, before anything is awaited, so phones allow it.
  audio.play().catch((e) => log({ play_failed: String(e) }));
  audio.addEventListener("loadedmetadata", () => void saveAhead(), { once: true });
};
$("relay").onchange = () => {
  pc?.close();
  $("state").textContent = "Connecting…";
  void reconnect();
};
$("jump").onclick = () => (audio.currentTime += 600);
$("clear").onclick = async () => {
  await caches.delete("audio");
  $("saved").textContent = "Nothing saved";
};

config = await (await fetch("config")).json();
for (const b of config.books) {
  $("book").add(new Option(`${b.id} (${Math.round(b.size / 1e6)} MB)`, b.id));
}
await navigator.serviceWorker.register("sw.js");
await navigator.serviceWorker.ready;
if (!navigator.serviceWorker.controller) location.reload();
await navigator.storage?.persist?.();
await connect().catch((e) => {
  $("state").textContent = `Could not connect: ${e.message}`;
  log({ connect_failed: String(e) });
});
