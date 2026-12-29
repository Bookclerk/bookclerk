import { describe, expect, it } from "vitest";
import {
  acquirableEditions,
  noLongerIncluded,
  workAcquireStatus,
  type Edition,
  type WorkDetail,
} from "@/lib/api";
import { listingStore, storeEditionsOf, titleDetailFromWork } from "@/lib/titleDetail";

/**
 * An edition with one held listing.
 *
 * @param id - Edition id.
 * @param extra - Fields to override.
 * @returns The edition.
 */
function edition(id: string, extra: Partial<Edition> = {}): Edition {
  return {
    id,
    work_id: "w",
    expression_id: "x",
    expression_kind: "narration",
    language: "en",
    abridgement: "unabridged",
    media_kind: "audio",
    format: "audiobook",
    title: "Dune",
    subtitle: null,
    published_at: "2019-01-01",
    duration_minutes: 1260,
    cover_path: null,
    acquire_status: "not_acquired",
    listings: [
      {
        id: `l-${id}`,
        plugin_key: "audible",
        marketplace: "us",
        product_id: "B002V1OF70",
        url: null,
        holdings: [
          {
            id: `h-${id}`,
            holder: { kind: "account", plugin_key: "audible", account_id: "acct" },
            entitlement: "purchase",
            purchased_at: null,
            added_at: "2026-11-15T00:00:00Z",
          },
        ],
      },
    ],
    identifiers: [{ scheme: "asin", value: "B002V1OF70", marketplace: "us" }],
    ...extra,
  };
}

/**
 * A work with `editions`.
 *
 * @param editions - Its editions.
 * @returns The work.
 */
function work(editions: Edition[]): WorkDetail {
  return {
    id: "w",
    kind: "book",
    title: "Dune",
    description: "A desert planet.",
    authors: ["Frank Herbert", "Brian Herbert"],
    series: "Dune",
    series_position: "1",
    editions,
    state: {
      is_finished: false,
      rating_overall: 4,
      rating_performance: null,
      rating_story: null,
      tags: "scifi",
    },
  };
}

describe("titleDetailFromWork", () => {
  it("takes edition fields from audio editions first", () => {
    const detail = titleDetailFromWork(
      work([
        edition("print", {
          media_kind: "print",
          format: "print",
          subtitle: "Paperback",
          abridgement: "abridged",
          listings: [
            {
              id: "lp",
              plugin_key: "libro",
              marketplace: "us",
              product_id: "9780441013593",
              url: null,
              holdings: [],
            },
          ],
          identifiers: [{ scheme: "isbn", value: "9780441013593", marketplace: null }],
        }),
        edition("audio", { acquire_status: "acquired", cover_path: "/api/covers/t" }),
      ]),
      "acquired",
    );
    expect(detail).toMatchObject({
      title: "Dune",
      subtitle: "Paperback",
      authors: "Frank Herbert, Brian Herbert",
      series_index: "1",
      asin: "B002V1OF70",
      isbn: "9780441013593",
      cover_path: "/api/covers/t",
      library_edition_id: "audio",
      work_id: "w",
      length_minutes: 1260,
      is_abridged: false,
      tags: "scifi",
      rating_overall: 4,
      acquire_status: "acquired",
      acquirable_editions: 0,
      source: "audible",
      content_kind: "book",
      showCommerce: false,
      // Every store listing it, by its own product id, for title-meta and
      // the sample lookup.
      store_editions: [
        { source: "audible", product_id: "B002V1OF70" },
        { source: "libro", product_id: "9780441013593" },
      ],
    });
  });

  it("lists every language the stored audio reads in, the main one first", () => {
    const detail = titleDetailFromWork(
      work([
        edition("audio", {
          languages: [
            { language: "en", expression_id: "x" },
            { language: "de", expression_id: "x-de" },
          ],
        }),
        edition("audio-2", { languages: [{ language: "en", expression_id: "x" }] }),
        edition("print", { media_kind: "print", format: "print" }),
      ]),
      "acquired",
    );
    expect(detail.languages).toEqual(["en", "de"]);
    // An older server sends none.
    expect(titleDetailFromWork(work([edition("audio")]), "acquired").languages).toEqual([]);
  });

  it("names ASIN and ISBN from the stored identifiers, not the product id's shape", () => {
    // Audible sells some editions under an all-digit ASIN, the shape of an
    // ISBN-10: it is an ASIN only.
    const numericAsin = edition("audio", {
      listings: [
        {
          id: "l",
          plugin_key: "audible",
          marketplace: "us",
          product_id: "1004032994",
          url: null,
          holdings: [],
        },
      ],
      identifiers: [{ scheme: "asin", value: "1004032994", marketplace: "us" }],
    });
    const detail = titleDetailFromWork(work([numericAsin]), "not_acquired");
    expect(detail.asin).toBe("1004032994");
    expect(detail.isbn).toBeNull();
    expect(detail.product_id).toBe("1004032994");
    // An older server sends no identifiers: nothing is guessed.
    const older = titleDetailFromWork(
      work([edition("audio", { identifiers: undefined })]),
      "not_acquired",
    );
    expect(older.asin).toBeNull();
    expect(older.isbn).toBeNull();
  });

  it("names a store by its id, never by a plugin key", () => {
    const plugin_key = "path:file:///opt/plugins/libro";
    expect(listingStore({ plugin_key, store: "libro-two" })).toBe("libro-two");
    expect(listingStore({ plugin_key, store: null })).toBe("libro");
    expect(listingStore({ plugin_key: "chirp" })).toBe("chirp");
    expect(storeEditionsOf([{ plugin_key, product_id: "9" }])).toEqual([
      { source: "libro", product_id: "9" },
    ]);
  });

  it("names each store edition once, and at most sixteen", () => {
    const listing = (plugin_key: string, product_id: string) => ({
      plugin_key,
      product_id,
    });
    expect(
      storeEditionsOf([
        listing("audible", "B1"),
        listing("audible", " B1 "),
        listing("", "x"),
        listing("libro", " "),
        listing("chirp", "7"),
      ]),
    ).toEqual([
      { source: "audible", product_id: "B1" },
      { source: "chirp", product_id: "7" },
    ]);
    const many = Array.from({ length: 20 }, (_, i) => listing("chirp", String(i)));
    expect(storeEditionsOf(many)).toHaveLength(16);
  });

  it("counts held editions left to acquire beside an acquired one", () => {
    const detail = titleDetailFromWork(
      work([
        edition("audio", { acquire_status: "acquired" }),
        edition("ebook", { media_kind: "ebook", format: "ebook" }),
      ]),
      "acquired",
    );
    expect(detail.acquire_status).toBe("acquired");
    expect(detail.acquirable_editions).toBe(1);
  });

  it("leaves unknown fields empty", () => {
    const detail = titleDetailFromWork(
      {
        ...work([edition("e", { abridgement: "unknown", listings: [], identifiers: [] })]),
        authors: [],
        state: null,
      },
      "not_acquired",
    );
    expect(detail.authors).toBeNull();
    expect(detail.is_abridged).toBeNull();
    expect(detail.asin).toBeNull();
    expect(detail.library_edition_id).toBeNull();
    expect(detail.source).toBeNull();
  });
});

