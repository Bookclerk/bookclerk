import { describe, expect, it } from "vitest";
import type { CatalogSearchHit, PurchaseHint } from "@/lib/api";
import { catalogTitleFromHit, formatShelfBestPrice, type CatalogTitle } from "@/lib/catalogTitle";
import {
  countChoice,
  hasStars,
  heldWorks,
  inRuntime,
  joinHits,
  cheapestHint,
  mergePrices,
  nameChoices,
  priceColumns,
  rankNamedPages,
  resolvedChoices,
  resultCountText,
  showsTitle,
  soldAtText,
  sortHasDirection,
  storeFilterCount,
  storePrice,
  storeSearchRequest,
  STORE_SORT_OPTIONS,
  titleStores,
  unansweredText,
  USUAL_SEARCH_DEFAULTS,
} from "@/lib/storeSearch";
import { newStoreSearch, type StoreSearchAddress } from "@/lib/storeSearchAddress";

/**
 * A search hit with the given parts.
 *
 * @param over - The parts that differ from an empty hit.
 * @returns The hit.
 */
function hit(over: Partial<CatalogSearchHit>): CatalogSearchHit {
  return {
    work_key: over.title ?? "k",
    title: "Kidnapped",
    authors: null,
    narrators: null,
    series: null,
    asin: null,
    isbn: null,
    store_editions: [],
    sources: [],
    ...over,
  };
}

/**
 * A result with the given parts.
 *
 * @param over - The parts of its hit.
 * @returns The result.
 */
const title = (over: Partial<CatalogSearchHit>): CatalogTitle => catalogTitleFromHit(hit(over));

/**
 * A search for `sea` with the given filters.
 *
 * @param over - The filters.
 * @returns The search.
 */
const search = (over: Partial<StoreSearchAddress> = {}): StoreSearchAddress => ({
  ...newStoreSearch("sea"),
  ...over,
});

/**
 * A store's offer.
 *
 * @param source - The store.
 * @param cents - Its price, or `null` for a link without one.
 * @returns The offer.
 */
function hint(source: string, cents: number | null): PurchaseHint {
  return {
    source,
    product_id: source,
    title: null,
    url: `https://${source}.example/`,
    price_cents: cents,
    price_label: cents === null ? null : `$${(cents / 100).toFixed(2)}`,
  };
}

const POOL = [
  title({
    title: "Kidnapped",
    authors: "Robert Louis Stevenson",
    genres: "Adventure; Classics",
    series: "King & Maxwell",
    sources: ["libro", "chirp"],
    rating_overall: 4.5,
    length_minutes: 520,
  }),
  title({
    title: "Treasure Island",
    authors: "Robert Louis Stevenson",
    genres: "Adventure",
    series: "King and Maxwell",
    sources: ["Libro"],
    rating_overall: 3.2,
    length_minutes: 340,
    in_library: "this_edition",
    library_work_id: "w1",
  }),
  title({
    title: "Moby-Dick",
    authors: "Herman Melville",
    narrators: "Virtual Voice",
    genres: "Classics",
    sources: ["audible"],
    length_minutes: 1460,
  }),
];

describe("what the server is asked", () => {
  it("follows the preferences where nothing was chosen", () => {
    const defaults = {
      discover_sort: "rating" as const,
      discover_sort_dir: "asc" as const,
      discover_language: "de",
      discover_excluded_sources: ["chirp"],
    };
    expect(storeSearchRequest(search(), defaults).options).toMatchObject({
      sort: "rating",
      sort_dir: "asc",
      filters: { languages: ["de"], exclude_sources: ["chirp"] },
    });
    expect(resolvedChoices(search({ sort: "title" }), defaults).dir).toBe("asc");
    expect(resolvedChoices(search({ sort: "price" }), defaults).dir).toBe("desc");
    expect(resolvedChoices(search({ sort: "price", dir: "asc" }), defaults).dir).toBe("asc");
  });

  it("lets stores picked for a search win over the ones left out", () => {
    const defaults = { ...USUAL_SEARCH_DEFAULTS, discover_excluded_sources: ["chirp"] };
    const { filters } = storeSearchRequest(search({ stores: ["chirp"] }), defaults).options;
    expect(filters.sources).toEqual(["chirp"]);
    expect(filters.exclude_sources).toBeUndefined();
  });

  it("asks for the lowest rating and the span of the runtimes", () => {
    const { filters } = storeSearchRequest(
      search({ ratings: [4, 3], runtimes: ["under6", "12to20"] }),
      USUAL_SEARCH_DEFAULTS,
    ).options;
    expect(filters).toMatchObject({ min_rating: 3, max_length_minutes: 1200 });
    expect(filters.min_length_minutes).toBeUndefined();
    const long = storeSearchRequest(search({ runtimes: ["over20"] }), USUAL_SEARCH_DEFAULTS);
    expect(long.options.filters).toMatchObject({ min_length_minutes: 1201 });
    expect(long.options.filters.max_length_minutes).toBeUndefined();
  });
});

