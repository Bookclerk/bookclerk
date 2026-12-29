import { describe, expect, it } from "vitest";
import {
  MAX_WORKS_FILTER_VALUES,
  type FacetValuesPage,
  type WorkFacet,
  type WorkSummary,
  type WorksPage,
  type WorksQuery,
} from "@/lib/api";
import {
  MAX_WORKS_PAGE,
  filterCount,
  genreMenu,
  isPersonalFilter,
  metaSearchQuery,
  readFacetValues,
  toggleFilter,
  filtersFit,
  withFilter,
  withoutPersonal,
  readWorks,
  keepUnchanged,
  patchWorks,
} from "@/lib/libraryWorks";

/**
 * A work row named `id`.
 *
 * @param id - Its id and title.
 * @returns The row.
 */
function work(id: string): WorkSummary {
  return {
    id,
    kind: "book",
    title: id,
    authors: null,
    series: null,
    series_position: null,
    cover_edition_id: null,
    cover_path: null,
    formats: ["audiobook"],
    held_formats: ["audiobook"],
    acquire_status: "not_acquired",
    edition_count: 1,
    holding_count: 1,
    added_at: "2026-11-15T00:00:00Z",
  };
}

/**
 * Serves `pages` in turn, recording each query it was asked.
 *
 * @param pages - The pages to answer with, in order.
 * @returns The recorded queries and the page reader.
 */
function pager(pages: WorksPage[]) {
  const asked: WorksQuery[] = [];
  const fetchPage = async (query: WorksQuery): Promise<WorksPage> => {
    asked.push(query);
    const page = pages.shift();
    if (!page) throw new Error("read past the last page");
    return page;
  };
  return { asked, fetchPage };
}

describe("metaSearchQuery", () => {
  it("searches people and series by field and genres as a phrase", () => {
    expect(metaSearchQuery("authors", "Ursula K. Le Guin")).toBe('author:"Ursula K. Le Guin"');
    expect(metaSearchQuery("narrators", "Scott Brick")).toBe('narrator:"Scott Brick"');
    expect(metaSearchQuery("series", "Earthsea")).toBe('series:"Earthsea"');
    expect(metaSearchQuery("genres", "Science Fiction")).toBe('"Science Fiction"');
  });

  it("keeps quotes and backslashes from ending the phrase", () => {
    expect(metaSearchQuery("series", 'The "Best" \\ Of')).toBe('series:"The  Best    Of"');
  });
});

