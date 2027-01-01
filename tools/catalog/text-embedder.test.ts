// The embedding Container's object, run on a fake one: the Container's own
// machinery is not available in the test runtime (wikidata-import.test.ts).

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { seed } from "./test-support/fuzz.ts";
import { TextEmbedder, textEmbedder } from "./text-embedder.ts";

/**
 * The service over a fake Container.
 *
 * @param answer - What the Container answers.
 * @returns The service, and the requests it sent.
 */
function service(answer: () => Response): {
  embed: TextEmbedder["embed"];
  sent: [string, unknown][];
} {
  const sent: [string, unknown][] = [];
  const self = Object.assign(Object.create(TextEmbedder.prototype) as object, {
    containerFetch: async (url: string, init: RequestInit, port: number) => {
      sent.push([`${init.method} ${url} ${port}`, JSON.parse(init.body as string)]);
      return answer();
    },
  }) as unknown as TextEmbedder;
  const names = new Map([["embedder", self]]);
  const namespace = { getByName: (name: string) => names.get(name) };
  const made = textEmbedder(namespace as unknown as DurableObjectNamespace<TextEmbedder>);
  assert.ok(made !== undefined);
  return { embed: (texts) => made.embed(texts), sent };
}

describe("the embedding Container's object", () => {
  it("sends the texts and reads their vectors", async () => {
    const [head = "", body = ""] = seed("embed_answer", "two.txt").split("\n");
    const [model = "", revision = ""] = head.split(" ");
    const bytes = Uint8Array.from(atob(body), (c) => c.charCodeAt(0));
    const { embed, sent } = service(
      () => new Response(bytes, { headers: { "x-model": model, "x-revision": revision } }),
    );
    const answer = await embed(["one", "two"]);
    assert.ok(answer.ok);
    assert.equal(answer.model, "bookclerk-a8m-1");
    assert.deepEqual(
      answer.vectors.map((vector) => [vector.length, vector[0]]),
      [
        [16, 0],
        [16, -3 / 32],
      ],
    );
    assert.deepEqual(sent, [["POST http://embedder/embed 8080", { texts: ["one", "two"] }]]);
  });

  it("says why there are no vectors", async () => {
    const busy = service(() => new Response("no instance\n", { status: 503 }));
    assert.deepEqual(await busy.embed(["one"]), {
      ok: false,
      reason: "the Container answered HTTP 503",
    });
    const other = service(() => new Response("a page"));
    assert.equal((await other.embed(["one"])).ok, false);
  });

  it("is no service where it is not deployed", () => {
    assert.equal(textEmbedder(undefined), undefined);
  });
});
