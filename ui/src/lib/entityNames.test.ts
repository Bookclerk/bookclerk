import { describe, expect, it } from "vitest";
import { namedEntity } from "@/lib/entityNames";

/**
 * Links whose ids are their names.
 *
 * @param names - The names.
 * @returns The links.
 */
const links = (...names: string[]) => names.map((name) => ({ id: name, name }));

describe("namedEntity", () => {
  it("finds a name another store spelled its own way", () => {
    const known = links("J. R. R. Tolkien", "Charlotte Brontë", "Madeleine L'Engle");
    expect(namedEntity(known, "J.R.R. Tolkien")?.id).toBe("J. R. R. Tolkien");
    expect(namedEntity(known, " charlotte bronte ")?.id).toBe("Charlotte Brontë");
    expect(namedEntity(known, "Madeleine L’Engle")?.id).toBe("Madeleine L'Engle");
    expect(namedEntity(links("村上春樹"), "村上春樹")?.id).toBe("村上春樹");
  });

  it("looks past middle initials only when one name is left", () => {
    expect(namedEntity(links("Philip K. Dick"), "Philip Dick")?.id).toBe("Philip K. Dick");
    const two = links("John A. Smith", "John B. Smith");
    expect(namedEntity(two, "John B Smith")?.id).toBe("John B. Smith");
    expect(namedEntity(two, "John Smith")).toBeUndefined();
  });

  it("finds nothing for another name or an empty one", () => {
    expect(namedEntity(links("Rob Inglis"), "Robert Inglis")).toBeUndefined();
    expect(namedEntity(links("..."), "—")).toBeUndefined();
  });
});
