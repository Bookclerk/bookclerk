import { expect, test } from "vitest";
import type { Recommendation, TitleRequest } from "@/lib/api";
import { closestToTaste } from "./storeTaste";

function rec(key: string, match?: number, more: Partial<Recommendation> = {}): Recommendation {
  return {
    work_id: null,
    title: key,
    authors: null,
    narrators: null,
    series: null,
    series_index: null,
    asin: null,
    isbn: null,
    score: 0,
    reasons: [],
    purchase_hints: [],
    from_request: false,
    request_uuid: null,
    candidate_source: null,
    candidate_product_id: null,
    work_key: key,
    taste_match: match,
    ...more,
  };
}

function shelf(...items: Recommendation[]) {
  return { id: "s", title: "S", subtitle: null, items };
}

function wish(uuid: string, more: Partial<TitleRequest>): TitleRequest {
  return { uuid, status: "open", title: "", ...more } as TitleRequest;
}

test("the best matches come first, each book once", () => {
  const feed = { shelves: [shelf(rec("a", 61), rec("b", 90)), shelf(rec("b", 90), rec("c", 75))] };
  expect(closestToTaste(feed, [], 2).map((f) => [f.title.work_key, f.match])).toEqual([
    ["b", 90],
    ["c", 75],
  ]);
});

test("a book without a known match, and one somebody wished for, stay out", () => {
  const feed = { shelves: [shelf(rec("a"), rec("b", 90, { from_request: true }), rec("c", 0))] };
  expect(closestToTaste(feed, [], 9).map((f) => f.title.work_key)).toEqual(["c"]);
});

test("a book knows the reader's open wish for any recording of it", () => {
  const feed = {
    shelves: [shelf(rec("a", 9, { request_uuid: "gone" }), rec("b", 8), rec("c", 7), rec("d", 6))],
  };
  const wishes = [
    wish("wb", { work_key: "b" }),
    wish("wc", { work_key: "c", recording: { kind: "dramatisation" } as never }),
    wish("wd", { work_key: "d", status: "fulfilled" as never }),
  ];
  expect(closestToTaste(feed, wishes, 9).map((f) => f.title.wishlist_uuid)).toEqual([
    null,
    "wb",
    null,
    null,
  ]);
});
