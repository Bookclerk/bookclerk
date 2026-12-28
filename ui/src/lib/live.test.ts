import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  BACKOFF_MAX_MS,
  BACKOFF_MIN_MS,
  CLOSE_UNAUTHORIZED,
  LIVE_SUBPROTOCOL,
  LiveClient,
  backoffDelay,
  liveUrl,
  paced,
  parseLiveMarks,
  REFRESH_LOST_MS,
  REST_MAX_MS,
  watchLive,
  type LiveSocket,
} from "./live";

/** A socket the test drives by hand. */
class FakeSocket implements LiveSocket {
  onmessage: LiveSocket["onmessage"] = null;
  onclose: LiveSocket["onclose"] = null;
  onerror: LiveSocket["onerror"] = null;
  closedWith: number | undefined;
  readonly url: string;
  readonly protocol: string;

  constructor(url: string, protocol: string) {
    this.url = url;
    this.protocol = protocol;
  }

  close(code?: number) {
    this.closedWith = code ?? 1000;
  }

  send(frame: unknown) {
    this.onmessage?.({ data: typeof frame === "string" ? frame : JSON.stringify(frame) });
  }

  hello(topics: string[]) {
    this.send({ v: 1, type: "hello", topics });
  }

  changed(topics: string[]) {
    this.send({ v: 1, type: "changed", topics });
  }

  drop(code = 1006) {
    this.onclose?.({ code });
  }
}

