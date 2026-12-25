import { expect, it } from "vitest";
import { ownTags, tagsLine, tagsProblem } from "@/lib/ownShelf";

it("reads and writes a line of tags, each once", () => {
  const tags = ownTags("sea  slow-burn sea");
  expect(tags).toEqual(["sea", "slow-burn"]);
  expect(tagsLine(tags)).toBe("sea slow-burn");
  expect(ownTags(null)).toEqual([]);
  expect(tagsLine([])).toBeNull();
});

it("says why tags cannot be saved, counting bytes", () => {
  expect(tagsProblem(["a".repeat(64)])).toBeNull();
  expect(tagsProblem(["é".repeat(33)])).toMatch(/too long/);
  const many = (n: number, size: number) =>
    Array.from({ length: n }, (_, i) => String(i).padStart(size, "t"));
  expect(tagsProblem(many(32, 3))).toBeNull();
  expect(tagsProblem(many(33, 3))).toMatch(/at most 32/);
  expect(tagsProblem(many(20, 60))).toMatch(/together/);
});