describe("readWorks", () => {
  it("patches a visible row and requests a fresh page after reordering or insertion", () => {
    const loaded = [work("alpha"), work("beta")];
    const changed = { ...loaded[1], cover_path: "/art/new" };
    expect(patchWorks(loaded, [changed])).toEqual([loaded[0], changed]);
    expect(patchWorks(loaded, [{ ...changed, title: "aardvark" }])).toBeNull();
    expect(patchWorks(loaded, [work("gamma")])).toBeNull();
  });

  it("keeps the rows a second read did not change", () => {
    const loaded = [work("alpha"), work("beta")];
    expect(keepUnchanged(loaded, [work("alpha"), work("beta")])).toBe(loaded);
    const started = { ...work("beta"), listening: { is_finished: false, is_started: true } };
    const rows = keepUnchanged(loaded, [work("alpha"), started, work("gamma")]);
    expect(rows.map((row) => row.id)).toEqual(["alpha", "beta", "gamma"]);
    expect(rows[0]).toBe(loaded[0]);
    expect(rows[1]).toBe(started);
    expect(keepUnchanged(loaded, [work("beta")])).toEqual([loaded[1]]);
  });
  it("reconciles a 2,000-row tab in one request with no item transfer", async () => {
    const asked: WorksQuery[] = [];
    const read = await readWorks(
      async (query) => {
        asked.push(query);
        return { works: [], revision: "r.8", changed_ids: [] };
      },
      { since: "r.8" },
      2000,
    );
    expect(asked).toHaveLength(1);
    expect(read).toEqual({ works: [], next: null, revision: "r.8", unchanged: true });
  });

  it("reads one page when it holds enough", async () => {
    const { asked, fetchPage } = pager([{ works: [work("a"), work("b")], next_cursor: "c1" }]);
    const read = await readWorks(fetchPage, { sort: "title" }, 2);
    expect(read).toEqual({ works: [work("a"), work("b")], next: "c1" });
    expect(asked).toEqual([{ sort: "title", cursor: undefined, limit: 2 }]);
  });

  it("follows cursors through short pages until it has enough", async () => {
    const { asked, fetchPage } = pager([
      { works: [work("a")], next_cursor: "c1" },
      { works: [], next_cursor: "c2" },
      { works: [work("b"), work("c")], next_cursor: "c3" },
    ]);
    const read = await readWorks(fetchPage, { q: "dune" }, 3);
    expect(read.works.map((w) => w.id)).toEqual(["a", "b", "c"]);
    expect(read.next).toBe("c3");
    expect(asked.map((q) => [q.cursor, q.limit])).toEqual([
      [undefined, 3],
      ["c1", 2],
      ["c2", 2],
    ]);
  });

  it("retains the page limit in revision-bearing short continuations", async () => {
    const asked: WorksQuery[] = [];
    const read = await readWorks(
      async (query) => {
        asked.push(query);
        return {
          works: [work(query.cursor ?? "first")],
          next_cursor: query.cursor === "b" ? null : query.cursor ? "b" : "a",
          revision: `owner.limit-${query.limit}.3`,
        };
      },
      { since: "" },
      3,
    );
    expect(asked.map(({ limit }) => limit)).toEqual([3, 3, 3]);
    expect(read).toEqual({
      works: [work("first"), work("a"), work("b")],
      next: null,
      revision: "owner.limit-3.3",
    });
  });

  it("stops at the last page and starts from a given cursor", async () => {
    const { asked, fetchPage } = pager([{ works: [work("z")], next_cursor: null }]);
    const read = await readWorks(fetchPage, {}, 40, { cursor: "c9" });
    expect(read).toEqual({ works: [work("z")], next: null });
    expect(asked).toEqual([{ cursor: "c9", since: "", limit: 40 }]);
  });

  it("appends after a fresh page confirms the same authorized revision", async () => {
    const { asked, fetchPage } = pager([{ works: [work("next")], revision: "owner.3" }]);
    const read = await readWorks(fetchPage, { since: "owner.3" }, 40, {
      cursor: "c1",
      revision: "owner.3",
    });
    expect(read).toEqual({ works: [work("next")], next: null, revision: "owner.3" });
    expect(asked[0]).toMatchObject({ cursor: "c1", since: "" });
  });

  it.each([
    ["member.3", "owner.3", "member.3"], // access changes and returns before the replacement
    ["member.3", "member.4", "member.4"],
    ["member.3", undefined, undefined], // account set now exceeds the provider cap
    [undefined, "member.3", "member.3"], // account set becomes reusable again
  ])(
    "discards a continuation when its revision changes (%s, %s, %s)",
    async (prior, next, fresh) => {
      const { asked, fetchPage } = pager([
        { works: [work("transient")], revision: next },
        { works: [work("allowed")], next_cursor: "fresh-c1", revision: fresh },
      ]);
      let displayed = [work("old")];
      const read = await readWorks(
        async (query) => {
          if (!query.cursor) expect(displayed).toEqual([]);
          return fetchPage(query);
        },
        { sort: "title" },
        40,
        { cursor: "old-c1", revision: prior },
        () => true,
        () => {
          displayed = [];
        },
      );
      expect(asked.map(({ cursor, since }) => [cursor, since])).toEqual([
        ["old-c1", ""],
        [undefined, ""],
      ]);
      expect(read).toEqual({
        works: [work("allowed")],
        next: "fresh-c1",
        revision: fresh,
        replaced: true,
      });
    },
  );

  it("discards a partial first read when a short page belongs to a different scope", async () => {
    const { asked, fetchPage } = pager([
      { works: [work("old")], next_cursor: "c1", revision: "member.1" },
      { works: [work("transient")], revision: "owner.1" },
      { works: [work("allowed")], revision: "member.1" },
    ]);
    const read = await readWorks(fetchPage, { since: "previous" }, 2);
    expect(asked.map(({ since }) => since)).toEqual(["previous", "", ""]);
    expect(read).toEqual({
      works: [work("allowed")],
      next: null,
      revision: "member.1",
      replaced: true,
    });
  });

  it("keeps cursor-specific budget fallbacks live until reload and checks later visible revisions", async () => {
    const { asked, fetchPage } = pager([
      { works: [work("discard")] },
      { works: [work("start")], next_cursor: "c1", revision: "member.2" },
      { works: [work("middle")], next_cursor: "c2" },
      { works: [work("later")], next_cursor: "c3", revision: "member.2" },
      { works: [work("discard-again")], revision: "owner.3" },
      { works: [work("new-start")], revision: "owner.3" },
    ]);
    const first = await readWorks(fetchPage, {}, 1, { cursor: "c1", revision: "member.2" });
    expect(first).toEqual({
      works: [work("start")],
      next: "c1",
      replaced: true,
      livePageRevision: "member.2",
    });
    const middle = await readWorks(fetchPage, {}, 1, {
      cursor: "c1",
      livePageRevision: first.livePageRevision,
    });
    const later = await readWorks(fetchPage, {}, 1, {
      cursor: "c2",
      livePageRevision: middle.livePageRevision,
    });
    expect(middle).toEqual({ works: [work("middle")], next: "c2", livePageRevision: "member.2" });
    expect(later).toEqual({ works: [work("later")], next: "c3", livePageRevision: "member.2" });
    const changed = await readWorks(fetchPage, {}, 1, {
      cursor: "c3",
      livePageRevision: later.livePageRevision,
    });
    expect(changed).toEqual({
      works: [work("new-start")],
      next: null,
      revision: "owner.3",
      replaced: true,
    });
    expect(asked.every((query) => query.since === "")).toBe(true);
  });

  it("asks for at most the daemon's page size", async () => {
    const { asked, fetchPage } = pager([{ works: [], next_cursor: null }]);
    await readWorks(fetchPage, {}, 1000);
    expect(asked[0]?.limit).toBe(MAX_WORKS_PAGE);
  });

  it("stops between pages once the query is stale", async () => {
    let current = true;
    const { asked, fetchPage } = pager([
      { works: [work("a")], next_cursor: "c1" },
      { works: [work("b")], next_cursor: "c2" },
    ]);
    const read = await readWorks(
      async (q) => {
        const page = await fetchPage(q);
        current = false;
        return page;
      },
      {},
      5,
      undefined,
      () => current,
    );
    expect(read.works.map((w) => w.id)).toEqual(["a"]);
    expect(asked).toHaveLength(1);
  });
});