describe("titleDetailFromWork state", () => {
  it("carries the caller's own state and whether they can edit it", () => {
    const detail = titleDetailFromWork(
      { ...work([edition("e")]), can_edit_state: true },
      "not_acquired",
    );
    expect(detail.user_state?.tags).toBe("scifi");
    expect(detail.can_edit_state).toBe(true);
  });

  it("cannot edit when the server does not say so", () => {
    const detail = titleDetailFromWork({ ...work([edition("e")]), state: null }, "not_acquired");
    expect(detail.user_state).toBeNull();
    expect(detail.can_edit_state).toBe(false);
  });
});

describe("acquirableEditions", () => {
  it("names held editions that are not acquired or on their way", () => {
    const editions = [
      edition("todo"),
      edition("failed", { acquire_status: "error" }),
      edition("done", { acquire_status: "acquired" }),
      edition("queued", { acquire_status: "queued" }),
      edition("downloading", { acquire_status: "downloading" }),
      edition("unheld", { listings: [] }),
    ];
    expect(acquirableEditions(work(editions))).toEqual(["todo", "failed"]);
  });

  it("leaves out an edition whose every holding the store ended", () => {
    const ended = edition("ended");
    ended.listings[0]!.holdings[0]!.access = "ended";
    const open = edition("open");
    open.listings[0]!.holdings[0]!.access = "available";
    expect(acquirableEditions(work([ended, open]))).toEqual(["open"]);
  });
});

describe("noLongerIncluded", () => {
  it("is true only when every holding is one the store ended", () => {
    const ended = edition("ended");
    ended.listings[0]!.holdings[0]!.access = "ended";
    expect(noLongerIncluded(work([ended]))).toBe(true);
    expect(titleDetailFromWork(work([ended]), "not_acquired")).toMatchObject({
      no_longer_included: true,
      acquirable_editions: 0,
    });
    // An older server says nothing, and that is no ended holding.
    expect(noLongerIncluded(work([ended, edition("open")]))).toBe(false);
    expect(noLongerIncluded(work([edition("unheld", { listings: [] })]))).toBe(false);
  });
});

describe("workAcquireStatus", () => {
  it("shows the furthest state of a held edition", () => {
    expect(workAcquireStatus(work([edition("a")]))).toBe("not_acquired");
    expect(
      workAcquireStatus(
        work([
          edition("a", { acquire_status: "error" }),
          edition("b", { acquire_status: "queued" }),
        ]),
      ),
    ).toBe("queued");
    expect(
      workAcquireStatus(
        work([
          edition("a", { acquire_status: "downloading" }),
          edition("b", { acquire_status: "acquired" }),
        ]),
      ),
    ).toBe("acquired");
    expect(workAcquireStatus(work([edition("a", { acquire_status: "error" })]))).toBe("error");
  });

  it("ignores editions the library does not hold", () => {
    expect(
      workAcquireStatus(work([edition("unheld", { acquire_status: "acquired", listings: [] })])),
    ).toBe("not_acquired");
  });
});
