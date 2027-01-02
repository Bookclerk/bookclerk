// The remote preview takes fixed scenarios only. These tests replay the
// same handler locally, substituting both external services.
import assert from "node:assert/strict";
import { describe, it, vi } from "vitest";
import type { CatalogBooks } from "./catalog.ts";
import { CASES, PODCAST_CASES, type Observation, type ReplayCase } from "./preview-cases.ts";
import {
  announceNomination,
  answeredMessage,
  editAnswer,
  postMessage,
  privateFollowup,
  readTally,
  stillIn,
} from "./preview-discord.ts";
import preview, { replayCase } from "./preview.ts";
import { message } from "./render.ts";
import { publicBook } from "./render-public.ts";
import { replaySearch } from "./scripts/preview-replay.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { describeTheme } from "../catalog/recommendation.ts";
import * as worker from "./worker.ts";
import * as layout from "./discovery-layout.ts";

vi.mock("./discord.ts", () => import("./preview-discord.ts"));
vi.mock("./apple-episodes.ts", () => import("./preview-discord.ts"));

/** Only synthetic credentials and records are used by this test. */
const KEY = "a".repeat(64);
/** Masked reply from the test catalog. */
const BOOK = {
  id: "W" + "1".repeat(26),
  title: "The Hobbit Dune Harry Potter Project Hail Mary",
  authors: ["Jane Austen"],
  description: "An unexpected journey takes four companions across the mountains.",
  score: 1,
};
const TWIT_COVER =
  "https://elroy.twit.tv/sites/default/files/styles/twit_album_art_2048x2048/public/images/shows/security_now/album_art/audio/sn2022_albumart_standard_2400.jpg";
/** A catalog that can satisfy the known positive checks. */
const SERVICE: CatalogBooks = {
  searchPodcasts: async (_text, kind) => ({
    ok: true,
    value: {
      meaning: true,
      ...(kind === "show"
        ? { podcasts: [{ show: 555339, title: "Science Friday" }] }
        : {
            episodes: [
              {
                show: 197123,
                id: "6fefe6c6582bdb7d",
                title: "Making Radiolab",
                podcast: "Radiolab",
              },
            ],
          }),
    },
  }),
  podcast: async (show, id) => ({
    ok: true,
    value:
      show === 738797
        ? {
            show,
            title: "Security Now (Audio)",
            cover: TWIT_COVER,
            episodes: [{ id: "6fefe6c6582bdb7d", title: "Latest feed episode" }],
          }
        : id
          ? { show, title: "Radiolab", selected: { id, title: "Making Radiolab" } }
          : {
              show,
              title: "Science Friday",
              total: 942,
              apple: 73329284,
              episodes: Array.from({ length: 10 }, (_, i) => ({
                id: String(i).padStart(16, "0"),
                title: "Episode " + String(i),
              })),
            },
  }),
  find: async (query) => ({
    ok: true,
    value: [query === "B009GG3Q82" ? { ...BOOK, title: "The Fourth House" } : BOOK],
  }),
  suggest: async () => ({ ok: true, value: [BOOK] }),
  search: async (text) => ({
    ok: true,
    value: {
      books: [
        text === "author:herbert"
          ? { ...BOOK, authors: ["Frank Herbert"] }
          : text === "author:herbert -author:frank"
            ? { ...BOOK, authors: ["Herbert Strang"] }
            : BOOK,
      ],
      meaning: true,
    },
  }),
  books: async () => ({ ok: true, value: [BOOK] }),
};

/** An uncredited first hit and more candidates than the enrichment budget. */
const IDEAS = Array.from({ length: 10 }, (_, i) => ({
  id: "W" + String(i).padStart(26, "0"),
  title: i === 1 ? "The Hitchhiker's Guide to the Galaxy" : "Ship " + String(i),
  authors: i === 0 ? [] : ["A. Writer"],
  score: 0.8,
  genres: ["Comic science fiction"],
  description: "A pilot with no fuel and a very small ship meets an alien.",
  coverId: i + 42,
  editions: [{ format: "print" }],
}));

/** Recognition and genre evidence on a synthetic set, with no titles in the ranker. */
const CLASSICS = IDEAS.map((row, i) => ({
  ...row,
  title: ["", "Solaris", "Neuromancer", "Fahrenheit 451"][i] || "World " + String(i),
  genres: ["Science fiction"],
  description: "A cult classic about the future of a distant planet. ".repeat(3),
}));

