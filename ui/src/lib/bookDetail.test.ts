import { afterEach, describe, expect, it } from "vitest";
import type { GlobalQueueEntry, TitleMeta, TitleRequest, WorkDetail } from "@/lib/api";
import {
  bookDetail,
  canAcquireMore,
  coversFor,
  FALLBACK_COVER,
  freshen,
  isHeld,
  joinedQueueEntry,
  librarySearchFor,
  storeLinksOf,
  storeOffers,
  titleOfWork,
  wishOn,
  withWish,
} from "@/lib/bookDetail";
import type { CatalogTitle } from "@/lib/catalogTitle";
import { setPricesVisible } from "@/lib/pricesVisible";

/**
 * A store's title of Emma.
 *
 * @param more - Fields that differ from the usual title.
 * @returns The title.
 */
function title(more: Partial<CatalogTitle> = {}): CatalogTitle {
  return {
    work_key: "k",
    title: "Emma",
    authors: "Jane Austen",
    narrators: "Iris Vale",
    series: null,
    series_index: null,
    asin: null,
    isbn: null,
    cover_url: null,
    cover_path: "/api/covers/store",
    store_editions: [{ source: "libro", product_id: "978" }],
    sources: ["libro"],
    ...more,
  };
}

/**
 * The library's record of Emma.
 *
 * @param held - Whether the library owns its Audible listing.
 * @returns The record.
 */
function work(held = true): WorkDetail {
  return {
    id: "w1",
    kind: "book",
    title: "Emma (library)",
    description: null,
    authors: ["Jane Austen"],
    series: null,
    series_position: null,
    can_edit_state: true,
    state: { is_finished: false, rating_overall: 2, rating_performance: null, rating_story: null },
    editions: [
      {
        id: "e1",
        media_kind: "audio",
        format: "audiobook",
        acquire_status: "acquired",
        cover_path: "/api/covers/library",
        identifiers: [{ scheme: "asin", value: "B01" }],
        listings: [
          {
            id: "l1",
            plugin_key: "audible",
            marketplace: "us",
            product_id: "B01",
            url: null,
            holdings: held ? [{ id: "h1" }] : [],
          },
          {
            id: "l2",
            plugin_key: "echo",
            marketplace: "us",
            product_id: "7",
            url: null,
            holdings: [],
          },
        ],
      },
    ],
  } as unknown as WorkDetail;
}

/**
 * An open wish for work `w1`.
 *
 * @param more - Fields that differ from the usual wish.
 * @returns The wish.
 */
function wish(more: Partial<TitleRequest> = {}): TitleRequest {
  return {
    uuid: "u1",
    title: "Emma",
    authors: null,
    asin: null,
    isbn: null,
    status: "open",
    work_key: "",
    work_id: "w1",
    ...more,
  } as unknown as TitleRequest;
}

afterEach(() => setPricesVisible(true));

describe("titleOfWork", () => {
  it("names the held work, so the patron's wish for it is found", () => {
    const held = titleOfWork(work());
    expect(held).toMatchObject({
      title: "Emma (library)",
      authors: "Jane Austen",
      asin: "B01",
      library_work_id: "w1",
    });
    expect(held.store_editions).toContainEqual({ source: "echo", product_id: "7" });
    expect(wishOn([wish()], held, true)?.uuid).toBe("u1");
    expect(wishOn([wish({ work_id: "w2" })], held, true)).toBeUndefined();
  });
});

describe("bookDetail", () => {
  const nothing = { title: null, work: null, meta: null, recording: false, commerce: false };

  it("knows nothing without a record", () => {
    expect(bookDetail(nothing)).toBeNull();
  });

  it("lets the library lead on a work's address and the store on a recording's", () => {
    const held = bookDetail({ ...nothing, title: title(), work: work() });
    expect(held).toMatchObject({
      title: "Emma (library)",
      narrators: "Iris Vale",
      cover_path: "/api/covers/library",
      showCommerce: false,
    });
    const recording = bookDetail({ ...nothing, title: title(), work: work(), recording: true });
    expect(recording).toMatchObject({
      title: "Emma",
      cover_path: "/api/covers/library",
      acquire_status: "acquired",
      showCommerce: true,
    });
  });

  it("keeps the patron's own stars out of everyone's score", () => {
    const meta = { rating_overall: 4.5, publisher: "Echo" } as TitleMeta;
    const book = bookDetail({ ...nothing, work: work(), meta });
    expect(book?.rating_overall).toBe(4.5);
    expect(book?.publisher).toBe("Echo");
    expect(book?.user_state?.rating_overall).toBe(2);
    expect(bookDetail({ ...nothing, work: work() })?.rating_overall).toBeNull();
  });
});

it("holds a work only while someone holds a listing of it", () => {
  expect(isHeld(work())).toBe(true);
  expect(isHeld(work(false))).toBe(false);
});

describe("freshen", () => {
  it("lets the card lead and keeps what it lacks", () => {
    const seed = title({ reasons: ["Because you liked Persuasion"], wishlist_uuid: "u1" });
    const out = freshen(
      seed,
      title({ title: "Emma: A Novel", narrators: null, reasons: ["x"], wishlist_uuid: "old" }),
    );
    expect(out).toMatchObject({
      title: "Emma: A Novel",
      narrators: "Iris Vale",
      reasons: ["Because you liked Persuasion"],
      wishlist_uuid: "u1",
    });
    expect(freshen(null, seed)).toBe(seed);
  });
});

