import { describe, expect, it } from "vitest";
import type { CatalogSearchHit, Recommendation, TitleRequest } from "@/lib/api";
import { wishlistUuidForHit, wishlistUuidForRec, wishMatchesHit } from "@/lib/wishMatch";

/**
 * An open wish with the given parts.
 *
 * @param over - The parts.
 * @returns The wish.
 */
const wish = (over: Partial<TitleRequest>): TitleRequest =>
  ({ uuid: "u1", title: "Other", status: "open", asin: null, isbn: null, ...over }) as TitleRequest;

/**
 * A search row with the given parts.
 *
 * @param over - The parts.
 * @returns The row.
 */
const row = (over: Partial<CatalogSearchHit>): CatalogSearchHit =>
  ({
    title: "Kidnapped",
    work_key: "asin:B1",
    asin: null,
    isbn: null,
    sources: [],
    ...over,
  }) as CatalogSearchHit;

/**
 * A Discover card with the given parts.
 *
 * @param over - The parts.
 * @returns The card.
 */
const card = (over: Partial<Recommendation>): Recommendation =>
  ({ title: "Kidnapped", asin: null, isbn: null, work_id: null, ...over }) as Recommendation;

describe("the wish behind a search row", () => {
  it("matches the edition whatever the recording", () => {
    const named = { recording: "dramatized" as unknown as TitleRequest["recording"] };
    expect(wishMatchesHit(wish({ asin: "b1", ...named }), row({ asin: "B1" }))).toBe(true);
    expect(
      wishMatchesHit(wish({ isbn: "978-0-306-40615-7", ...named }), row({ isbn: "9780306406157" })),
    ).toBe(true);
    const store_editions = [{ source: "libro", product_id: "x1" }];
    expect(
      wishMatchesHit(
        wish({ store_editions: [{ source: "libro", product_id: "X1" }], ...named }),
        row({ store_editions }),
      ),
    ).toBe(true);
  });

  it("matches a wish for any recording by title, and one for a kind not", () => {
    expect(wishMatchesHit(wish({ title: " kidnapped" }), row({}))).toBe(true);
    const named = { recording: "dramatized" as unknown as TitleRequest["recording"] };
    expect(wishMatchesHit(wish({ title: "Kidnapped", ...named }), row({}))).toBe(false);
  });

  it("tells books of one title apart by their authors", () => {
    const home = (authors: string | null) => wish({ title: "Home", authors });
    const by = (authors: string | null) => row({ title: "Home", authors });
    expect(wishMatchesHit(home("Toni Morrison"), by("Marilynne Robinson"))).toBe(false);
    expect(wishMatchesHit(home("Toni Morrison"), by("Morrison, Toni"))).toBe(true);
    expect(wishMatchesHit(home("J.R.R. Tolkien"), by("J. R. R. Tolkien, A. Editor"))).toBe(true);
    expect(wishMatchesHit(home(null), by("Marilynne Robinson"))).toBe(true);
    const list = [home("Toni Morrison")];
    const other = card({ title: "Home", authors: "Marilynne Robinson" });
    expect(wishlistUuidForRec(list, other)).toBeNull();
  });

  it("tells authors of one last name apart, also under a key made from the title", () => {
    const key = "soft:home";
    const mine = wish({ title: "Home", authors: "Toni Morrison", work_key: key });
    const by = (authors: string) => ({ title: "Home", authors, work_key: key });
    for (const [authors, same] of [
      ["Jane Morrison", false],
      ["Marilynne Robinson", false],
      ["T. Morrison", true],
      ["Morrison", true],
    ] as const) {
      expect(wishMatchesHit(mine, row(by(authors)))).toBe(same);
      expect(wishlistUuidForRec([mine], card(by(authors)))).toBe(same ? "u1" : null);
    }
    const isbn = wish({ title: "Home", authors: "Toni Morrison", work_key: "isbn:1" });
    expect(wishMatchesHit(isbn, row({ ...by("A. Nother"), work_key: "isbn:1" }))).toBe(true);
  });

  it("is an open one", () => {
    const closed = wish({ title: "Kidnapped", status: "done" as TitleRequest["status"] });
    expect(wishlistUuidForHit([closed], row({}))).toBeNull();
    expect(
      wishlistUuidForHit([closed, wish({ uuid: "u2", asin: "B1" })], row({ asin: "B1" })),
    ).toBe("u2");
  });
});

describe("the wish behind a card", () => {
  it("is the card's own while that is open, else the first that matches", () => {
    const wishes = [
      wish({ uuid: "a", title: "Kidnapped" }),
      wish({ uuid: "b", title: "kidnapped" }),
    ];
    expect(wishlistUuidForRec(wishes, card({ request_uuid: "b" }))).toBe("b");
    expect(wishlistUuidForRec(wishes, card({ request_uuid: "gone" }))).toBe("a");
    expect(wishlistUuidForRec([], card({ request_uuid: "b" }))).toBeNull();
  });
});
