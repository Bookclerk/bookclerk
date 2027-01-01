import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { readable, V2, wireMessage } from "./discovery-layout.ts";
import { publicBook } from "./render-public.ts";
import { EPHEMERAL, MAX_CONTENT } from "./render-parts.ts";

/** The actual editions in the Red Rising catalog sample. */
const book = { work: "W0F0QKA9T5F2PCDDX54DRPNJAPH", title: "Red Rising", authors: "Pierce Brown" };

/** A test recording with optional catalog metadata and a longer description. */
const details = {
  audio: true,
  description: "Darrow works in the mines on Mars. ".repeat(25),
  series: "Red Rising #1",
  cover: "attachment://cover-10630467.jpg",
  minutes: 972,
  narrators: ["Tim Gerard Reynolds"],
  genres: ["Science Fiction"],
  editions: [
    { format: "audio" as const, isbn: "9781664411425", imprint: "Recorded Books · 2014" },
    { format: "print" as const, isbn: "9780606394604", imprint: "Turtleback · 416 pages" },
  ],
};

/** The sole callback carries the public ID and starts a private lookup on click. */
const access = {
  type: 1,
  components: [
    { type: 2, style: 1, label: "My access & prices", custom_id: "details:" + book.work },
  ],
};

describe("public book card", () => {
  it("opens the full work immediately and keeps public store rows separate from private access", () => {
    for (const cards of [true, false]) {
      const publicView = publicBook({ book, details }, cards);
      assert.equal(publicView.flags & EPHEMERAL, 0);
      assert.deepEqual(publicView.allowed_mentions, { parse: [] });
      assert.deepEqual(publicView.components[0], access);
      const wire = wireMessage(publicView);
      assert.equal(wire.flags, V2);
      const text = JSON.stringify(wire);
      assert.match(text, /Red Rising.*Pierce Brown.*Book 1/);
      assert.match(text, /Science Fiction.*Audiobook · Print.*16 h 12 min.*Tim Gerard Reynolds/);
      assert.match(text, /Full synopsis.*Darrow.*Edition details.*Recorded Books.*Turtleback/);
      assert.ok(text.includes(details.cover));
      assert.match(
        text,
        /Audio · Search Downpour.*9781664411425.*Print · Search ThriftBooks.*9780606394604/,
      );
      assert.equal(text.match(/"custom_id"/g)?.length, 1);
      assert.doesNotMatch(text, /format:|form:search|nominate:|"options"|ld:/);
      const fallback = readable(publicView);
      assert.deepEqual(fallback.components, publicView.components);
      assert.match(fallback.content, /Red Rising/);
      assert.ok(fallback.content.length <= MAX_CONTENT);
    }
  });

  it("separates the byline, format facts and synopsis into readable blocks", () => {
    for (const entry of [
      details,
      { ...details, editions: [], description: "A mining colony on Mars." },
    ]) {
      const wire = wireMessage(publicBook({ book, details: entry }, true));
      const panel = wire.components[0];
      assert.ok(panel?.type === 17);
      const blocks = panel.components.map((part) => {
        if (part.type === 9) return part.components[0]?.content;
        if (part.type === 10) return part.content;
        return String(part.type);
      });
      assert.match(blocks[0]!, /Red Rising.*\nby .*Pierce Brown.*\n-# Red Rising.*Book 1/);
      assert.equal(blocks[1], "14");
      assert.equal(blocks[2], "**Genres** · Science Fiction");
      assert.match(blocks[3]!, /^\*\*Formats\*\* · Audiobook/);
      assert.match(blocks[4]!, /^\*\*Recording\*\*/);
      assert.equal(blocks[5], "14");
      assert.match(blocks[6]!, /^\*\*About the book\*\*\n/);
      if (entry === details) assert.equal(blocks[7], "24");
      else assert.equal(blocks.length, 7);
    }
  });

  it("uses verified public prices but never accepts an attached personal offer, sample, or holding", () => {
    const price = {
      format: "audio" as const,
      store: "Apple Books",
      url: "https://books.apple.com/us/audiobook/id123",
      price: "US$12.99",
    };
    const mixed = {
      ...details,
      held: true,
      libraryUrl: "https://private.example.org/books/secret",
      access: { sample: "https://private.example.org/sample", percent: 87 },
      offers: [
        {
          ...price,
          price: "US$0.01",
          url: "https://books.apple.com/us/audiobook/id999",
          audience: "member",
        },
        price,
      ],
    };
    const text = JSON.stringify(wireMessage(publicBook({ book, details: mixed }, true)));
    assert.match(text, /Audio · Apple Books · US\$12\.99/);
    assert.ok(text.includes(price.url));
    assert.doesNotMatch(text, /id999|0\.01|secret|private\.example|sample|87%|member|Downpour/);
  });

  it("keeps one prominent callback on sparse results with a native fallback when embeds are unavailable", () => {
    const sparse = { book, details: undefined };
    const rich = publicBook(sparse, true);
    assert.deepEqual(rich.components, [access]);
    assert.equal(rich.embeds?.[0]?.title, book.title);
    const basic = publicBook(sparse, false);
    assert.deepEqual(basic.components, [access]);
    assert.equal(wireMessage(basic).flags, V2);
    assert.match(readable(basic).content, /Red Rising.*\n.*Pierce Brown/);
    const invalid = publicBook({ book: { ...book, work: "local-handle" }, details }, true);
    assert.deepEqual(invalid.components, []);
    assert.doesNotMatch(JSON.stringify(invalid), /local-handle|Darrow/);
  });
});
