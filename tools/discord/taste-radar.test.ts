import assert from "node:assert/strict";
import { afterEach, describe, it, vi } from "vitest";
import { editAnswer, withCovers } from "./discord.ts";
import { pricingMessage } from "./render-offers.ts";
import { radarImage } from "./taste-radar.ts";
import { readable, wireMessage } from "./discovery-layout.ts";

/** Synthetic data known only to the reader who invoked Check pricing. */
const radar = [
  { name: "Dystopian fiction", share: 1000, bookShare: 920 },
  { name: "Space opera", share: 615, bookShare: 995 },
  { name: "Political intrigue", share: 840, bookShare: 690 },
  { name: "Fantasy", share: 900, bookShare: 460 },
  { name: "Adventure", share: 595, bookShare: 820 },
  { name: "Mystery", share: 735, bookShare: 310 },
];

describe("private taste chart", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("encodes a bounded PNG for one or two interests as well as full radars", async () => {
    const figures = new Set<number>();
    for (const n of [1, 2, 3, 4, 5, 6]) {
      const axes = radar.slice(0, n);
      if (n === 5) axes[0] = { name: "文化", share: 0, bookShare: 0 };
      if (n === 4)
        axes[1] = {
          name: "A very long but still legitimate interest label",
          share: 1000,
          bookShare: 0,
        };
      const file = await radarImage(axes);
      assert.equal(file.type, "image/png");
      assert.ok(file.size < 150000);
      const data = await file.arrayBuffer();
      assert.deepEqual([...new Uint8Array(data, 0, 8)], [137, 80, 78, 71, 13, 10, 26, 10]);
      const view = new DataView(data);
      assert.equal(view.getUint32(16), 720);
      assert.equal(view.getUint32(20), 356);
      const rows = new Blob([data.slice(41, 41 + view.getUint32(33))])
        .stream()
        .pipeThrough(new DecompressionStream("deflate"));
      const pixels = new Uint8Array(await new Response(rows).arrayBuffer());
      assert.equal(pixels.length, (720 * 3 + 1) * 356);
      assert.ok(pixels.includes(255));
      figures.add(file.size);
    }
    assert.ok(figures.size > 3);
    await assert.rejects(radarImage([]));
  });

  it("keeps private data inside one upload, with a score and links if Discord refuses files", async () => {
    const info = {
      library: "Mine",
      suits: { percent: 87, held: true, libraryUrl: "https://reader.example.org/books/foo", radar },
    };
    const message = pricingMessage("North", undefined, info);
    assert.doesNotMatch(JSON.stringify(message), /Mystery|taste.png/);
    const forms: FormData[] = [];
    const sent: string[] = [];
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      assert.ok(url.startsWith("https://discord.com/api/"));
      if (init.body instanceof FormData) {
        forms.push(init.body);
        return new Response(null, { status: 403 });
      }
      sent.push(String(init.body));
      return new Response(null, { status: 204 });
    });
    assert.equal(await editAnswer("app", "private", message), "ok");
    assert.equal(forms.length, 1);
    const raw = String(forms[0]!.get("payload_json"));
    assert.match(raw, /87%.*attachment:\/\/taste\.png.*Space opera.*Mystery/);
    assert.doesNotMatch(raw, /bookShare|radarLimit|\.jpg/);
    assert.ok(forms[0]!.get("files[0]") instanceof Blob);
    assert.equal(sent.length, 1);
    assert.match(sent[0]!, /87%.*Open in my library/);
    assert.doesNotMatch(sent[0]!, /attachment|Mystery|\.png/);
  });

  it("avoids uploads on an old library with only a percentage", async () => {
    const plain = pricingMessage("North", undefined, {
      library: "Mine",
      suits: { held: false, percent: 72 },
    });
    const prepared = await withCovers(plain);
    assert.equal(prepared.body, plain);
    assert.match(readable(prepared.fallback).content, /72%/);
    assert.doesNotMatch(JSON.stringify(wireMessage(plain)), /taste.png/);
  });
});
