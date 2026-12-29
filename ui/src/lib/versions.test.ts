import { describe, expect, it } from "vitest";
import type { Edition, WorkDetail } from "@/lib/api";
import { bookDetail } from "@/lib/bookDetail";
import type { CatalogTitle } from "@/lib/catalogTitle";
import {
  bookFormats,
  editionsIn,
  foldLanguages,
  formatOfTitle,
  languagesOf,
  openingFormat,
  versionsOf,
  workIn,
} from "@/lib/versions";

/**
 * An edition nobody holds, sold as product `p-<id>`.
 *
 * @param id - Its id.
 * @param over - Fields to override.
 * @returns The edition.
 */
function edition(id: string, over: Partial<Edition> = {}): Edition {
  return {
    id,
    work_id: "w",
    expression_id: `x-${id}`,
    expression_kind: "narration",
    language: "en",
    abridgement: "unabridged",
    media_kind: "audio",
    format: "audiobook",
    narrators: ["Ann Lee"],
    publisher: "Echo Audio",
    title: "Dracula",
    subtitle: null,
    published_at: "2019-01-01",
    duration_minutes: 900,
    cover_path: null,
    acquire_status: "not_acquired",
    listings: [
      {
        id: `l-${id}`,
        plugin_key: "echo",
        marketplace: "us",
        product_id: `p-${id}`,
        url: null,
        holdings: [],
      },
    ],
    ...over,
  };
}

/**
 * An eBook edition; see {@link edition}.
 *
 * @param id - Its id.
 * @param over - Fields to override.
 * @returns The edition.
 */
const ebook = (id: string, over: Partial<Edition> = {}) =>
  edition(id, {
    expression_kind: "text",
    media_kind: "ebook",
    format: "ebook",
    narrators: [],
    publisher: "Quill",
    duration_minutes: null,
    ...over,
  });

/**
 * A work of these editions.
 *
 * @param editions - The editions.
 * @returns The work.
 */
const work = (...editions: Edition[]) =>
  ({
    id: "w",
    kind: "book",
    title: "Dracula",
    description: "A count.",
    authors: ["Bram Stoker"],
    series: null,
    series_position: null,
    editions,
  }) as WorkDetail;

/**
 * A store's title of one edition.
 *
 * @param id - The edition.
 * @returns The title.
 */
const titleOf = (id: string): CatalogTitle => ({
  work_key: "",
  title: "Dracula",
  authors: "Bram Stoker",
  narrators: "Ann Lee",
  series: null,
  series_index: null,
  asin: null,
  isbn: null,
  cover_url: null,
  cover_path: null,
  length_minutes: 900,
  store_editions: [{ source: "echo", product_id: `p-${id}` }],
  sources: ["echo"],
});

describe("a book's formats", () => {
  it("lists each with its length and whether the library has it", () => {
    const w = work(
      ebook("e", { acquire_status: "acquired" }),
      edition("a"),
      edition("b", { duration_minutes: 850, acquire_status: "acquired" }),
    );
    expect(bookFormats(w)).toEqual([
      { format: "audiobook", held: true, acquired: true, minutes: 850, versions: 1 },
      { format: "ebook", held: true, acquired: true, minutes: null, versions: 1 },
    ]);
    expect(editionsIn(w, "audiobook").map((e) => e.id)).toEqual(["b", "a"]);
    expect(workIn(w, "ebook").editions.map((e) => e.id)).toEqual(["e"]);
    expect(workIn(w, null)).toBe(w);
  });

  it("opens in the one asked for, the product's, the library's, then the first", () => {
    const w = work(edition("a"), ebook("e", { acquire_status: "acquired" }));
    expect(openingFormat(w, "audiobook")).toBe("audiobook");
    expect(openingFormat(w, "comic")).toBe("ebook");
    expect(openingFormat(w, null, { source: "echo", product_id: "p-a" })).toBe("audiobook");
    expect(openingFormat(w, null)).toBe("ebook");
    expect(openingFormat(work(edition("a"), ebook("e")), null)).toBe("audiobook");
    expect(openingFormat(work(), null)).toBeNull();
  });

  it("knows which format a store's title is of", () => {
    const w = work(
      edition("a"),
      ebook("e", { identifiers: [{ scheme: "isbn", value: "9780000000002", marketplace: "" }] }),
    );
    expect(formatOfTitle(w, titleOf("e"))).toBe("ebook");
    expect(formatOfTitle(w, { asin: null, isbn: "9780000000002", store_editions: [] })).toBe(
      "ebook",
    );
    expect(formatOfTitle(w, titleOf("gone"))).toBe("audiobook");
    expect(formatOfTitle(w, null)).toBe("audiobook");
    expect(formatOfTitle(work(), null)).toBeNull();
  });

  it("tells apart two stores' products with the same id", () => {
    const at = (id: string, over: Partial<Edition["listings"][number]>) =>
      edition(id).listings.map((l) => ({ ...l, product_id: "42", ...over }));
    const w = work(
      ebook("e", { listings: at("e", { plugin_key: "path:/pages", store: "pages" }) }),
      edition("a", { listings: at("a", {}) }),
    );
    const sold = (source: string) => ({ source, product_id: "42" });
    const titled = (source: string) => ({ asin: null, isbn: null, store_editions: [sold(source)] });
    expect(formatOfTitle(w, titled("echo"))).toBe("audiobook");
    expect(formatOfTitle(w, titled("pages"))).toBe("ebook");
    expect(openingFormat(w, null, sold("echo"))).toBe("audiobook");
    expect(openingFormat(w, null, sold("pages"))).toBe("ebook");
  });
});