function harness(protocol = "http:") {
  const sockets: FakeSocket[] = [];
  const client = new LiveClient({
    location: { protocol, host: "127.0.0.1:8787" },
    connect: (url, sub) => {
      const socket = new FakeSocket(url, sub);
      sockets.push(socket);
      return socket;
    },
    random: () => 0,
  });
  return { client, sockets, last: () => sockets[sockets.length - 1] };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("liveUrl", () => {
  it("follows the page scheme on the page host", () => {
    expect(liveUrl({ protocol: "http:", host: "127.0.0.1:8787" })).toBe(
      "ws://127.0.0.1:8787/api/live",
    );
    expect(liveUrl({ protocol: "https:", host: "books.example" })).toBe(
      "wss://books.example/api/live",
    );
  });

  it("asks for the live subprotocol", () => {
    const { client, last } = harness("https:");
    client.subscribe(["jobs"], () => {});
    expect(last().url).toBe("wss://127.0.0.1:8787/api/live");
    expect(last().protocol).toBe(LIVE_SUBPROTOCOL);
  });
});

describe("backoffDelay", () => {
  it("doubles up to the ceiling, jittered within its upper half", () => {
    expect(backoffDelay(0, 0)).toBe(BACKOFF_MIN_MS / 2);
    expect(backoffDelay(0, 0.999)).toBeLessThanOrEqual(BACKOFF_MIN_MS);
    expect(backoffDelay(1, 0)).toBe(BACKOFF_MIN_MS);
    expect(backoffDelay(3, 0)).toBe(4 * BACKOFF_MIN_MS);
    expect(backoffDelay(20, 0)).toBe(BACKOFF_MAX_MS / 2);
    expect(backoffDelay(20, 0.999)).toBeLessThanOrEqual(BACKOFF_MAX_MS);
  });
});

describe("LiveClient", () => {
  it("dispatches each subscriber only its own topics", () => {
    const { client, sockets, last } = harness();
    const jobs = vi.fn();
    const nodes = vi.fn();
    client.subscribe(["jobs", "deliveries"], jobs);
    client.subscribe(["nodes"], nodes);
    expect(sockets).toHaveLength(1);
    last().hello(["jobs", "deliveries", "nodes"]);
    expect(client.state).toBe("open");
    // The first hello refreshes too: a write between a panel's own read
    // and the daemon's baseline is never announced otherwise.
    expect(jobs).toHaveBeenCalledWith(["jobs", "deliveries"]);
    expect(nodes).toHaveBeenCalledWith(["nodes"]);

    last().changed(["jobs", "consents"]);
    expect(jobs).toHaveBeenLastCalledWith(["jobs"]);
    expect(nodes).toHaveBeenCalledTimes(1);
    last().changed(["nodes"]);
    expect(nodes).toHaveBeenCalledTimes(2);
    expect(jobs).toHaveBeenCalledTimes(2);

    // Junk frames are ignored.
    last().send("not json");
    last().send({ v: 2, type: "changed", topics: ["jobs"] });
    last().send({ v: 1, type: "rows", topics: ["jobs"] });
    expect(jobs).toHaveBeenCalledTimes(2);
  });

  it("refreshes only what changed since the marks the page started from", () => {
    const { client, last } = harness();
    client.knownBefore(parseLiveMarks("jobs=4.a, nodes=2.a,library=,bad"));
    const heard = vi.fn();
    client.subscribe(["jobs", "nodes", "library"], heard);
    // Too late: this panel may have read before these.
    client.knownBefore(parseLiveMarks("jobs=4.a,nodes=3.a,library=7.a"));
    const hello = {
      v: 1,
      type: "hello",
      topics: ["jobs", "nodes", "library"],
      marks: { jobs: "4.a", nodes: "3.a", library: "7.a" },
    };
    last().send(hello);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(heard).toHaveBeenLastCalledWith(["nodes", "library"]);

    // A later hello follows a gap nobody watched: everything is read again.
    last().send(hello);
    expect(heard).toHaveBeenLastCalledWith(["jobs", "nodes", "library"]);
  });

  it("stays quiet at the first hello when nothing changed", () => {
    const { client, last } = harness();
    client.knownBefore(parseLiveMarks("jobs=4.a"));
    const heard = vi.fn();
    client.subscribe(["jobs"], heard);
    last().send({ v: 1, type: "hello", topics: ["jobs"], marks: { jobs: "4.a" } });
    expect(client.state).toBe("open");
    expect(heard).not.toHaveBeenCalled();
    last().changed(["jobs"]);
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("reads again what the first hello spared when a panel's read failed", () => {
    const { client, last } = harness();
    client.knownBefore(parseLiveMarks("jobs=4.a,nodes=2.a"));
    const heard = vi.fn();
    client.subscribe(["jobs", "nodes"], heard);
    const marks = { jobs: "4.a", nodes: "3.a" };
    last().send({ v: 1, type: "hello", topics: ["jobs", "nodes"], marks });
    expect(heard).toHaveBeenLastCalledWith(["nodes"]);

    client.readFailed();
    expect(heard).toHaveBeenCalledTimes(2);
    expect(heard).toHaveBeenLastCalledWith(["jobs"]);
    // The read again may fail too: that asks for nothing more.
    client.readFailed();
    expect(heard).toHaveBeenCalledTimes(2);
  });

  it("spares nothing at the first hello after a panel's read failed", () => {
    const { client, last } = harness();
    client.knownBefore(parseLiveMarks("jobs=4.a"));
    const heard = vi.fn();
    client.subscribe(["jobs"], heard);
    client.readFailed();
    expect(heard).not.toHaveBeenCalled();
    last().send({ v: 1, type: "hello", topics: ["jobs"], marks: { jobs: "4.a" } });
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("reads no marks from an answer without them", () => {
    expect(parseLiveMarks(null).size).toBe(0);
  });

  it("reconnects with backoff and replays the hello topics after a drop", () => {
    const { client, sockets, last } = harness();
    const onChange = vi.fn();
    client.subscribe(["jobs"], onChange);
    last().hello(["jobs"]);
    last().drop();
    expect(client.state).toBe("closed");

    vi.advanceTimersByTime(backoffDelay(0, 0) - 1);
    expect(sockets).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(2);
    // Refused again: the next wait doubles.
    last().drop();
    vi.advanceTimersByTime(backoffDelay(1, 0) - 1);
    expect(sockets).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(3);

    // Whatever changed while down was never announced: refresh once.
    last().hello(["jobs"]);
    expect(onChange).toHaveBeenCalledWith(["jobs"]);
    // A good connection resets the backoff.
    last().drop();
    vi.advanceTimersByTime(backoffDelay(0, 0));
    expect(sockets).toHaveLength(4);
  });

  it("waits the longest delay after a sign-out close", () => {
    const { client, sockets, last } = harness();
    client.subscribe(["nodes"], () => {});
    last().hello(["nodes"]);
    last().drop(CLOSE_UNAUTHORIZED);
    vi.advanceTimersByTime(BACKOFF_MAX_MS - 1);
    expect(sockets).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(2);
  });

  it("closes when the last subscriber leaves and stops retrying", () => {
    const { client, sockets, last } = harness();
    const first = client.subscribe(["jobs"], () => {});
    const second = client.subscribe(["nodes"], () => {});
    last().hello(["jobs", "nodes"]);
    first();
    expect(last().closedWith).toBeUndefined();
    second();
    expect(last().closedWith).toBe(1000);
    expect(client.state).toBe("idle");
    vi.advanceTimersByTime(BACKOFF_MAX_MS * 2);
    expect(sockets).toHaveLength(1);
  });
});

describe("watchLive", () => {
  it("polls while the socket is down and refreshes on its topics while up", () => {
    const { client, last } = harness();
    const refresh = vi.fn();
    const stop = watchLive(client, ["nodes"], refresh, { pollMs: 15_000 });

    // Connecting: the fallback timer runs.
    vi.advanceTimersByTime(15_000);
    expect(refresh).toHaveBeenCalledTimes(1);

    // Open: one refresh for the hello, then no timer, only topic changes.
    last().hello(["nodes"]);
    expect(refresh).toHaveBeenCalledTimes(2);
    vi.advanceTimersByTime(60_000);
    expect(refresh).toHaveBeenCalledTimes(2);
    last().changed(["jobs"]);
    expect(refresh).toHaveBeenCalledTimes(2);
    last().changed(["nodes"]);
    expect(refresh).toHaveBeenCalledTimes(3);

    // Down again: polling resumes.
    last().drop();
    vi.advanceTimersByTime(15_000);
    expect(refresh).toHaveBeenCalledTimes(4);

    stop();
    vi.advanceTimersByTime(120_000);
    expect(refresh).toHaveBeenCalledTimes(4);
  });

  it("keeps a slow poll while open when asked", () => {
    const { client, last } = harness();
    const refresh = vi.fn();
    watchLive(client, ["users"], refresh, { pollMs: 5_000, openPollMs: 30_000 });
    last().hello(["users"]);
    expect(refresh).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(29_999);
    expect(refresh).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1);
    expect(refresh).toHaveBeenCalledTimes(2);
  });

  it("never polls with a zero interval, and refreshes on change and reconnect", () => {
    const { client, last } = harness();
    const refresh = vi.fn();
    watchLive(client, ["library"], refresh, { pollMs: 0 });
    vi.advanceTimersByTime(120_000);
    expect(refresh).not.toHaveBeenCalled();
    last().hello(["library", "nodes"]);
    expect(refresh).toHaveBeenCalledTimes(1);
    last().changed(["library"]);
    expect(refresh).toHaveBeenCalledTimes(2);
    last().drop();
    vi.advanceTimersByTime(120_000);
    expect(refresh).toHaveBeenCalledTimes(2);
    last().hello(["library", "nodes"]);
    expect(refresh).toHaveBeenCalledTimes(3);
  });

  it("refreshes the libraries panel on library link changes", () => {
    const { client, last } = harness();
    const refresh = vi.fn();
    watchLive(client, ["consents", "libraries"], refresh, { pollMs: 15_000 });
    last().hello(["consents", "libraries"]);
    last().changed(["libraries"]);
    expect(refresh).toHaveBeenCalledTimes(2);
  });
});

describe("paced", () => {
  /**
   * A refresh that takes a set time.
   *
   * @param ms - How long each takes.
   * @returns The refresh, counting its calls.
   */
  function takes(ms: number) {
    return vi.fn(() => new Promise<void>((resolve) => setTimeout(resolve, ms)));
  }

  it("rests after a slow refresh and then reads once for all that changed", async () => {
    const refresh = takes(1_000);
    const { ask } = paced(refresh);
    ask();
    ask();
    ask();
    expect(refresh).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(4_999);
    expect(refresh).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(refresh).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(refresh).toHaveBeenCalledTimes(2);
    ask();
    expect(refresh).toHaveBeenCalledTimes(3);
  });

  it("asks a fast server again almost at once", async () => {
    const refresh = takes(10);
    const { ask } = paced(refresh);
    ask();
    ask();
    await vi.advanceTimersByTimeAsync(50);
    expect(refresh).toHaveBeenCalledTimes(2);
  });

  it("never rests longer than the limit", async () => {
    const refresh = takes(20_000);
    const { ask } = paced(refresh);
    ask();
    ask();
    await vi.advanceTimersByTimeAsync(20_000 + REST_MAX_MS);
    expect(refresh).toHaveBeenCalledTimes(2);
  });

  it("goes on after a refresh that failed or never answered", async () => {
    const answers = [Promise.reject(new Error("offline")), new Promise<void>(() => {})];
    const refresh = vi.fn(() => answers.shift());
    const { ask } = paced(refresh);
    ask();
    ask();
    await vi.advanceTimersByTimeAsync(0);
    expect(refresh).toHaveBeenCalledTimes(2);
    ask();
    await vi.advanceTimersByTimeAsync(REFRESH_LOST_MS + REST_MAX_MS);
    expect(refresh).toHaveBeenCalledTimes(3);
  });

  it("keeps a waiting refresh when the watch is replaced", async () => {
    const { client, last } = harness();
    // Another panel keeps the shared socket open, so no new hello comes.
    client.subscribe(["notifications"], () => {});
    const refresh = takes(1_000);
    const { ask } = paced(refresh);
    const stop = watchLive(client, ["accounts"], ask, { pollMs: 0, openPollMs: 5_000 });
    last().hello(["accounts"]);
    last().changed(["accounts"]);
    expect(refresh).toHaveBeenCalledTimes(1);
    stop();
    watchLive(client, ["accounts"], ask, { pollMs: 0 });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(refresh).toHaveBeenCalledTimes(2);
  });

  it("drops a waiting refresh when stopped", async () => {
    const refresh = takes(1_000);
    const { ask, stop } = paced(refresh);
    ask();
    ask();
    stop();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(refresh).toHaveBeenCalledTimes(1);
  });
});
