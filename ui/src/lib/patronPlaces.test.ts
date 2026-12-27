import { describe, expect, it } from "vitest";
import { beside, faceMarks, heardTo, placeText, safeLine, safeWith } from "@/lib/patronPlaces";
import type { EditionPatrons, PatronInBook, PatronPlace } from "@/lib/playback";

// A place in the middle of chapter 3, with what a test says different.
const at = (place: Partial<PatronPlace> = {}): PatronPlace => ({
  finished: false,
  comparable: true,
  chapter: 3,
  chapters_heard: 2,
  position_ms: 2500,
  ...place,
});

// Somebody at a place.
const one = (name: string | null, place: Partial<PatronPlace> = {}): PatronInBook => ({
  patron: { user_id: 7, display_name: name },
  place: at(place),
});

// The patrons of a book of ten chapters of a second.
const book = (patrons: PatronInBook[], rest: Partial<EditionPatrons> = {}): EditionPatrons => ({
  enabled: true,
  sharing: true,
  chapters: 10,
  you: at({ chapter: 5, chapters_heard: 4, position_ms: 4500 }),
  safe_chapters: 2,
  patrons,
  ...rest,
});

describe("how far the listener has heard", () => {
  it("is the furthest place, not where they went back to", () => {
    expect(heardTo(book([]), 1000)).toBe(4500);
    expect(heardTo(book([]), 6000)).toBe(6000);
    expect(heardTo(book([], { you: null }), 1000)).toBe(1000);
  });

  it("is everything once they finished", () => {
    const finished = book([], { you: at({ finished: true }) });
    expect(beside(at({ position_ms: 9999 }), heardTo(finished, 0))).toBe("behind");
    expect(beside(at({ finished: true }), heardTo(finished, 0))).toBe("ahead");
  });
});

describe("the line on what is safe", () => {
  it("counts the chapters everyone has heard", () => {
    expect(safeLine(book([one("Sam")]), 4500)).toBe(
      "Safe to discuss with everyone: chapters 1 to 2",
    );
    expect(safeLine(book([one("Sam")], { safe_chapters: 1 }), 4500)).toBe(
      "Safe to discuss with everyone: chapter 1",
    );
  });

  it("says when nobody is behind", () => {
    const ahead = one("Theo", { position_ms: 7000 });
    expect(safeLine(book([ahead]), 4500)).toBe("Theo has heard all you have. Talk freely.");
    expect(safeLine(book([ahead, one("Maren", { finished: true })]), 4500)).toBe(
      "Everyone here has heard all you have. Talk freely.",
    );
  });

  it("names who has only started", () => {
    const newest = one(null, { chapter: 1, chapters_heard: 0, position_ms: 100 });
    expect(safeLine(book([one("Sam"), newest], { safe_chapters: 0 }), 4500)).toBe(
      "Someone has only just started. No spoilers.",
    );
    // Nobody is new: it is the listener who has not finished a chapter.
    expect(safeLine(book([one("Sam", { position_ms: 100 })], { safe_chapters: 0 }), 500)).toBe(
      "You have only just started.",
    );
  });

  it("has no chapters to name in a book without them", () => {
    expect(safeLine(book([one("Sam")], { safe_chapters: null }), 4500)).toBe(
      "Not everyone has heard as far as you.",
    );
  });

  it("is left out when no place can be compared", () => {
    expect(safeLine(book([]), 4500)).toBeNull();
    expect(safeLine(book([one("Riley", { comparable: false })]), 4500)).toBeNull();
  });
});

describe("a patron's row", () => {
  it("counts chapters from the listener's", () => {
    expect(placeText(at({ chapter: 7 }), 5)).toBe("Chapter 7, 2 ahead");
    expect(placeText(at(), 5)).toBe("Chapter 3, 2 behind");
    expect(placeText(at({ chapter: 5 }), 5)).toBe("Chapter 5, like you");
    expect(placeText(at(), null)).toBe("Chapter 3");
    expect(placeText(at({ chapter: null }), 5)).toBe("Listening");
    expect(placeText(at({ comparable: false }), 5)).toBe("In another edition");
    expect(placeText(at({ finished: true, comparable: false }), 5)).toBe("Finished it");
  });

  it("says what to talk about with them", () => {
    expect(safeWith(at({ position_ms: 7000 }), 4500)).toBe("All you have heard");
    expect(safeWith(at(), 4500)).toBe("Up to chapter 2");
    expect(safeWith(at({ chapters_heard: 0 }), 4500)).toBe("Just started");
    expect(safeWith(at({ chapters_heard: null }), 4500)).toBe("");
    expect(safeWith(at({ comparable: false }), 4500)).toBe("");
  });
});

describe("the faces under a timeline", () => {
  const patrons = book([
    one("Maren", { finished: true, chapter: null }),
    one("Theo", { chapter: 7, position_ms: 6500 }),
    one("Sam"),
    one("Lee", { chapter: 5, position_ms: 4250 }),
    one("Riley", { comparable: false }),
    one("Ash", { position_ms: null }),
  ]);

  it("stand where the patrons are in the whole book", () => {
    const marks = faceMarks(patrons, { startMs: 0, endMs: 10_000, chapter: null });
    expect(marks.map((mark) => [mark.label, mark.share, mark.off])).toEqual([
      ["Sam, chapter 3", 0.25, null],
      ["Lee, chapter 5", 0.425, null],
      ["Theo, chapter 7", 0.65, null],
      ["Maren, finished", 1, null],
    ]);
  });

  it("wait at the end they are past in a chapter", () => {
    const marks = faceMarks(patrons, { startMs: 4000, endMs: 5000, chapter: 4 });
    expect(marks.map((mark) => [mark.one.patron.display_name, mark.share, mark.off])).toEqual([
      ["Sam", 0, "before"],
      ["Lee", 0.25, null],
      ["Theo", 1, "after"],
      ["Maren", 1, "after"],
    ]);
  });
});
