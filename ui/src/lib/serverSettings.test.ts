import { describe, expect, it } from "vitest";
import { wholeNumberProblem } from "./serverSettings";

describe("wholeNumberProblem", () => {
  it("accepts the ends of the range", () => {
    expect(wholeNumberProblem("1", 1, 100)).toBeNull();
    expect(wholeNumberProblem(" 100 ", 1, 100)).toBeNull();
    expect(wholeNumberProblem("4096", 1)).toBeNull();
  });

  it("refuses anything else", () => {
    for (const value of ["", "0", "101", "1.5", "-1", "1e2", "two"]) {
      expect(wholeNumberProblem(value, 1, 100)).toBe("Enter a whole number from 1 to 100.");
    }
    expect(wholeNumberProblem("0", 1)).toBe("Enter a whole number, 1 or more.");
  });
});
