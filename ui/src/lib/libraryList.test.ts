import { describe, expect, it } from "vitest";
import { traitsOf } from "@/lib/formats";
import { listColumns, sortChoices } from "@/lib/libraryList";

describe("the orders of the Library", () => {
  const orders = (...args: Parameters<typeof sortChoices>) =>
    sortChoices(...args).map((choice) => choice.label);

  it("has every order for audiobooks, and while the formats are unknown", () => {
    expect(orders(["audiobook"], true)).toEqual([
      "For you",
      "Title",
      "Author",
      "Series",
      "Purchase date",
      "Date added",
      "Duration",
    ]);
    expect(orders([], true)).toEqual(orders(["audiobook"], true));
    expect(orders(["ebook", "audiobook"], true)).toEqual(orders(["audiobook"], true));
  });

  it("leaves out what no title has, and a taste nobody has", () => {
    expect(orders(["ebook", "comic"], false)).toEqual([
      "Title",
      "Author",
      "Series",
      "Purchase date",
      "Date added",
    ]);
    expect(orders(["podcast"], false)).toEqual(["Title", "Host", "Purchase date", "Date added"]);
  });
});

describe("the columns of the Library's list", () => {
  it("has one per thing the titles have", () => {
    const count = (...formats: Parameters<typeof traitsOf>[0]) =>
      listColumns(traitsOf(formats)).split(" ").length;
    expect(count("audiobook")).toBe(9);
    expect(count("ebook", "audiobook")).toBe(9);
    expect(count("ebook")).toBe(7);
    expect(count("podcast")).toBe(6);
  });
});
