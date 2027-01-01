import assert from "node:assert/strict";
import { describe, it } from "vitest";

import type { BookDetails } from "./catalog.ts";
import { editionOf, storeAccess } from "./render-offers.ts";

/** An older hardcover whose ISBN returned a 404 at the previous storefront. */
const SPACE_TRAVEL: BookDetails = {
  audio: false,
  description: "",
  series: "Library of Our World",
  genres: ["Space travelers"],
  editions: [{ format: "print", isbn: "9780808610410" }],
};

describe("unpriced edition searches", () => {
  it("offers an ISBN search for Space Travel without claiming price or stock", () => {
    const access = storeAccess(SPACE_TRAVEL, "print", undefined);
    assert.deepEqual(access.lines, []);
    assert.deepEqual(access.rows[0]?.components, [
      {
        type: 2,
        style: 5,
        label: "Search ThriftBooks",
        url: "https://www.thriftbooks.com/browse/?b.search=9780808610410",
      },
    ]);
    assert.deepEqual(storeAccess(SPACE_TRAVEL, "ebook", undefined).rows, []);
  });

  it("uses only the selected Red Rising edition’s ISBN for each store", () => {
    const details: BookDetails = {
      audio: false,
      description: "",
      series: "Red Rising",
      genres: [],
      editions: [
        { format: "print", isbn: "9780345539809" },
        { format: "ebook", isbn: "9780345539793" },
      ],
    };
    assert.deepEqual(storeAccess(details, "ebook", undefined).rows[0]?.components, [
      {
        type: 2,
        style: 5,
        label: "Search Google Play",
        url: "https://play.google.com/store/search?q=9780345539793&c=books",
      },
    ]);
    assert.deepEqual(storeAccess(details, "print", undefined).rows[0]?.components, [
      {
        type: 2,
        style: 5,
        label: "Search ThriftBooks",
        url: "https://www.thriftbooks.com/browse/?b.search=9780345539809",
      },
    ]);
  });

  it("does not turn a physical audio ISBN-10 into a digital Audible listing", () => {
    const audio = {
      ...SPACE_TRAVEL,
      audio: true,
      editions: [{ format: "audio" as const, asin: "0739322206", isbn: "9780739322208" }],
    };
    assert.deepEqual(storeAccess(audio, "audio", undefined).rows[0]?.components, [
      {
        type: 2,
        style: 5,
        label: "Search ThriftBooks",
        url: "https://www.thriftbooks.com/browse/?b.search=9780739322208",
      },
    ]);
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
    const access = storeAccess(unknown, undefined, undefined);
    const link = access.rows[0]?.components[0];
    assert.ok(link?.type === 2 && link.style === 5);
    assert.equal(link.url, "https://www.thriftbooks.com/browse/?b.search=9781473642409");
    assert.deepEqual(
      storeAccess(
        { ...unknown, unspecified: { ...unknown.unspecified, isbn: "9781473642400" } },
        undefined,
        undefined,
      ).rows,
      [],
    );
    assert.deepEqual(
      storeAccess(unknown, undefined, { library: "Mine", suits: { held: true } }).rows,
      [],
    );
  });

  it("keeps invalid checksums and extra query parameters out of search buttons", () => {
    for (const format of ["ebook", "print"] as const) {
      for (const isbn of ["9780808610411", "9780808610410&ref=untrusted"]) {
        const details = { ...SPACE_TRAVEL, editions: [{ format, isbn }] };
        assert.deepEqual(storeAccess(details, format, undefined).rows, []);
      }
    }
  });
});
