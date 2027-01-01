import assert from "node:assert/strict";
import { describe, it } from "vitest";

import type { BookDetails } from "./catalog.ts";
import type { Offer } from "./frames.ts";
import { type Access, editionOf, pricingMessage, storeAccess } from "./render-offers.ts";

/** An older hardcover whose ISBN returned a 404 at the previous storefront. */
const SPACE_TRAVEL: BookDetails = {
  audio: false,
  description: "",
  series: "Library of Our World",
  genres: ["Space travelers"],
  editions: [{ format: "print", isbn: "9780808610410" }],
};

/** The recorded CD, ebook and print edition of the same work. */
const RED_RISING: BookDetails = {
  audio: true,
  description: "",
  series: "Red Rising",
  genres: [],
  editions: [
    { format: "print", isbn: "9780345539809" },
    { format: "ebook", isbn: "9780345539793" },
    { format: "audio", asin: "1664411429", isbn: "9781664411425" },
  ],
};

/** An exact connected quote for a recording. */
const MEMBER: Offer = {
  audience: "member",
  amount: 499,
  currency: "USD",
  store: "Shop",
  url: "https://shop.example.org/book",
};

/** Shown labels and actual URLs, grouped exactly as sent to Discord. */
function buttons(access: Access) {
  assert.ok(access.rows.length <= 4);
  return access.rows.map((row) => {
    assert.ok(row.components.length <= 5 && row.components.length > 0);
    return row.components.map((link) => {
      assert.ok(link.type === 2 && link.style === 5);
      assert.ok(link.label.length <= 80);
      assert.equal(new URL(link.url).protocol, "https:");
      return [link.label, link.url];
    });
  });
}

describe("unpriced edition searches", () => {
  it("routes the catalog's Red Rising recording and Turtleback printing to separate stores", () => {
    const access = storeAccess({
      ...RED_RISING,
      formats: ["audio", "print"],
      editions: [
        { format: "audio", isbn: "9781664411425" },
        { format: "print", isbn: "9780606394604" },
      ],
    });
    assert.deepEqual(buttons(access), [
      [["Audio · Search Downpour", "https://downpour.com/search?q=9781664411425"]],
      [
        [
          "Print · Search ThriftBooks",
          "https://www.thriftbooks.com/browse/?b.search=9780606394604",
        ],
      ],
    ]);
  });

  it("offers an ISBN search for Space Travel without claiming price or stock", () => {
    const access = storeAccess(SPACE_TRAVEL);
    assert.deepEqual(access.lines, []);
    assert.deepEqual(buttons(access), [
      [
        [
          "Print · Search ThriftBooks",
          "https://www.thriftbooks.com/browse/?b.search=9780808610410",
        ],
      ],
    ]);
  });

  it("offers all formats in separate rows and never sends a physical CD identifier to Audible", () => {
    assert.deepEqual(buttons(storeAccess(RED_RISING)), [
      [
        ["Audio · Search Downpour", "https://downpour.com/search?q=9781664411425"],
        [
          "Audio · Search ThriftBooks",
          "https://www.thriftbooks.com/browse/?b.search=9781664411425",
        ],
      ],
      [
        [
          "Ebook · Search Google Play",
          "https://play.google.com/store/search?q=9780345539793&c=books",
        ],
      ],
      [
        [
          "Print · Search ThriftBooks",
          "https://www.thriftbooks.com/browse/?b.search=9780345539809",
        ],
      ],
    ]);
  });

  it("offers ASIN destinations only for confirmed formats and never appends tracking", () => {
    const audio = { format: "audio" as const, asin: "B00I2VWW5U", isbn: "9781470380281" };
    const ebook = { format: "ebook" as const, asin: "B00BOOK001" };
    const details = { ...RED_RISING, editions: [audio, ebook] };
    assert.deepEqual(buttons(storeAccess(details)), [
      [
        ["Audio · Audible", "https://www.audible.com/pd/B00I2VWW5U"],
        ["Audio · Search Downpour", "https://downpour.com/search?q=9781470380281"],
      ],
      [["Ebook · Amazon", "https://www.amazon.com/dp/B00BOOK001"]],
    ]);
    for (const asin of ["1664411429", "BAD?tag=xx", "B00I2VWW5U?tag=x", "WRONG00001"])
      assert.deepEqual(storeAccess({ ...details, editions: [{ format: "audio", asin }] }).rows, []);
    assert.deepEqual(
      storeAccess({ ...SPACE_TRAVEL, editions: [], asin: audio.asin, isbn: audio.isbn }).rows,
      [],
    );
  });

  it("offers a plain ISBN search when no format was supplied but never uses it for pricing", () => {
    const unknown = {
      audio: false,
      description: "",
      genres: [],
      series: "",
      unspecified: { isbn: "9781473642409", imprint: "English" },
    };
    assert.equal(editionOf(unknown, undefined).isbn, undefined);
    assert.equal(editionOf(unknown, "audio").isbn, undefined);
    assert.deepEqual(buttons(storeAccess(unknown)), [
      [["Search ThriftBooks", "https://www.thriftbooks.com/browse/?b.search=9781473642409"]],
    ]);
    assert.deepEqual(
      storeAccess({ ...unknown, unspecified: { ...unknown.unspecified, isbn: "9781473642400" } })
        .rows,
      [],
    );
    assert.deepEqual(storeAccess(unknown, { library: "Mine", suits: { held: true } }).rows, []);
  });

  it("keeps invalid checksums and extra query parameters out of search buttons", () => {
    for (const format of ["audio", "ebook", "print"] as const) {
      for (const isbn of ["9780808610411", "9780808610410&ref=untrusted"]) {
        const details = { ...SPACE_TRAVEL, editions: [{ format, isbn }] };
        assert.deepEqual(storeAccess(details).rows, []);
      }
    }
  });
});