/** Full cards with an identifiable setting and author credit. */
const SPACE = IDEAS.map((row, i) => ({
  ...row,
  title: "Flight " + String(i),
  genres: ["Space Opera", "Science Fiction"],
  description: "On Mars a stranded pilot confronts an interstellar empire and a mutinous crew.",
}));

/** Only the second public search has the continuations. */
function related(fullSeries = false): CatalogBooks {
  const works = [
    "Red Rising",
    "Golden Son",
    "Morning Star",
    "Iron Gold",
    "Dark Age",
    ...(fullSeries ? ["Light Bringer"] : []),
  ].map((title, i) => ({
    ...IDEAS[i]!,
    title,
    authors: ["Pierce Brown"],
    score: 1,
    series: [{ name: "Red Rising", place: String(i + 1) }],
  }));
  return {
    ...SERVICE,
    find: async (id) => ({
      ok: true,
      value:
        id === works[0]!.id
          ? [
              {
                ...works[0],
                series: [],
                genres: ["series:Red Rising Trilogy", "series:Red Rising Saga"],
              },
            ]
          : id === works[1]!.id
            ? [{ ...works[1], series: [], genres: ["series:Red Rising Saga"] }]
            : [],
    }),
    search: async (text) => ({
      ok: true,
      value: {
        meaning: true,
        books:
          text === "Red Rising"
            ? [works[0], { ...IDEAS[7], title: "Red Star", authors: ["Other Author"] }]
            : text === "Golden Son"
              ? works.slice(1, 3)
              : text === 'series:"red rising"'
                ? works
                : text === "red rising"
                  ? works.slice(0, 1)
                  : works.slice(1),
      },
    }),
    books: async (ids) => ({ ok: true, value: works.filter((b) => ids.includes(b.id)) }),
  };
}

/** Synthetic semantic results and the requested subset of metadata. */
function themes(rows = IDEAS, meaning = true): CatalogBooks {
  return {
    ...SERVICE,
    search: async () => ({ ok: true, value: { meaning, books: rows } }),
    books: async (ids) => ({ ok: true, value: rows.filter((b) => ids.includes(b.id)) }),
  };
}

/**
 * Runs a signed fixture with no network access.
 *
 * @param name - Case.
 * @param service - Controlled catalog.
 * @returns The preview's raw response.
 */
function request(name: ReplayCase, service = SERVICE): Promise<Response> {
  return preview.fetch(
    new Request("https://replay.invalid/replay/" + name, {
      method: "POST",
      headers: { "x-stage-key": KEY },
    }),
    { STAGE_KEY: KEY, STAGE_UNTIL: String(Date.now() + 60_000), CATALOG: service },
  );
}

/**
 * Runs an isolated interaction.
 *
 * @param name - Case.
 * @param service - Controlled catalog.
 * @returns Its numeric observations.
 */
async function probe(name: ReplayCase, service = SERVICE): Promise<Observation> {
  const response = await request(name, service);
  assert.equal(response.status, 200);
  assert.match(response.headers.get("cache-control") ?? "", /no-store/);
  const body = new TextDecoder().decode(await response.arrayBuffer());
  assert.doesNotMatch(
    body,
    /Dune|Hitchhiker|snarky|funny|Pierce Brown|Red Rising|Private|closed shelf|interaction|[A-Za-z0-9]{26}/i,
  );
  const [ack, result] = body.trim().split("\n");
  assert.ok(ack && result, name);
  const value = JSON.parse(result) as Observation;
  assert.deepEqual(JSON.parse(ack), { ackMs: value.ackMs });
  return value;
}