describe("the match with the viewer's taste", () => {
  it("orders by it, best first only", () => {
    expect(STORE_SORT_OPTIONS.slice(0, 2).map((option) => option.value)).toEqual([
      "relevance",
      "for_you",
    ]);
    expect(sortHasDirection("for_you")).toBe(false);
    expect(sortHasDirection("price")).toBe(true);
    const asked = storeSearchRequest(search({ sort: "for_you" }), {
      ...USUAL_SEARCH_DEFAULTS,
      discover_sort_dir: "asc",
    });
    expect(asked.options).toMatchObject({ sort: "for_you", sort_dir: "desc" });
  });

  it("filters by the lowest one picked", () => {
    const least = (matches: ("80" | "60")[]) =>
      storeSearchRequest(search({ matches }), USUAL_SEARCH_DEFAULTS).options.filters.min_match;
    expect(least([])).toBeUndefined();
    expect(least(["80"])).toBe("80");
    expect(least(["80", "60"])).toBe("60");
  });

  it("narrows the counts of the other parts, and an unknown one counts nowhere", () => {
    const pool = [title({ taste_match: 85 }), title({ taste_match: 65 }), title({})];
    const count = (state: StoreSearchAddress) => countChoice(pool, state, "show", () => true);
    expect(count(search())).toBe(3);
    expect(count(search({ matches: ["60"] }))).toBe(2);
    expect(count(search({ matches: ["80"] }))).toBe(1);
  });
});

describe("what the page leaves out itself", () => {
  it("hides owned books when asked", () => {
    expect(POOL.map((t) => showsTitle(t, search()))).toEqual([true, true, true]);
    expect(POOL.map((t) => showsTitle(t, search({ hideOwned: true })))).toEqual([
      true,
      false,
      true,
    ]);
  });

  it("hides lengths between two runtimes, and unknown ones", () => {
    const picked = search({ runtimes: ["under6", "over20"] });
    expect(POOL.map((t) => showsTitle(t, picked))).toEqual([false, true, true]);
    expect(inRuntime(title({}), "under6")).toBe(false);
  });
});

describe("the choices of the filters", () => {
  it("counts each name once per book, commonest first", () => {
    expect(nameChoices(POOL, search({ hideVirtualVoice: false }), "genres")).toEqual([
      { value: "Adventure", label: "Adventure", works: 2 },
      { value: "Classics", label: "Classics", works: 2 },
    ]);
  });

  it("counts what the other parts let through, not its own", () => {
    const picked = search({ genres: ["Classics"], hideOwned: true });
    expect(nameChoices(POOL, picked, "genres").map((c) => c.works)).toEqual([1, 1]);
    expect(nameChoices(POOL, picked, "authors")).toEqual([
      { value: "Robert Louis Stevenson", label: "Robert Louis Stevenson", works: 1 },
      { value: "Herman Melville", label: "Herman Melville", works: 0 },
    ]);
  });

  it("joins the spellings of a series and keeps a picked name no result has", () => {
    const picked = search({ series: ["king and maxwell"], authors: ["Homer"] });
    expect(nameChoices(POOL, picked, "series")).toEqual([
      { value: "king and maxwell", label: "King & Maxwell", works: 0 },
    ]);
    expect(nameChoices(POOL, search({ authors: ["Homer"] }), "authors")[0]).toEqual({
      value: "Homer",
      label: "Homer",
      works: 0,
    });
  });

  it("counts the fixed choices the same way", () => {
    const owned = (t: CatalogTitle) => Boolean(t.in_library);
    expect(countChoice(POOL, search({ hideOwned: true }), "show", owned)).toBe(1);
    expect(countChoice(POOL, search({ ratings: [4] }), "show", owned)).toBe(0);
    const libro = (t: CatalogTitle) => titleStores(t).includes("libro");
    expect(countChoice(POOL, search({ stores: ["chirp"] }), "stores", libro)).toBe(2);
    expect(countChoice(POOL, search({ stores: ["chirp"] }), "ratings", () => true)).toBe(1);
  });

  it("counts the filters that are on", () => {
    expect(storeFilterCount(search())).toBe(0);
    expect(
      storeFilterCount(search({ hideVirtualVoice: false, hideOwned: true, genres: ["a", "b"] })),
    ).toBe(4);
  });
});