describe("readFacetValues", () => {
  it("reads every page of a facet's values with their counts", async () => {
    const asked: (string | undefined)[] = [];
    const pages: Record<string, FacetValuesPage> = {
      first: { values: [{ value: "Fantasy", works: 2 }], next_cursor: "c1" },
      c1: { values: [{ value: "Science Fiction", works: 5 }], next_cursor: null },
    };
    const values = await readFacetValues(async (facet: WorkFacet, cursor?: string) => {
      expect(facet).toBe("genre");
      asked.push(cursor);
      return pages[cursor ?? "first"];
    }, "genre");
    expect(asked).toEqual([undefined, "c1"]);
    expect(values).toEqual([
      { value: "Fantasy", label: "Fantasy", works: 2 },
      { value: "Science Fiction", label: "Science Fiction", works: 5 },
    ]);
  });

  it("lists every acquire state, counting the ones no work has as none", async () => {
    const options = await readFacetValues(
      async () => ({ values: [{ value: "acquired", works: 4 }], next_cursor: null }),
      "status",
    );
    expect(options.map((o) => [o.value, o.works])).toEqual([
      ["not_acquired", 0],
      ["queued", 0],
      ["downloading", 0],
      ["acquired", 4],
      ["error", 0],
    ]);
  });

  it("shows a store by its id while filtering by its plugin key", async () => {
    const key = "path:file:///srv/plugins/vendor-copy";
    const options = await readFacetValues(
      async () => ({
        values: [
          { value: key, store: "graphicaudio", works: 3 },
          { value: "libro", works: 1 },
        ],
        next_cursor: null,
      }),
      "source",
    );
    expect(options).toEqual([
      { value: key, label: "graphicaudio", works: 3 },
      { value: "libro", label: "libro", works: 1 },
    ]);
  });

  it("offers no series first and fixed progress choices", async () => {
    const empty = async () => ({ values: [], next_cursor: null });
    expect(await readFacetValues(empty, "series")).toEqual([{ value: "", label: "No series" }]);
    const progress = await readFacetValues(async () => {
      throw new Error("progress has no value list");
    }, "progress");
    expect(progress.map((p) => p.value)).toEqual([
      "listening",
      "not_started",
      "finished",
      "not_finished",
    ]);
  });
});

