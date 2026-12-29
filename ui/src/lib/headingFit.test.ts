import { describe, expect, it } from "vitest";
import { headingFit } from "@/lib/headingFit";

describe("the heading of a page with tabs", () => {
  const widths = {
    gap: 20,
    name: 120,
    tabs: 300,
    actions: { full: 500, icons: 350 },
  };

  it("gives up the layouts' names before the line, and the line before a cut tab", () => {
    expect(headingFit({ ...widths, room: 960 })).toEqual({ tabs: "beside", labels: "full" });
    expect(headingFit({ ...widths, room: 959 })).toEqual({ tabs: "beside", labels: "icons" });
    expect(headingFit({ ...widths, room: 810 })).toEqual({ tabs: "beside", labels: "icons" });
    expect(headingFit({ ...widths, room: 809 })).toEqual({ tabs: "below", labels: "full" });
    expect(headingFit({ ...widths, room: 639 })).toEqual({ tabs: "below", labels: "icons" });
  });

  it("keeps fewer tabs beside the name in the same room", () => {
    expect(headingFit({ ...widths, room: 959, tabs: 200 }).labels).toBe("full");
    expect(headingFit({ ...widths, room: 809, tabs: 200 }).tabs).toBe("beside");
  });
});