describe("wishOn", () => {
  it("finds a wish by the shared edition or the work", () => {
    const byEdition = wish({
      work_id: "other",
      store_editions: [{ source: "LIBRO", product_id: "978" }],
    });
    expect(wishOn([byEdition], title(), false)).toBe(byEdition);
    expect(wishOn([wish()], title({ catalog_work_id: "w1" }), false)?.uuid).toBe("u1");
    expect(wishOn([wish()], title(), true)).toBeUndefined();
    expect(wishOn([wish({ status: "closed" })], title({ catalog_work_id: "w1" }), true)).toBe(
      undefined,
    );
  });

  it("counts a wish for another kind of recording only for the whole work", () => {
    const other = wish({ recording: { kind: "dramatisation" } as TitleRequest["recording"] });
    const card = title({ catalog_work_id: "w1" });
    expect(wishOn([other], card, false)).toBeUndefined();
    expect(wishOn([other], card, true)).toBe(other);
  });

  it("drops a wish that is gone", () => {
    expect(withWish(title({ wishlist_uuid: "u1", wish_work_id: "w1" }), undefined)).toMatchObject({
      wishlist_uuid: null,
      wish_work_id: null,
    });
    expect(withWish(title(), wish())).toMatchObject({ wishlist_uuid: "u1", wish_work_id: "w1" });
  });
});

describe("storeOffers", () => {
  const book = {
    title: "Emma",
    asin: "B01",
    store_editions: [
      { source: "libro", product_id: "978" },
      { source: "echo", product_id: "7" },
    ],
  };

  it("adds the stores that have not answered, once each", () => {
    const answered = { source: "libro", product_id: "978", title: "Emma", url: null };
    const offers = storeOffers(book, [answered]);
    // Echo's pages are unknown, so there is nothing to open.
    expect(offers.map((o) => o.source)).toEqual(["libro", "audible"]);
    expect(offers[0]).toBe(answered);
    expect(offers[1]?.url).toBe("https://www.audible.com/pd/B01");
  });

  it("gives no addresses to a patron who may not see store links", () => {
    setPricesVisible(false);
    expect(storeOffers(book, []).map((o) => o.url)).toEqual([null, null]);
    expect(storeLinksOf(work())).toEqual([]);
  });

  it("links a held book's stores that have pages", () => {
    expect(storeLinksOf(work())).toEqual([
      { source: "audible", url: "https://www.audible.com/pd/B01" },
    ]);
  });

  it("links the store of a plugin loaded from a folder", () => {
    const held = work();
    for (const listing of held.editions.flatMap((e) => e.listings)) {
      listing.plugin_key = `path:file:///opt/plugins/${listing.plugin_key}`;
    }
    expect(storeLinksOf(held)).toEqual([
      { source: "audible", url: "https://www.audible.com/pd/B01" },
    ]);
  });
});

it("searches the library by an identifier before the title", () => {
  expect(librarySearchFor({ title: "Emma", asin: "B0-1", isbn: "978" })).toEqual({
    q: "asin:B01",
    byId: true,
  });
  expect(librarySearchFor({ title: "Emma", isbn: "978-0 X" })).toEqual({
    q: "isbn:9780X",
    byId: true,
  });
  expect(librarySearchFor({ title: 'The "E"' })).toEqual({ q: '"The  E"', byId: false });
  expect(librarySearchFor({ title: " " })).toBeNull();
});

it("tries the stored cover first and the mark last", () => {
  expect(
    coversFor({ title: "Emma", library_edition_id: "e1", cover_path: "/api/covers/x" }, 720),
  ).toEqual(["/api/library/editions/e1/cover", "/api/covers/x/720", FALLBACK_COVER]);
  expect(coversFor({ title: "Emma" }, "full")).toEqual([FALLBACK_COVER]);
});

it("offers acquire while something is left to acquire", () => {
  expect(canAcquireMore({ title: "E", acquirable_editions: 1, acquire_status: "acquired" })).toBe(
    true,
  );
  expect(canAcquireMore({ title: "E", acquirable_editions: 0 })).toBe(false);
  expect(canAcquireMore({ title: "E", acquire_status: "error" })).toBe(true);
  expect(canAcquireMore({ title: "E" })).toBe(false);
});

it("joins the queue entry the page was opened from, else the work's only one", () => {
  const recording = { kind: "dramatisation", abridged: false } as const;
  const opened = { work_id: "w1", recording };
  const seed = title({ queue_entry: opened });
  // The stores' fresher card says nothing of the entry; the seed's stays.
  expect(joinedQueueEntry(freshen(seed, title({ queue_entry: null })), [], null)).toEqual(opened);

  const entry = (work_id: string, more = {}) => ({ work_id, ...more }) as GlobalQueueEntry;
  const bare = title({ store_editions: [], sources: [] });
  const queue = [entry("w1", { recording }), entry("w2"), entry("w2", { recording })];
  expect(joinedQueueEntry(bare, queue, "w1")).toEqual(opened);
  // Two recordings are wished for: the address does not say which.
  expect(joinedQueueEntry(bare, queue, "w2")).toBeNull();
  expect(joinedQueueEntry(bare, queue, "w3")).toBeNull();
  // A title with an edition of its own is wished for as shown.
  expect(joinedQueueEntry(title(), queue, "w1")).toBeNull();
  expect(joinedQueueEntry({ ...bare, isbn: "978" }, queue, "w1")).toBeNull();
  expect(joinedQueueEntry(bare, queue, null)).toBeNull();
});