describe("the words over the results", () => {
  it("counts a book without a rating wherever it is shown", () => {
    const unrated = [title({ rating_overall: null, authors: "Ann Author" })];
    expect(countChoice(unrated, search({ ratings: [4] }), "authors", () => true)).toBe(1);
    expect(hasStars(title({ rating_overall: 3.9 }), 4)).toBe(false);
  });

  it("counts results and stores", () => {
    expect(resultCountText(POOL, false)).toBe("3 results at 3 stores");
    expect(resultCountText(POOL.slice(2), false)).toBe("1 result at 1 store");
    expect(resultCountText(POOL.slice(2), true)).toBe("1+ results at 1 store");
    expect(resultCountText([], false)).toBe("0 results");
  });

  it("names the stores of a book without a price", () => {
    expect(soldAtText(title({}))).toBeNull();
    expect(soldAtText(POOL[1]!)).toBe("At Libro.fm");
    expect(soldAtText(title({ sources: ["audible", "libro", "chirp"] }))).toBe(
      "At Audible, Libro.fm and Chirp",
    );
  });
});

describe("the price table", () => {
  const prices = {
    hints: [hint("libro", 1099), hint("chirp", 399), hint("audible", null)],
    best: hint("chirp", 399),
    loading: false,
  };

  it("marks the best price", () => {
    expect(storePrice(POOL[0]!, "libro", prices)).toMatchObject({ label: "$10.99", best: false });
    expect(storePrice(POOL[0]!, "Chirp", prices)).toMatchObject({ label: "$3.99", best: true });
  });

  it("shows a member price only to someone with an account at the store", () => {
    const dual = {
      ...hint("libro", 2000),
      member_price_label: "$10.00",
      list_price_label: "$20.00",
    };
    const offers = { ...prices, hints: [dual] };
    expect(storePrice(POOL[0]!, "libro", offers)).toMatchObject({ label: "$20.00" });
    const joined = { ...offers, member_stores: ["libro"] };
    expect(storePrice(POOL[0]!, "libro", joined)).toMatchObject({ label: "$10.00" });

    const only = { ...dual, price_label: "$10.00", list_price_label: null };
    expect(storePrice(POOL[0]!, "libro", { ...offers, hints: [only] }).kind).toBe("listed");
    expect(storePrice(POOL[0]!, "libro", { ...joined, hints: [only] })).toMatchObject({
      label: "$10.00",
    });
    const usual = { ...only, price_label: "$15.00" };
    expect(storePrice(POOL[0]!, "libro", { ...offers, hints: [usual] })).toMatchObject({
      label: "$15.00",
    });
  });

  it("tells unpriced, awaited and unsold apart", () => {
    expect(storePrice(POOL[0]!, "audible", prices)).toEqual({
      kind: "listed",
      url: "https://audible.example/",
    });
    expect(storePrice(POOL[0]!, "graphicaudio", prices)).toEqual({ kind: "absent" });
    expect(storePrice(POOL[0]!, "graphicaudio", { ...prices, loading: true })).toEqual({
      kind: "waiting",
    });
  });

  it("has a column for each store with results, or the picked ones", () => {
    const enabled = ["Chirp", "audible", "graphicaudio"];
    expect(priceColumns(POOL, enabled, search())).toEqual(["chirp", "audible", "libro"]);
    expect(priceColumns(POOL, enabled, search({ stores: ["libro"] }))).toEqual(["libro"]);
  });

  it("has a column for a store only a price lookup found", () => {
    const enabled = ["Chirp", "audible", "graphicaudio"];
    const offered = new Map([
      [POOL[0]!.work_key, ["audible", "graphicaudio"]],
      ["gone", ["echo"]],
    ]);
    expect(priceColumns(POOL, enabled, search(), offered)).toEqual([
      "chirp",
      "audible",
      "graphicaudio",
      "libro",
    ]);
    expect(priceColumns(POOL, enabled, search({ stores: ["libro"] }), offered)).toEqual(["libro"]);
  });

  it("keeps prices an unfinished answer lacks, and takes a finished one", () => {
    const shown = { hints: [hint("chirp", 399)], best: hint("chirp", 399) };
    const links = { hints: [hint("libro", null)], best: hint("libro", null) };
    const late = { incomplete: true, unanswered: ["chirp", "libro"] };
    expect(mergePrices(shown, { ...links, ...late })).toMatchObject({
      hints: [hint("chirp", 399), hint("libro", null)],
      best: hint("chirp", 399),
    });
    expect(mergePrices(shown, links)).toEqual(links);
    expect(mergePrices(links, { ...shown, ...late }).best).toEqual(hint("chirp", 399));
    expect(mergePrices(links, { hints: [], best: null, ...late })).toMatchObject(links);
    // Every store answered; only the server's own check is unfinished.
    expect(mergePrices(shown, { ...links, incomplete: true })).toEqual(links);
  });

  it("takes the cheaper offer of a store that answered late", () => {
    const audible = hint("audible", 2025);
    const chirp = hint("chirp", 1499);
    const first = mergePrices(
      { hints: [audible], best: audible },
      { hints: [audible], best: audible, incomplete: true, unanswered: ["Chirp"] },
    );
    expect(first.best).toEqual(audible);
    expect(first.unanswered).toEqual(["chirp"]);
    // Another store is still silent, which no longer hides the lower price.
    const second = mergePrices(first, {
      hints: [chirp],
      best: chirp,
      incomplete: true,
      unanswered: ["audible"],
    });
    expect(second.best).toEqual(chirp);
    expect(second.hints).toEqual([chirp, audible]);
    // A store that answered without an offer does not sell it any more.
    const third = mergePrices(second, {
      hints: [chirp],
      best: chirp,
      incomplete: true,
      unanswered: ["libro"],
    });
    expect(third.hints).toEqual([chirp]);
  });

  it("starts from the cheapest offer a title came with", () => {
    const hints = [hint("audible", null), hint("libro", 1799), hint("chirp", 1499)];
    expect(cheapestHint(hints)?.source).toBe("chirp");
    expect(cheapestHint([])).toBeNull();
  });

  it("waits only for the stores that have not answered", () => {
    const prices = { hints: [], best: null, unanswered: ["audible"] };
    const sold = (store: string, loading: boolean) =>
      storePrice(title({}), store, { ...prices, loading }).kind;
    expect(sold("audible", true)).toBe("waiting");
    expect(sold("chirp", true)).toBe("absent");
    expect(sold("audible", false)).toBe("silent");
  });

  it("names the stores that did not answer a search", () => {
    expect(unansweredText([])).toBeNull();
    expect(unansweredText(["graphicaudio"])).toBe("GraphicAudio did not answer.");
    expect(unansweredText(["chirp", "libro"])).toBe("Chirp and Libro.fm did not answer.");
  });

  it("keeps the member price of a store an unfinished answer leaves out", () => {
    const libro = {
      ...hint("libro", 1499),
      list_price_label: "$20.00",
      member_price_label: "$14.99",
    };
    const shown = { hints: [libro], best: libro, member_stores: ["libro"] };
    const late = {
      hints: [hint("chirp", 399)],
      best: hint("chirp", 399),
      member_stores: ["chirp"],
      incomplete: true,
      unanswered: ["libro"],
    };
    const merged = { ...mergePrices(shown, late), loading: false };
    expect(storePrice(POOL[0]!, "libro", merged)).toMatchObject({ label: "$14.99" });
    expect(
      mergePrices(shown, { ...late, unanswered: undefined, incomplete: false }).member_stores,
    ).toEqual(["chirp"]);
    // An answer with the store that names no account there ends it.
    const left = mergePrices(shown, {
      hints: [hint("libro", null)],
      best: null,
      incomplete: true,
      unanswered: ["libro"],
    });
    expect(storePrice(POOL[0]!, "libro", { ...left, loading: false })).toMatchObject({
      label: "$20.00",
    });
    // So does the best offer: at the price anyone pays, or another store's.
    expect(formatShelfBestPrice(left.best!)).toBe("$20.00");
    const both = {
      hints: [{ ...libro, list_price_cents: 2000 }, hint("chirp", 1799)],
      best: libro,
      member_stores: ["libro"],
    };
    const unlinked = mergePrices(both, {
      hints: [hint("libro", 2000)],
      best: hint("libro", 2000),
      incomplete: true,
      unanswered: ["chirp"],
    });
    expect(unlinked.best?.source).toBe("chirp");
  });
});

describe("the pages the results lead to", () => {
  it("puts the ones the text names first, then the commonest", () => {
    const pages = [
      { kind: "authors" as const, id: "a2", name: "Herman Melville" },
      { kind: "authors" as const, id: "a1", name: "Robert Louis Stevenson" },
      { kind: "series" as const, id: "s1", name: "The Sea Wolves" },
      { kind: "authors" as const, id: "a1", name: "Robert Louis Stevenson" },
      { kind: "authors" as const, id: "a3", name: "Homer" },
    ];
    expect(rankNamedPages(pages, POOL, "sea").map((page) => page.id)).toEqual(["s1", "a1", "a2"]);
  });

  it("reads them from the books the library holds", () => {
    expect(heldWorks([...POOL, POOL[1]!])).toEqual(["w1"]);
  });
});

describe("joining pages of results", () => {
  it("adds only what is new", () => {
    const [a, b] = [hit({ title: "a" }), hit({ title: "b" })];
    expect(joinHits([a], [b, a, b])).toEqual([a, b]);
  });
});