describe("private work offers", () => {
  /** Synthetic public offers exercise both price providers without a real lookup. */
  const quoted: BookDetails = {
    ...RED_RISING,
    offers: [
      {
        store: "Apple Books",
        format: "audio",
        price: "US$5.99",
        url: "https://books.apple.com/us/audiobook/id1",
      },
      {
        store: "Apple Books",
        format: "ebook",
        price: "US$4.99",
        url: "https://books.apple.com/us/book/id2",
      },
      {
        store: "Google Play",
        format: "ebook",
        price: "US$3.99",
        url: "https://play.google.com/store/books/details?id=Vol_3",
      },
    ],
  };

  it("compares unlinked full-page prices too, preserving ties", () => {
    const links = buttons(storeAccess(quoted)).flat();
    assert.ok(links.some(([, url]) => url?.includes("Vol_3")));
    assert.ok(links.every(([, url]) => !url?.includes("/id2")));
    const offers = quoted.offers!.map((offer) =>
      offer.format === "ebook" ? { ...offer, price: "US$3.99" } : offer,
    );
    assert.equal(
      buttons(storeAccess({ ...quoted, offers }))
        .flat()
        .filter(([label]) => label?.startsWith("Ebook")).length,
      2,
    );
  });

  it("keeps a menu row with six tied recordings, two ebooks, a new print item and a wishlist", () => {
    const offers = Array.from({ length: 6 }, (_, index) => ({
      ...MEMBER,
      url: "https://shop.example.org/" + String(index),
    }));
    const print = {
      format: "print" as const,
      store: "ThriftBooks",
      url: "https://www.thriftbooks.com/w/book/123/item/456/",
      price: "US$10.00",
    };
    const facts = {
      ...quoted,
      offers: [
        ...quoted.offers!.map((row) =>
          row.format === "ebook" ? { ...row, price: "US$4.99" } : row,
        ),
        print,
      ],
    };
    const access = storeAccess(facts, {
      library: "Mine",
      suits: {
        held: false,
        offers,
        wishlistId: "w".repeat(80),
        sample: "https://shop.example.org/sample",
        discoverUrl: "https://library.example.org/books/audible/B000000001",
      },
    });
    assert.deepEqual(
      access.rows.map((row) => row.components.length),
      [3, 3, 3, 3],
    );
  });

  it("gives an unlinked reader just the best verified prices on a button click", () => {
    const short = pricingMessage("Red Rising", quoted);
    assert.equal(short.content, "**Red Rising**");
    assert.deepEqual(
      short.components
        .flatMap((row) => row.components)
        .map((button) => "url" in button && button.url),
      [
        "https://books.apple.com/us/audiobook/id1",
        "https://play.google.com/store/books/details?id=Vol_3",
      ],
    );
    const unpriced = pricingMessage("Space Travel", SPACE_TRAVEL);
    assert.deepEqual(unpriced.components, []);
    assert.match(unpriced.content, /No verified store prices/);
    const linked = pricingMessage("Red Rising", quoted, {
      library: "Maple Street",
      suits: {
        held: false,
        percent: 95,
        sample: "https://shop.example.org/sample",
        offers: [MEMBER, { ...MEMBER, audience: "public" }],
      },
    });
    assert.doesNotMatch(JSON.stringify(linked), /Maple Street|sample|Public|Apple Books/);
    assert.match(linked.content, /95%.*\n.*Shop.*Member/);
  });

  it("links the lowest price per format and omits searches for a linked patron", () => {
    const regular = { ...MEMBER, audience: "public" as const, amount: 899 };
    const access = storeAccess(quoted, {
      library: "Mine",
      suits: { held: false, offers: [regular, MEMBER] },
    });
    assert.match(access.lines[0] ?? "", /Audio.*Member/);
    assert.match(access.lines[1] ?? "", /Audio.*Public/);
    assert.deepEqual(buttons(access), [
      [["Audio · shop.example.org · $4.99", MEMBER.url]],
      [["Ebook · Google Play · US$3.99", "https://play.google.com/store/books/details?id=Vol_3"]],
    ]);
  });

  it("compares usable member and public amounts in each currency, keeping exact ties", () => {
    const discoverUrl = "https://library.example.org/books/audible/B000000001";
    const offers = [
      { ...MEMBER, amount: 899 },
      { ...MEMBER, amount: 599, url: "https://store.example.org/one" },
      { ...MEMBER, amount: 990, currency: "JPY", url: "https://store.example.org/two" },
      { ...MEMBER, amount: 991, currency: "JPY", url: "https://store.example.org/three" },
    ];
    const access = storeAccess(quoted, {
      library: "Mine",
      suits: { held: false, discoverUrl, offers },
    });
    assert.deepEqual(
      buttons(access)
        .flat()
        .map(([, url]) => url),
      [
        discoverUrl,
        offers[1]!.url,
        offers[2]!.url,
        "https://books.apple.com/us/audiobook/id1",
        "https://play.google.com/store/books/details?id=Vol_3",
      ],
    );
    const cheaper = storeAccess(quoted, {
      library: "Mine",
      suits: { held: false, offers: [{ ...MEMBER, amount: 600 }] },
    });
    assert.match(cheaper.lines.join(" "), /Member/);
    assert.deepEqual(buttons(cheaper)[0]?.[0]?.[1], "https://books.apple.com/us/audiobook/id1");
    const unknown = storeAccess(undefined, {
      library: "Mine",
      suits: { held: false, discoverUrl },
    });
    assert.deepEqual(buttons(unknown), [[["Open in Discover", discoverUrl]]]);
    assert.match(unknown.lines.join(" "), /No verified store prices/);
  });

  it("keeps all six linked prices and one sample with room for the book menu", () => {
    const offers = Array.from({ length: 6 }, (_, index) => ({
      ...MEMBER,
      url: "https://shop.example.org/" + String(index),
    }));
    const access = storeAccess(quoted, {
      library: "Mine",
      suits: {
        held: false,
        offers,
        discoverUrl: "https://library.example.org/books/audible/B000000001",
        sample: "https://shop.example.org/sample",
      },
    });
    const rows = buttons(access);
    assert.deepEqual(
      rows.map((row) => row.length),
      [2, 3, 3, 1],
    );
    assert.equal(new Set(rows.flat().map((cell) => cell[1])).size, 9);
    assert.ok(rows[0]?.[1]?.[0]?.startsWith("Hear a sample"));
  });

  it("keeps taste, credit and price information even without a clickable offer", () => {
    const local = storeAccess(undefined, {
      library: "Mine",
      suits: {
        held: false,
        percent: 82,
        offers: [
          { ...MEMBER, amount: 0, credits: 2, url: "https://shop.example.org/b?tag=untrusted" },
          { ...MEMBER, credits: 1, observedAt: "2026-11-01T09:00:00Z" },
        ],
        sample: "https://shop.example.org/sample",
      },
    });
    assert.match(
      local.lines.join("\n"),
      /82%.*\n.*Free or 2 credits.*\n.*USD or 1 credit · <t:\d+:R>/,
    );
    assert.deepEqual(buttons(local), [
      [["Hear a sample · shop.example.org", "https://shop.example.org/sample"]],
    ]);
    const status = storeAccess(undefined, {
      library: "Mine",
      suits: { held: false, price: { amount: 0, currency: "JPY" } },
    });
    assert.deepEqual(status.rows, []);
    assert.match(status.lines[0] ?? "", /Your library.*Free/);
  });

  it("suppresses all stores for owned or unconfirmed holdings and permits local quotes alone", () => {
    const library = "Mine";
    const libraryUrl = "https://library.example.org/books/wrk_1";
    assert.deepEqual(
      buttons(
        storeAccess(quoted, { library, suits: { held: true, offers: [MEMBER], libraryUrl } }),
      ),
      [[["Open in my library", libraryUrl]]],
    );
    assert.deepEqual(storeAccess(quoted, { library }).rows, []);
    const personal = { library, suits: { held: false, price: MEMBER } };
    assert.deepEqual(buttons(storeAccess(undefined, personal)), [
      [["Audio · shop.example.org · $4.99", MEMBER.url]],
    ]);
    assert.deepEqual(storeAccess(SPACE_TRAVEL, personal).rows, []);
    assert.match(storeAccess(SPACE_TRAVEL, personal).lines.join(" "), /No verified store prices/);
  });

  it("rejects mismatched formats, country, tracking, and prices with no matching public ISBN", () => {
    const offers: NonNullable<BookDetails["offers"]> = [
      {
        store: "App",
        format: "ebook",
        url: "https://books.apple.com/us/audiobook/id1",
        price: "$1.99",
      },
      {
        store: "App",
        format: "audio",
        url: "https://books.apple.com/ca/audiobook/id1",
        price: "$1.99",
      },
      {
        store: "Play",
        format: "ebook",
        url: "https://play.google.com/store/books/details?id=X&tag=reader",
        price: "$1.99",
      },
      { store: "App", format: "print", url: "https://books.apple.com/us/book/id1", price: "$1.99" },
      {
        store: "App",
        format: "audio",
        url: "https://books.apple.com/us/audiobook/id1",
        price: "guess",
      },
    ];
    assert.deepEqual(storeAccess({ ...RED_RISING, offers }), storeAccess(RED_RISING));
    assert.deepEqual(
      storeAccess({ ...quoted, editions: [{ format: "audio" }, { format: "ebook" }] }).rows,
      [],
    );
  });
});