describe("ephemeral Discord preview", () => {
  it("allows only the strongest public series work ID and its verified list in the signed probe", async () => {
    const service = related();
    const find = vi.fn(service.find);
    const books = vi.fn(service.books);
    const result = await probe("series-book", { ...service, find, books });
    assert.deepEqual(
      [result.ok, result.calls, result.steps?.length, result.blocked],
      [true, 4, 4, false],
    );
    assert.equal(find.mock.calls.length, 1);
    const probeArgs: readonly unknown[] = find.mock.calls[0]!;
    assert.deepEqual(probeArgs.slice(0, 2), [IDEAS[1]!.id, "series"]);
    assert.ok(typeof probeArgs[2] === "number" && probeArgs[2] > 0 && probeArgs[2] <= 4000);
    assert.deepEqual(books.mock.calls, [
      [[1, 0, 2, 3, 4].map((index) => IDEAS[index]!.id), true, "series", 10_000],
    ]);
    const failed = await probe("series-book", {
      ...service,
      find: async () => ({ ok: true, value: [{ id: IDEAS[0]!.id, genres: ["series:Other"] }] }),
    });
    assert.deepEqual([failed.ok, failed.blocked], [false, true]);
  });

  it("requires all six distinct Red Rising books from the series name, even with a single matching title", async () => {
    const service = related(true);
    const find = vi.fn(service.find);
    const search = vi.fn(service.search);
    const result = await probe("series-name", { ...service, find, search });
    assert.deepEqual([result.ok, result.calls, result.blocked], [true, 4, false]);
    assert.equal(find.mock.calls.length, 1);
    const probeArgs: readonly unknown[] = find.mock.calls[0]!;
    assert.deepEqual(probeArgs.slice(0, 2), [IDEAS[0]!.id, "series"]);
    assert.ok(typeof probeArgs[2] === "number" && probeArgs[2] > 0 && probeArgs[2] <= 4000);
    assert.deepEqual(search.mock.calls, [
      ["Red Rising", 10],
      ['series:"red rising"', 25, { siblings: true }],
    ]);
    const incomplete = await probe("series-name", related());
    assert.equal(incomplete.ok, false);
  });

  it("rejects a sixth volume that would open the first book even with correct display labels", async () => {
    const render = layout.wireMessage;
    let changed = false;
    const wire = vi.spyOn(layout, "wireMessage").mockImplementation((message, uploaded) => {
      const result = render(message, uploaded);
      const last = result.components.at(-1);
      const menu = last?.type === 1 ? last.components[0] : undefined;
      if (menu?.type === 3 && menu.options.length === 6) {
        Object.assign(menu.options[5]!, { value: menu.options[0]!.value });
        changed = true;
      }
      return result;
    });
    try {
      const result = await probe("series-name", related(true));
      assert.ok(changed);
      assert.deepEqual([result.ok, result.calls, result.blocked], [false, 4, false]);
    } finally {
      wire.mockRestore();
    }
  });

  it("summarizes every case through loopback and counts errors without printing raw responses", async () => {
    const logs: string[] = [];
    const log = (line: string) => void logs.push(line);
    const send =
      (bad: boolean): typeof fetch =>
      async (input, init) => {
        if (
          typeof input !== "string" ||
          !input.startsWith("http://127.0.0.1:8787/replay/") ||
          init?.redirect !== "error"
        )
          throw new Error("unexpected target");
        if (new Headers(init.headers).get("x-stage-key") !== KEY)
          return new Response(null, { status: 404 });
        if (bad && input.endsWith("/title")) return new Response("private body");
        if (bad && input.endsWith("/theme")) return new Response("private body".repeat(100));
        const value = {
          ok: true,
          miss: input.endsWith("/asin"),
          unloaded: "none",
          blocked: false,
          meaning: false,
          calls: 1,
          steps: [25],
          details: bad ? "private body" : 8,
          covers: bad ? -1 : 7,
          complete: bad ? 6 : 5,
          relevant: bad ? "private body" : 4,
          catalogMs: 25,
          ackMs: 4,
          totalMs: 80,
        };
        const ack = bad && input.endsWith("/series") ? 5 : value.ackMs;
        return new Response(`{"ackMs":${ack}}\n${JSON.stringify(value)}\n`);
      };
    assert.equal(await replaySearch("", send(false), log), false);
    assert.equal(await replaySearch(KEY, send(false), log), true);
    assert.equal(logs.length, CASES.length);
    const initial: string[] = [];
    assert.equal(
      await replaySearch(KEY, send(false), (line) => void initial.push(line), false),
      true,
    );
    assert.equal(initial.length, CASES.length - PODCAST_CASES.length);
    assert.ok(initial.every((line) => !PODCAST_CASES.some((name) => line.includes(name))));
    assert.ok(logs.some((line) => line.includes('"misses":5')));
    const example = (kind: string) => logs.find((line) => line.includes(`"name":"${kind}"`))!;
    assert.match(
      example("opera"),
      /"completedMs":\[25\],"details":8,"covers":7,"complete":5,"relevant":4/,
    );
    assert.doesNotMatch(
      example("linked"),
      /"completedMs"|"details"|"covers"|"complete"|"relevant"/,
    );
    logs.length = 0;
    assert.equal(await replaySearch(KEY, send(true), log), false);
    for (const name of ["title", "theme", "series"])
      assert.ok(
        logs.some((line) => line.includes(`"name":"${name}"`) && line.includes('"failures":5')),
      );
    assert.doesNotMatch(example("opera"), /"details"|"covers"|"complete"|"relevant"/);
    assert.doesNotMatch(logs.join(""), /private body|127\.0\.0\.1|a{64}/);
  });

  it("withholds credentials while the proxy starts and stops if it accepts an unsigned ping", async () => {
    const headers: (string | null)[] = [];
    const passed = await replaySearch(
      KEY,
      async (_, init) => {
        headers.push(new Headers(init?.headers).get("x-stage-key"));
        if (headers.length === 1) throw new Error("private startup details");
        return new Response("unexpected success");
      },
      () => assert.fail("unexpected log"),
    );
    assert.equal(passed, false);
    assert.deepEqual(headers, [null, null]);
  });

  it("blocks Discord I/O and edits outside the active fixture", async () => {
    for (const action of [
      postMessage,
      announceNomination,
      privateFollowup,
      answeredMessage,
      readTally,
      stillIn,
    ])
      assert.throws(action, /Discord access disabled/);
    await assert.rejects(editAnswer("app", "expired", message("test")), /unexpected replay edit/);
  });

  it("detects misrouted requests before any private input can reach another service", async () => {
    const handler = vi.spyOn(worker, "handle");
    try {
      handler.mockImplementationOnce(async (_, env) => {
        assert.ok(env.CATALOG);
        await assert.rejects(env.CATALOG.search("closed shelf", 10), /blocked catalog call/);
        return Response.json({ type: 5, data: { flags: 64 } });
      });
      const linked = await probe("linked", {
        ...SERVICE,
        search: async () => assert.fail("private input reached the catalog"),
      });
      assert.deepEqual([linked.blocked, linked.ok], [true, false]);
      handler.mockImplementationOnce(async (_, env) => {
        await assert.rejects(
          env.LIBRARIES.getByName("unselected").ask(
            {
              application: "app",
              token: "fixture",
              user: "user",
              question: { kind: "search", query: "dune" },
            },
            Date.now() + 1000,
          ),
          /unexpected library request/,
        );
        return Response.json({ type: 5, data: { flags: 64 } });
      });
      const explicit = await probe("explicit");
      assert.deepEqual([explicit.blocked, explicit.ok], [true, false]);
    } finally {
      handler.mockRestore();
    }
  });

  it("signs book, scope and privacy options exactly as registered", async () => {
    const real = worker.handle;
    const signed: unknown[] = [];
    const handler = vi.spyOn(worker, "handle").mockImplementation(async (request, env, ctx) => {
      const body = await request.clone().json<{ data: unknown }>();
      signed.push(body.data);
      return real(request, env, ctx);
    });
    try {
      for (const [name, query, scope] of [
        ["book", "the hobbit"],
        ["title", "the hobbit"],
        ["explicit", "dune", "global"],
        ["linked", "closed shelf"],
        ["private-field", 'title:"closed shelf" -author:reader', "library"],
        ["library", "closed shelf", "library"],
      ] as const) {
        assert.ok((await probe(name)).ok, name);
        assert.deepEqual(signed.pop(), {
          name: "book",
          options: [
            { name: "query", type: 3, value: query },
            ...(scope ? [{ name: "scope", type: 3, value: scope }] : []),
            ...(name === "book" ? [] : [{ name: "private", type: 5, value: true }]),
          ],
        });
      }
    } finally {
      handler.mockRestore();
    }
  });

  it("permits only the strongest returned work even when details are optional", async () => {
    const handler = vi.spyOn(worker, "handle");
    const another = { ...BOOK, id: "W" + "2".repeat(26), title: "Closed shelf" };
    const service = {
      ...SERVICE,
      search: async () => ({ ok: true, value: { books: [BOOK, another], meaning: true } }),
      find: async () => ({ ok: true, value: [BOOK, another] }),
      books: vi.fn(async () => {
        throw new Error("lost details");
      }),
    };
    try {
      for (const ids of [[], [another.id], [BOOK.id, another.id], [BOOK.id, "closed shelf"]]) {
        handler.mockImplementationOnce(async (_, env) => {
          assert.ok(env.CATALOG);
          await env.CATALOG.search("the hobbit", 10);
          await assert.rejects(env.CATALOG.books(ids, true), /blocked catalog call/);
          return Response.json({ type: 5, data: { flags: 64 } });
        });
        const got = await probe("title", service);
        assert.deepEqual([got.blocked, got.ok], [true, false]);
      }
      assert.equal(service.books.mock.calls.length, 0);
      for (const name of ["book", "title", "isbn"] as const) {
        const got = await probe(name, service);
        assert.deepEqual([got.blocked, got.ok, got.calls], [false, true, 2]);
        assert.deepEqual(service.books.mock.calls.at(-1), [[BOOK.id], true]);
      }
      assert.equal(service.books.mock.calls.length, 3);
      handler.mockImplementationOnce(async (_, env) => {
        assert.ok(env.CATALOG);
        await env.CATALOG.search("the hobbit", 10);
        await env.CATALOG.books([BOOK.id], true);
        await assert.rejects(env.CATALOG.books([BOOK.id], true), /blocked catalog call/);
        return Response.json({ type: 5, data: { flags: 64 } });
      });
      assert.ok((await probe("title")).blocked);
    } finally {
      handler.mockRestore();
    }
  });

  it("rejects wrong visibility, another work and obsolete pricing controls in book replies", async () => {
    const reply = publicBook(
      {
        book: { work: BOOK.id, title: BOOK.title, authors: BOOK.authors.join(", ") },
        details: undefined,
      },
      true,
    );
    const action = reply.components[0]!.components[0]!;
    assert.ok(action.type === 2 && "custom_id" in action);
    const handler = vi.spyOn(worker, "handle");
    try {
      for (const [name, flags, card, ok] of [
        ["title", 64, { ...reply, components: [] }, true],
        ["title", 64, reply, false],
        ["book", 0, reply, true],
        ["title", 0, { ...reply, components: [] }, false],
        ["book", 64, reply, false],
        [
          "book",
          0,
          { ...reply, embeds: [{ ...reply.embeds![0]!, title: "The Hobbit (sequel)" }] },
          false,
        ],
        ["book", 0, { ...reply, embeds: [...reply.embeds!, ...reply.embeds!] }, false],
        [
          "book",
          0,
          { ...reply, components: [{ type: 1, components: [{ ...action, label: "Details" }] }] },
          false,
        ],
        [
          "book",
          0,
          {
            ...reply,
            components: [
              { type: 1, components: [{ ...action, custom_id: "check:W" + "2".repeat(26) }] },
            ],
          },
          false,
        ],
        ["book", 0, { ...reply, components: [...reply.components, ...reply.components] }, false],
      ] as const) {
        handler.mockImplementationOnce(async (req, env) => {
          assert.ok(env.CATALOG);
          await env.CATALOG.search("the hobbit", 10);
          await env.CATALOG.books([BOOK.id], true);
          const { token } = await req.json<{ token: string }>();
          await editAnswer("app", token, card);
          return Response.json({ type: 5, data: { flags } });
        });
        assert.equal((await probe(name)).ok, ok);
      }
    } finally {
      handler.mockRestore();
    }
  });

  it("previews the original queries with one shortlist and no network access", async () => {
    const network = vi.fn(async () => assert.fail("unexpected network request"));
    vi.stubGlobal("fetch", network);
    try {
      for (const [name, theme] of [
        ["snarky", "snarky space travel"],
        ["funny", "funny sci-fi"],
        ["cult", "cult classic sci-fi"],
        ["opera", "space opera"],
        ["martian", "martian space opera"],
      ] as const) {
        const service = themes(
          name === "cult" ? CLASSICS : name === "opera" || name === "martian" ? SPACE : IDEAS,
        );
        const search = vi.fn(service.search);
        const books = vi.fn(service.books);
        const got = await probe(name, { ...SERVICE, search, books });
        assert.deepEqual([got.ok, got.meaning, got.calls, got.blocked], [true, true, 2, false]);
        assert.deepEqual([got.steps?.length, got.details, got.covers], [2, 8, 8]);
        if (name === "opera" || name === "martian")
          assert.deepEqual([got.complete, got.relevant], [5, 5]);
        assert.deepEqual(search.mock.calls, [[theme, 25, { recommend: true }]]);
        assert.deepEqual(books.mock.calls, [
          [IDEAS.slice(1, 9).map((b) => b.id), true, "recommend", 10_000],
        ]);
      }
      assert.equal(network.mock.calls.length, 0);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("permits only the fixed author expansion and the exact derived set of related works", async () => {
    const fixture = related();
    const search = vi.fn(fixture.search);
    const books = vi.fn(fixture.books);
    assert.equal((await probe("related", { ...fixture, search, books })).ok, true);
    assert.deepEqual(search.mock.calls, [
      ["red rising", 25, { recommend: true }],
      ["novels similar to red rising by pierce brown", 25, { recommend: true }],
    ]);
    assert.deepEqual(books.mock.calls, [
      [IDEAS.slice(0, 5).map((b) => b.id), true, "recommend", 10_000],
    ]);
    const other = { ...IDEAS[0], score: 1, title: "Red Rising", authors: ["Wrong Author"] };
    const rejected = await probe("related", {
      ...fixture,
      search: async () => ({ ok: true, value: { meaning: true, books: [other] } }),
    });
    assert.ok(rejected.blocked && !rejected.ok);
  });

  it("rejects title-only recommendations and space operas without the requested setting", async () => {
    const sparse = themes(SPACE.map((row) => ({ ...row, description: "" })));
    assert.equal((await probe("opera", sparse)).ok, false);
    const broad = themes(
      SPACE.map((row) => ({ ...row, description: row.description.replace("Mars", "Venus") })),
    );
    const wrongSetting = await probe("martian", broad);
    assert.deepEqual(
      [wrongSetting.ok, wrongSetting.complete, wrongSetting.relevant],
      [false, 5, 0],
    );
  });

  it("blocks missing recommendation intent, a different query and enrichment outside the shortlist", async () => {
    const handler = vi.spyOn(worker, "handle");
    const service = { ...SERVICE, search: vi.fn(themes().search), books: vi.fn(themes().books) };
    try {
      for (const text of ["snarky space travel", describeTheme("funny sci-fi")!.query]) {
        handler.mockImplementationOnce(async (_, env) => {
          assert.ok(env.CATALOG);
          await assert.rejects(env.CATALOG.search(text, 25), /blocked catalog call/);
          return Response.json({ type: 5, data: { flags: 64 } });
        });
        assert.ok((await probe("snarky", service)).blocked);
      }
      assert.equal(service.search.mock.calls.length, 0);
      handler.mockImplementationOnce(async (_, env) => {
        assert.ok(env.CATALOG);
        await env.CATALOG.search("snarky space travel", 25, { recommend: true });
        await assert.rejects(
          env.CATALOG.books(
            IDEAS.slice(0, 8).map((b) => b.id),
            true,
          ),
          /blocked catalog call/,
        );
        return Response.json({ type: 5, data: { flags: 64 } });
      });
      assert.ok((await probe("snarky", service)).blocked);
      assert.equal(service.books.mock.calls.length, 0);
    } finally {
      handler.mockRestore();
    }
  });

  it("requires a semantic match, relevant suggestions and a cover, format and description on screen", async () => {
    for (const service of [
      themes(IDEAS, false),
      themes(IDEAS.slice(0, 4)),
      themes(IDEAS.map((b, i) => ({ ...b, title: "Ship " + String(i) }))),
      themes(IDEAS.map((b, i) => (i === 2 ? { ...b, title: "Mindless Office Bollocks" } : b))),
      themes(IDEAS.map((b, i) => (i === 2 ? { ...b, title: "My Notebook" } : b))),
      themes(IDEAS.map((b) => ({ ...b, coverId: 0 }))),
      themes(IDEAS.map((b) => ({ ...b, editions: [] }))),
      themes(IDEAS.map((b) => ({ ...b, description: "" }))),
    ]) {
      const got = await probe("funny", service);
      assert.deepEqual([got.ok, got.calls, got.blocked], [false, 2, false]);
    }
  });

  it("rejects wrong acknowledgements and disclosure of private replies or failures", async () => {
    const handler = vi.spyOn(worker, "handle");
    try {
      for (const name of ["autocomplete", "title"] as const) {
        handler.mockResolvedValueOnce(Response.json({ type: 4 }));
        assert.equal((await probe(name)).ok, false);
      }
      handler.mockRejectedValueOnce(new Error("private failure details"));
      const failed = await request("title");
      assert.equal(new TextDecoder().decode(await failed.arrayBuffer()), '{"failed":true}\n');
    } finally {
      handler.mockRestore();
    }
    const canary = { ...BOOK, title: "The Hobbit from Closed Shelf" };
    const leaked = await probe("title", {
      ...SERVICE,
      search: async () => ({ ok: true, value: { books: [canary], meaning: true } }),
    });
    assert.equal(leaked.ok, false);
  });

  it("checks an exact run credential and path before signing a fixture", async () => {
    const now = 1_790_000_000_000;
    const deadline = String(now + 1000);
    const corpus = seeds("replay_gate");
    for (const [, text] of corpus)
      assert.equal(
        replayCase("POST", text.trim().split(" ")[1] ?? "", KEY, KEY, deadline, now),
        "title",
      );
    for (let i = 1; i <= 4000; i++) {
      const random = rng(i);
      const change = (s: string): string =>
        mutate(random, s, ["/", "..", "?", "POST", "0", "a", " "]);
      const [verb = "", path = ""] = choose(random, corpus)[1].trim().split(" ");
      const m = random() < 0.3 ? change(verb) : verb;
      const p = random() < 0.5 ? change(path) : path;
      const key = random() < 0.3 ? change(KEY) : KEY;
      const until = random() < 0.3 ? change(deadline) : deadline;
      const known = CASES.find((name) => "/replay/" + name === p);
      const valid =
        m === "POST" &&
        key === KEY &&
        until.length === 13 &&
        [...until].every((c) => "0123456789".includes(c)) &&
        Number(until) > now;
      assert.equal(replayCase(m, p, key, KEY, until, now), valid ? known : undefined, String(i));
    }
    for (const [key, until] of [
      [undefined, deadline],
      [KEY, String(now)],
      ["", deadline],
    ] as const) {
      const res = await preview.fetch(
        new Request("https://replay.invalid/replay/title", {
          method: "POST",
          headers: key ? { "x-stage-key": key } : {},
        }),
        { STAGE_KEY: KEY, STAGE_UNTIL: until, CATALOG: SERVICE },
      );
      assert.equal(res.status, 404);
    }
  });

  it("completes all signed interactions and refuses an unsigned request", async () => {
    for (const name of CASES) {
      if (name.endsWith("timeout")) continue;
      const got = await probe(
        name,
        name === "related" || name === "series-book" || name === "series-name"
          ? related(name === "series-name")
          : name === "cult"
            ? themes(CLASSICS)
            : name === "opera" || name === "martian"
              ? themes(SPACE)
              : name === "snarky" || name === "funny"
                ? themes()
                : SERVICE,
      );
      assert.equal(got.ok, true, name + " " + JSON.stringify(got));
      assert.equal(got.miss, false);
      if (
        [
          "linked",
          "private-field",
          "offline",
          "library",
          "pending",
          "routing-error",
          "unsigned",
        ].includes(name)
      )
        assert.equal(got.calls, 0);
    }
  });
  it("requires feed selections to belong to the unindexed show and carry real artwork", async () => {
    for (const value of [
      { show: 738797, title: "Security Now (Audio)", cover: TWIT_COVER, episodes: [] },
      {
        show: 738797,
        title: "Security Now (Audio)",
        episodes: [{ id: "6fefe6c6582bdb7d", title: "No image" }],
      },
    ])
      assert.equal(
        (await probe("feed-show", { ...SERVICE, podcast: async () => ({ ok: true, value }) })).ok,
        false,
      );
  });

  it("fails post-deployment checks for a missing podcast service, unrelated shows or missing episode pages", async () => {
    const broken = {
      ...SERVICE,
      searchPodcasts: async () => ({
        ok: true,
        value: { meaning: true, podcasts: [{ show: 1, title: "Science Friday" }], episodes: [] },
      }),
      podcast: async () => ({ ok: true, value: { show: 555339, title: "Science Friday" } }),
    };
    for (const name of PODCAST_CASES) {
      assert.equal((await probe(name, broken)).ok, false);
      assert.equal(
        (
          await probe(name, {
            find: SERVICE.find,
            suggest: SERVICE.suggest,
            search: SERVICE.search,
            books: SERVICE.books,
          })
        ).ok,
        false,
      );
    }
  });

  it("distinguishes absent records from invalid answers and service failures", async () => {
    const miss = await probe("asin", { ...SERVICE, find: async () => ({ ok: true, value: [] }) });
    assert.deepEqual([miss.ok, miss.miss], [true, true]);
    for (const name of ["asin-known", "isbn"] as const) {
      const missing = await probe(name, {
        ...SERVICE,
        find: async () => ({ ok: true, value: [] }),
      });
      assert.deepEqual([missing.ok, missing.miss], [false, true]);
    }
    const bad = await probe("asin", { ...SERVICE, find: async () => ({ ok: true, value: [{}] }) });
    assert.deepEqual([bad.ok, bad.miss], [false, false]);
    assert.equal(
      (await probe("isbn", { ...SERVICE, find: async () => ({ ok: false }) })).ok,
      false,
    );
    assert.equal(
      (
        await probe("series", {
          ...SERVICE,
          search: async () => ({ ok: true, value: { books: [] } }),
        })
      ).ok,
      false,
    );
  });
  it("distinguishes public title fallbacks from ranked success and unavailable themes", async () => {
    const service = { ...SERVICE, search: async () => ({ ok: false, reason: "not_loaded" }) };
    const title = await probe("title", service);
    assert.deepEqual(
      [title.ok, title.blocked, title.unloaded, title.calls],
      [false, false, "titles", 3],
    );
    const none = await probe("author", {
      ...service,
      suggest: async () => ({ ok: true, value: [] }),
    });
    assert.deepEqual(
      [none.ok, none.miss, none.unloaded, none.calls],
      [false, false, "unavailable", 2],
    );
    for (const name of ["recommend", "snarky", "funny"] as const) {
      const theme = await probe(name, service);
      assert.deepEqual(
        [theme.ok, theme.blocked, theme.unloaded, theme.calls],
        [false, false, "unavailable", 1],
      );
    }
  });

  it("checks field and exclusion results, semantic retrieval and title-only autocomplete", async () => {
    const plain = {
      ...SERVICE,
      search: async () => ({ ok: true, value: { books: [BOOK], meaning: false } }),
    };
    assert.equal((await probe("theme", plain)).ok, false);
    assert.equal((await probe("recommend", plain)).ok, false);
    assert.equal((await probe("field-author", plain)).ok, false);
    const excluded = { ...SERVICE, search: async () => SERVICE.search("author:herbert", 10) };
    assert.equal((await probe("exclude", excluded)).ok, false);
    assert.equal((await probe("exclude", plain)).ok, false);
    const selection = async (authors?: string[]) =>
      probe("exclude", {
        ...SERVICE,
        search: async () => ({
          ok: true,
          value: {
            meaning: false,
            books: authors ? [{ ...BOOK, title: "Frank in London", authors }] : [],
          },
        }),
      });
    assert.equal((await selection()).ok, false);
    assert.equal((await selection(["Herbert Strang"])).ok, true);
    assert.equal((await selection(["Herbert Strang", "A", "B", "C", "Frank Hampton"])).ok, false);
    const titles = {
      ...SERVICE,
      suggest: async () => ({ ok: true, value: [{ ...BOOK, authors: [] }] }),
    };
    assert.equal((await probe("autocomplete", titles)).ok, true);
  });
  it("finishes stalled commands, routing, library, catalog and autocomplete calls", async () => {
    const names = CASES.filter((name) => name.endsWith("timeout"));
    const results = await Promise.all(names.map((name) => probe(name)));
    for (const [i, got] of results.entries()) {
      assert.ok(got.ok && !got.blocked, names[i]);
      if (!["timeout", "suggest-timeout"].includes(names[i] ?? "")) assert.equal(got.calls, 0);
      else assert.ok(got.catalogMs >= 1000);
      if (names[i] === "timeout") assert.ok(got.catalogMs >= 18_000);
    }
  });
});
