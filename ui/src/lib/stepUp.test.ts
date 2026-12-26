import { describe, expect, it } from "vitest";
import { readStepUpProblem } from "@/lib/stepUp";

describe("readStepUpProblem", () => {
  it("reads only the refusals Settings explains", () => {
    expect(readStepUpProblem("?sso_error=mismatch")).toBe("mismatch");
    expect(readStepUpProblem("?x=1&sso_error=reauth")).toBe("reauth");
    expect(readStepUpProblem("?sso_error=denied")).toBeNull();
    expect(readStepUpProblem("")).toBeNull();
  });
});
