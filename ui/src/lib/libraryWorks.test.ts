import { describe, expect, it } from "vitest";
import type { FacetValuesPage, WorkFacet, WorkSummary, WorksPage, WorksQuery } from "@/lib/api";
import {
  MAX_WORKS_PAGE,
  NO_SERIES,
  facetOptionGroups,
  facetQuery,
  genreMenu,
  metaSearchQuery,
  readFacetValues,
  readWorks,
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
    media_kinds: ["audio"],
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

  it("stops at the last page and starts from a given cursor", async () => {
    const { asked, fetchPage } = pager([{ works: [work("z")], next_cursor: null }]);
    const read = await readWorks(fetchPage, {}, 40, "c9");
    expect(read).toEqual({ works: [work("z")], next: null });
    expect(asked).toEqual([{ cursor: "c9", limit: 40 }]);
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
      { value: "Fantasy", label: "Fantasy (2)" },
      { value: "Science Fiction", label: "Science Fiction (5)" },
    ]);
  });

  it("offers no series first and fixed progress choices", async () => {
    const empty = async () => ({ values: [], next_cursor: null });
    expect(await readFacetValues(empty, "series")).toEqual([
      { value: NO_SERIES, label: "No series" },
    ]);
    const progress = await readFacetValues(async () => {
      throw new Error("progress has no value list");
    }, "progress");
    expect(progress.map((p) => p.value)).toEqual(["finished", "not_finished"]);
  });
});

describe("facetQuery", () => {
  it("sends a facet only once a value is chosen", () => {
    expect(facetQuery("all", "x")).toEqual({});
    expect(facetQuery("genre", null)).toEqual({});
    expect(facetQuery("genre", "Fantasy")).toEqual({ facet: "genre", value: "Fantasy" });
    expect(facetQuery("series", NO_SERIES)).toEqual({ facet: "series", value: "" });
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
      { value: "fantasy", label: "Fantasy (3)", group: "Genre" },
      { value: "epic-fantasy", label: "   Epic Fantasy (2)", group: "Genre" },
      { value: "teen", label: "Teen (1)", group: "Audience" },
      { value: "cozy", label: "Cozy (1)", group: "Theme" },
      { value: "Unmapped", label: "Unmapped (4)" },
    ]);
    expect(facetOptionGroups(menu).map((run) => [run.group, run.options.length])).toEqual([
      ["Genre", 2],
      ["Audience", 1],
      ["Theme", 1],
      [undefined, 1],
    ]);
  });
});
