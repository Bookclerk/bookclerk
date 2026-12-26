import { describe, expect, it } from "vitest";
import type { PersonPage } from "@/lib/api";
import { personSections } from "@/lib/personSections";

/** A page of two English books, a store one, and a Spanish translation. */
const page = {
  held: [
    { id: "two", cover_path: "/two", series_position: "2" },
    { id: "alone", cover_path: "/alone", series_position: null },
  ],
  others: [
    { work_id: "one", cover_path: "/one", series_index: "1" },
    { work_id: "uno", cover_path: "/uno", series_index: "1" },
    { work_id: "saga", cover_path: null, series_index: null },
  ],
  series: [
    { id: "ser-amanecer", name: "Amanecer", work_ids: ["saga"] },
    { id: "ser-red", name: "Red", work_ids: ["one", "two", "uno"] },
  ],
  other_languages: [{ language: "es", work_ids: ["saga", "uno"] }],
} as unknown as PersonPage;

/** Every work of the page, in its order. */
const all = ["two", "alone", "one", "uno", "saga"];

describe("personSections", () => {
  it("lists the viewer's languages first and counts a series without its translations", () => {
    expect(personSections(page, all)).toEqual([
      {
        language: null,
        series: [{ id: "ser-red", name: "Red", books: 2, held: 1, covers: ["/one", "/two"] }],
        workIds: ["two", "alone", "one"],
      },
      {
        language: "es",
        series: [{ id: "ser-amanecer", name: "Amanecer", books: 1, held: 0, covers: [] }],
        workIds: ["uno", "saga"],
      },
    ]);
  });

  it("keeps the parts and tiles that have a chosen book", () => {
    expect(personSections(page, ["alone"])).toEqual([
      { language: null, series: [], workIds: ["alone"] },
    ]);
    const [spanish, ...rest] = personSections(page, ["uno"]);
    expect(rest).toEqual([]);
    expect(spanish).toMatchObject({ language: "es", workIds: ["uno"] });
    // Its one book here is the translation, so the tile counts that alone.
    expect(spanish?.series).toEqual([
      { id: "ser-red", name: "Red", books: 1, held: 0, covers: ["/uno"] },
    ]);
  });

  it("orders series by what the library has, then by size", () => {
    const series = [
      { id: "a", name: "A", work_ids: ["one"] },
      { id: "b", name: "B", work_ids: ["one", "saga"] },
      { id: "c", name: "C", work_ids: ["two"] },
    ];
    const [own] = personSections({ ...page, series, other_languages: [] }, all);
    expect(own?.series.map((s) => s.id)).toEqual(["c", "b", "a"]);
  });

  it("gives an empty page one empty part", () => {
    expect(personSections(page, [])).toEqual([{ language: null, series: [], workIds: [] }]);
  });
});