describe("a format's versions", () => {
  it("joins editions a patron could not tell apart, and parts the rest", () => {
    const versions = versionsOf(
      work(
        edition("a"),
        edition("reissue", { narrators: ["ann lee "], abridgement: "unknown" }),
        edition("short", { abridgement: "abridged" }),
        edition("cast", { expression_kind: "dramatisation", narrators: [] }),
        edition("de", { language: "de", acquire_status: "acquired" }),
      ),
      "audiobook",
    );
    expect(versions.map((v) => [v.name, v.about, v.editions.map((e) => e.id)])).toEqual([
      ["Read by Ann Lee", ["Unabridged", "German"], ["de"]],
      ["Read by Ann Lee", ["Unabridged", "English"], ["a", "reissue"]],
      ["Read by Ann Lee", ["Abridged", "English"], ["short"]],
      ["Full cast, dramatized", ["Unabridged", "English"], ["cast"]],
    ]);
  });

  it("keeps recordings with no reader named apart", () => {
    const nobody = { narrators: [] };
    expect(versionsOf(work(edition("a", nobody), edition("b", nobody)), "audiobook")).toHaveLength(
      2,
    );
    expect(versionsOf(work(ebook("a"), ebook("b")), "ebook")).toHaveLength(1);
  });

  it("counts a long cast", () => {
    const narrators = ["A", "B", "C", "D", "E"];
    expect(versionsOf(work(edition("a", { narrators })), "audiobook")[0]?.name).toBe(
      "Read by A, B, C and 2 more",
    );
  });

  it("folds other languages, unless the library has them", () => {
    const versions = versionsOf(
      work(
        edition("a", { acquire_status: "acquired" }),
        edition("fr", { language: "fr", acquire_status: "acquired" }),
        edition("de", { language: "de" }),
        edition("es", { language: "es" }),
        edition("what", { language: null }),
      ),
      "audiobook",
    );
    const { shown, folded } = foldLanguages(versions);
    expect(shown.map((v) => v.language)).toEqual(["en", "fr", null]);
    expect(languagesOf(folded)).toBe("German and Spanish");
    expect(languagesOf(folded.slice(0, 1))).toBe("German");
    expect(languagesOf([])).toBe("");
  });
});

describe("a book page in one format", () => {
  const bought = edition("a", { acquire_status: "acquired" });
  bought.listings[0]!.holdings = [
    {
      id: "h",
      holder: { kind: "account", plugin_key: "echo", account_id: "me" },
      entitlement: "purchase",
      purchased_at: null,
      added_at: "2026-01-01T00:00:00Z",
    },
  ];
  const held = work(bought, ebook("e"));
  const page = { title: titleOf("a"), meta: null, recording: false, commerce: true };

  it("says of another format only what is of it", () => {
    const detail = bookDetail({ ...page, work: held, format: "ebook" });
    expect(detail).toMatchObject({
      format: "ebook",
      title: "Dracula",
      publisher: "Quill",
      narrators: null,
      length_minutes: null,
      showCommerce: false,
      store_editions: [{ source: "echo", product_id: "p-e" }],
    });
    // Nothing of it is held: no state of acquiring it.
    expect(detail?.acquire_status).toBeUndefined();
    expect(detail?.library_edition_id).toBeUndefined();
  });

  it("keeps the store's prices for the format the store sells", () => {
    expect(bookDetail({ ...page, work: held, format: "audiobook" })).toMatchObject({
      format: "audiobook",
      narrators: "Ann Lee",
      publisher: "Echo Audio",
      length_minutes: 900,
      acquire_status: "acquired",
      showCommerce: true,
    });
  });

  it("shows the formats of a book the library does not hold", () => {
    const known = work(edition("a"), ebook("e"));
    const detail = bookDetail({ ...page, work: null, known, format: "ebook" });
    expect(detail).toMatchObject({ format: "ebook", publisher: "Quill" });
    expect(detail?.work_id).toBeUndefined();
    expect(detail?.acquire_status).toBeUndefined();
  });
});
