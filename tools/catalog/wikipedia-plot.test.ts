// Wikipedia plot summaries: the request, reading replies, the plot section
// and the checks on plots read back.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { seed } from "./test-support/fuzz.ts";
import {
  MAX_BIO_BYTES,
  MAX_PLOT_BYTES,
  MIN_PLOT_CHARS,
  PLOT_LICENCE,
  bioFact,
  introSection,
  parseArticleReply,
  parseBioFact,
  parsePlotFact,
  plotFact,
  plotPermalink,
  plotSection,
  plotUrl,
  titleOk,
} from "./wikipedia-plot.ts";

/** A paragraph long enough to be a plot on its own. */
const PARAGRAPH = "A long paragraph about what happens in the book. ".repeat(6).trim();

describe("Wikipedia plots", () => {
  it("asks English Wikipedia for plain text and the revision", () => {
    const url = new URL(plotUrl("Empire of Silence"));
    assert.equal(url.origin, "https://en.wikipedia.org");
    assert.equal(url.searchParams.get("titles"), "Empire of Silence");
    assert.equal(url.searchParams.get("prop"), "extracts|revisions");
    assert.equal(url.searchParams.get("explaintext"), "1");
    assert.equal(url.searchParams.get("maxlag"), "5");
  });

  it("keeps the plot section with its subsections and drops the rest", () => {
    const fact = plotFact(parseArticleReply(seed("wikipedia_plot", "article.json")));
    assert.ok(fact);
    assert.equal(fact.article, "Empire of Silence");
    assert.equal(fact.revision, "1234567890");
    assert.equal(fact.licence, "CC-BY-SA-4.0");
    assert.match(fact.text, /^Hadrian Marlowe/);
    assert.match(fact.text, /coliseum of Borosevo\.$/);
    assert.ok(!fact.text.includes("=="));
    assert.ok(!fact.text.includes("mixed reviews"));
    assert.equal(fact.text.split("\n\n").length, 2);
    assert.equal(
      plotPermalink(fact),
      "https://en.wikipedia.org/w/index.php?title=Empire+of+Silence&oldid=1234567890",
    );
    assert.deepEqual(parsePlotFact(fact), fact);
  });

  it("follows the title after redirects and cleans control characters", () => {
    const fact = plotFact(parseArticleReply(seed("wikipedia_plot", "redirected.json")));
    assert.ok(fact);
    assert.equal(fact.revision, "42");
    assert.match(fact.text, /\ntab$/);
  });

  it("tells waiting from nothing", () => {
    assert.deepEqual(parseArticleReply(seed("wikipedia_plot", "maxlag.json")), { kind: "retry" });
    assert.deepEqual(parseArticleReply('{"error":{"code":"ratelimited"}}'), { kind: "retry" });
    assert.deepEqual(parseArticleReply(seed("wikipedia_plot", "error.json")), { kind: "error" });
    assert.deepEqual(parseArticleReply(seed("wikipedia_plot", "missing.json")), { kind: "none" });
    for (const text of ["", "[]", "null"])
      assert.deepEqual(parseArticleReply(text), { kind: "error" }, text);
    for (const text of ['{"query":{}}', '{"query":{"pages":[1]}}'])
      assert.deepEqual(parseArticleReply(text), { kind: "none" }, text);
    const noPlot = parseArticleReply(seed("wikipedia_plot", "no-plot.json"));
    assert.equal(noPlot.kind, "article");
    assert.equal(plotFact(noPlot), undefined);
    assert.equal(plotFact({ kind: "retry" }), undefined);
  });

  it("refuses pages with a bad title or revision", () => {
    const page = (p: Record<string, unknown>): string =>
      JSON.stringify({
        query: { pages: [{ title: "T", extract: "x", revisions: [{ revid: 1 }], ...p }] },
      });
    assert.equal(parseArticleReply(page({})).kind, "article");
    for (const bad of [
      { title: "" },
      { title: "a|b" },
      { title: "x".repeat(256) },
      { title: "\ud800" },
      { revisions: [{ revid: 0 }] },
      { revisions: [{ revid: 1.5 }] },
      { revisions: [] },
      { extract: 5 },
      { invalid: true },
    ])
      assert.deepEqual(parseArticleReply(page(bad)), { kind: "none" }, JSON.stringify(bad));
  });

  it("keeps a plot whole or not at all", () => {
    assert.equal(plotSection(`== Plot ==\n${PARAGRAPH}`), PARAGRAPH);
    // Too short to say anything.
    assert.equal(plotSection(`== Plot ==\n${"x".repeat(MIN_PLOT_CHARS - 1)}`), undefined);
    // Too long for a record: dropped, never cut.
    const long = Array.from(
      { length: Math.ceil(MAX_PLOT_BYTES / PARAGRAPH.length) + 1 },
      () => PARAGRAPH,
    );
    assert.equal(plotSection(`== Plot ==\n${long.join("\n\n")}`), undefined);
    // Only the first plot section counts; a heading of another level is not a section end.
    assert.equal(
      plotSection(`Intro\n== Summary ==\n${PARAGRAPH}\n=== Part ===\nmore\n== Plot ==\nother`),
      `${PARAGRAPH}\nmore`,
    );
    assert.equal(plotSection("no headings at all"), undefined);
  });

  it("checks plots read back", () => {
    const good = { text: PARAGRAPH, article: "T", revision: "9", licence: "CC-BY-SA-4.0" };
    assert.deepEqual(parsePlotFact(good), good);
    for (const bad of [
      null,
      [],
      { ...good, licence: "CC0" },
      { ...good, article: "" },
      { ...good, revision: "09" },
      { ...good, revision: 9 },
      { ...good, text: ` ${PARAGRAPH}` },
      { ...good, text: "short" },
      { ...good, text: 5 },
    ])
      assert.equal(parsePlotFact(bad), undefined, JSON.stringify(bad));
    assert.ok(titleOk("Empire of Silence"));
    assert.ok(!titleOk(5));
  });

  it("keeps an article's introduction as a bio", () => {
    const first = "Ann Author (born 1950) is a novelist. ".repeat(8).trim();
    const second = "She lives in Leeds.";
    const extract = `${first}\n\n\n  ${second}  \n\n== Early life ==\nBorn in York.\n`;
    const text = `${first}\n\n${second}`;
    assert.equal(introSection(extract), text);
    // Short introductions are dropped; long ones keep their leading paragraphs whole.
    assert.equal(introSection("Ann Author is a novelist.\n== Life =="), undefined);
    const long = `${first}\n\n${"x".repeat(MAX_BIO_BYTES)}`;
    assert.equal(introSection(long), first);
    assert.equal(introSection("y".repeat(MAX_BIO_BYTES + 1)), undefined);
    const fact = bioFact({ kind: "article", title: "Ann Author", revision: "12", extract });
    assert.deepEqual(fact, { text, article: "Ann Author", revision: "12", licence: PLOT_LICENCE });
    assert.deepEqual(parseBioFact(JSON.parse(JSON.stringify(fact))), fact);
    assert.equal(parseBioFact({ ...fact, text: `${text}\n== Works ==\nMore` }), undefined);
    assert.equal(parseBioFact({ ...fact, text: ` ${text}` }), undefined);
    assert.equal(parseBioFact({ ...fact, licence: "CC0-1.0" }), undefined);
    assert.equal(bioFact({ kind: "none" }), undefined);
    assert.ok(plotUrl("Ann Author", true).includes("exintro=1"));
    assert.ok(!plotUrl("Ann Author").includes("exintro"));
  });
});
