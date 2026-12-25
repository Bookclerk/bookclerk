import { expect, it } from "vitest";
import { titleFromWork } from "@/lib/bookNav";
import { bookRouteFor } from "@/lib/bookRoute";

it("starts a held book's page from its Library row", () => {
  const title = titleFromWork({
    id: "w1",
    title: "Emma",
    cover_path: null,
    authors: "Jane Austen",
    series: "Austen",
    series_position: "4",
  });
  expect(title).toMatchObject({ authors: "Jane Austen", series_index: "4" });
  expect(bookRouteFor(title)).toEqual({ work: "w1" });
});
