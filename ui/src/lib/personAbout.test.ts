import { describe, expect, it } from "vitest";
import { creditParts, initials, licenceLabel } from "@/lib/personAbout";

const none = { filling: false, editable: false };

describe("creditParts", () => {
  it("credits a store once for a biography and picture of its own", () => {
    expect(
      creditParts({
        ...none,
        biography: { text: "A.", source: { provider: "audible", url: "https://a.example/x" } },
        picture: { image_path: "/api/covers/x", source: { provider: "audible" } },
      }),
    ).toEqual([{ what: "Biography and picture", from: "Audible", url: "https://a.example/x" }]);
  });

  it("credits two sources apart, with each one's licence and photographer", () => {
    const parts = creditParts({
      ...none,
      biography: {
        text: "A.",
        source: { provider: "wikipedia", name: "Wikipedia", licence: "CC-BY-SA-4.0" },
      },
      picture: {
        image_path: "/api/covers/x",
        source: {
          provider: "wikipedia",
          name: "Wikimedia Commons",
          credit: "A. Photographer",
          licence: "Public domain",
        },
      },
    });
    expect(parts).toMatchObject([
      { what: "Biography", from: "Wikipedia", licence: "CC BY-SA 4.0" },
      {
        what: "Picture",
        from: "Wikimedia Commons",
        by: "A. Photographer",
        licence: "Public domain",
      },
    ]);
  });

  it("needs none for a biography this library wrote", () => {
    expect(creditParts({ ...none, biography: { text: "A." } })).toEqual([]);
    expect(creditParts(none)).toEqual([]);
  });
});

describe("licenceLabel", () => {
  it("names and links the Creative Commons licences", () => {
    expect(licenceLabel("CC BY 2.0")).toEqual({
      name: "CC BY 2.0",
      url: "https://creativecommons.org/licenses/by/2.0/",
    });
    expect(licenceLabel("CC0").url).toContain("/zero/1.0/");
    expect(licenceLabel(" No restrictions ")).toEqual({ name: "No restrictions" });
  });
});

describe("initials", () => {
  it("takes the first and last word that starts with a letter", () => {
    expect(initials("H. G. Wells")).toBe("HW");
    expect(initials("Colette")).toBe("C");
    expect(initials("élodie (reader)")).toBe("É");
    expect(initials("")).toBe("");
  });
});