describe("filters", () => {
  it("turns values on and off, dropping a facet with none left", () => {
    const one = toggleFilter({}, "genre", "fantasy");
    const two = toggleFilter(one, "genre", "horror");
    expect(two).toEqual({ genre: ["fantasy", "horror"] });
    expect(filterCount(toggleFilter(two, "status", "acquired"))).toBe(3);
    expect(toggleFilter(one, "genre", "fantasy")).toEqual({});
    expect(withFilter(two, "genre", [])).toEqual({});
  });

  it("stops at the most values a page takes", () => {
    const full = {
      author: Array.from({ length: MAX_WORKS_FILTER_VALUES }, (_, i) => `Author ${i}`),
    };
    expect(toggleFilter(full, "genre", "fantasy")).toBe(full);
    const less = toggleFilter(full, "author", "Author 0");
    expect(filterCount(less)).toBe(MAX_WORKS_FILTER_VALUES - 1);
    // A genre counts once for each label it lists, as the server counts it.
    expect(toggleFilter(less, "genre", "Fantasy, Horror")).toBe(less);
    expect(filtersFit(toggleFilter(less, "genre", "Fantasy"))).toBe(true);
    expect(filtersFit({ ...less, genre: ["Fantasy > Epic"] })).toBe(false);
  });

  it("knows which filters are the person's own", () => {
    expect(isPersonalFilter({ genre: ["fantasy"], status: ["acquired"] })).toBe(false);
    expect(isPersonalFilter({ tag: ["reread"] })).toBe(true);
    expect(isPersonalFilter({ progress: ["listening"] })).toBe(true);
    const shared = { genre: ["fantasy"], tag: ["reread"], progress: ["finished"] };
    expect(withoutPersonal(shared)).toEqual({ genre: ["fantasy"] });
    const plain = { genre: ["fantasy"] };
    expect(withoutPersonal(plain)).toBe(plain);
  });
});

describe("genreMenu", () => {
  it("lists concepts as a tree under their facet headings", () => {
    const menu = genreMenu([
      { value: "Teen", works: 1, id: "teen", group: "audience" },
      { value: "Epic Fantasy", works: 2, id: "epic-fantasy", parent: "fantasy", group: "genre" },
      { value: "Fantasy", works: 3, id: "fantasy", group: "genre" },
      { value: "Cozy", works: 1, id: "cozy", parent: "mood", group: "theme" },
      { value: "Unmapped", works: 4 },
    ]);
    expect(menu).toEqual([
      { value: "fantasy", label: "Fantasy", works: 3, group: "Genre", depth: 0 },
      { value: "epic-fantasy", label: "Epic Fantasy", works: 2, group: "Genre", depth: 1 },
      { value: "teen", label: "Teen", works: 1, group: "Audience", depth: 0 },
      { value: "cozy", label: "Cozy", works: 1, group: "Theme", depth: 0 },
      { value: "Unmapped", label: "Unmapped", works: 4 },
    ]);
  });
});
