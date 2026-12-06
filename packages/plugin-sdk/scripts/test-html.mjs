#!/usr/bin/env node
/**
 * The HTML reader: the shared vectors (the same expected trees and matches
 * the Python SDK checks), then seeded fuzzing of `parseHtml` and `select`
 * over `fuzz/corpus/html_parse/` against an independent oracle, as the
 * fuzzing ADR asks of a boundary outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Oracle:
 *
 * - `parseHtml` never throws, and every node's parent is the element that
 *   lists it; void elements hold nothing; text runs are never empty or
 *   adjacent; tag and attribute names hold no ASCII capitals, and tag names
 *   are non-empty without white space, `/` or `>`;
 * - writing the tree back out (text escaped, attributes quoted, every
 *   element closed) and reading it again gives the same tree;
 * - a single-compound selector selects exactly the elements an independent
 *   check of tag, classes, id and attribute tests picks, in document order;
 *   any selector selects each element at most once, in document order.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const { parseHtml, parseSelector } = await import(join(root, "../dist/html.js"));

/**
 * One node as the vectors write it.
 *
 * @param {import("../dist/html.js").HtmlNode} node - The node.
 * @returns {string} Its outline.
 */
function outline(node) {
  if (node.type === "text") return JSON.stringify(node.text);
  const attrs = [...node.attributes].map(([k, v]) => `${k}=${JSON.stringify(v)}`).join(",");
  return `${node.name}${attrs ? `{${attrs}}` : ""}(${node.children.map(outline).join(",")})`;
}

const vectors = JSON.parse(readFileSync(join(root, "fixtures/html-select-vectors.json"), "utf8"));
for (const v of vectors.trees) {
  assert.equal(parseHtml(v.html).children.map(outline).join(","), v.outline, v.html);
}
for (const v of vectors.selects) {
  const got = parseHtml(v.html)
    .select(v.selector)
    .map((el) => ({
      name: el.name,
      text: el.text(),
      ...(v.attr ? { value: el.attr(v.attr) ?? null } : {}),
    }));
  assert.deepEqual(got, v.expected, `${v.selector} on ${v.html}`);
}
for (const s of vectors.errors) assert.throws(() => parseSelector(s), SyntaxError, s);
console.log("ok shared html vectors");

// The element API beyond what the vectors pin.
{
  const doc = parseHtml('<div class="a b"><p id=x>one <b>two</b></p>tail</div>');
  const p = doc.selectFirst("#x");
  assert.equal(p?.text(), "one two");
  assert.deepEqual(
    p?.ancestors().map((a) => a.name),
    ["div", "#document"],
  );
  assert.deepEqual(doc.selectFirst("div")?.classes(), ["a", "b"]);
  assert.deepEqual(
    doc
      .selectFirst("div")
      ?.elements()
      .map((e) => e.name),
    ["p"],
  );
  assert.equal(p?.attr("ID"), "x");
  assert.equal(doc.selectFirst("nope"), undefined);
  const reusable = parseSelector("b");
  assert.equal(doc.select(reusable).length, 1);
  assert.ok(reusable.matches(doc.select("b")[0]));
  // Nesting deeper than the call stack, and more siblings than a call's
  // arguments, still parse and select.
  const deep = parseHtml("<div>".repeat(200000) + "x");
  assert.equal(deep.select("div").length, 200000);
  assert.equal(deep.text(), "x");
  const wide = parseHtml("<br>".repeat(200000));
  assert.equal(wide.select("br").length, 200000);
  // Patterns that would rescan the open elements, or re-copy a growing text
  // run, on every tag finish in linear time.
  assert.equal(
    parseHtml(`<p><button>${"<b>".repeat(50000)}${"<div>".repeat(50000)}`).select("div").length,
    50000,
  );
  assert.equal(parseHtml("a<!---->".repeat(200000)).text().length, 200000);
  assert.equal(parseHtml(`<i>${"a</x>".repeat(200000)}`).text().length, 200000);
  // A descendant chain whose first step never matches tries each pair once.
  const chain = ".missing div div div div div div div div";
  assert.equal(parseHtml("<div>".repeat(400)).select(chain).length, 0);
  // A child chain as long as the nesting cap.
  const long = Array.from({ length: 500 }, () => "div").join(" > ");
  assert.equal(parseHtml("<div>".repeat(500)).select(long).length, 1);
  // The depth cap: the 512th open element closes before the next opens.
  const capped = parseHtml("<div>".repeat(600)).select("div");
  assert.equal(capped[510].ancestors().length, 511);
  assert.equal(capped[511].parent, capped[509]);
  // A list closed by the cap no longer shields its outer item.
  const items = parseHtml(`${"<s>".repeat(507)}<li><i><b><b><ul><li>x`).select("li");
  assert.equal(items.length, 2);
  assert.equal(items[1].parent, items[0].parent);
  assert.equal(items[1].text(), "x");
  console.log("ok element api");
}

// ---- fuzzing ----

const SEED = Number(process.env.FUZZ_SEED ?? 0x4a7e);
const ITERATIONS = Number(process.env.FUZZ_ITERATIONS ?? 3000);
const VOID = new Set(
  "area base br col embed hr img input keygen link meta param source track wbr".split(" "),
);
const RAW = new Set("iframe noembed noframes noscript script style textarea title xmp".split(" "));
const RCDATA = new Set(["textarea", "title"]);

/**
 * A seeded generator (mulberry32).
 *
 * @param {number} seed - The seed.
 * @returns {() => number} A function giving numbers in [0, 1).
 */
function prng(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Checks the structural invariants of a parsed tree.
 *
 * @param {import("../dist/html.js").HtmlElement} el - The subtree's root.
 */
function checkTree(el) {
  let prevText = false;
  if (VOID.has(el.name)) assert.equal(el.children.length, 0, `void ${el.name} holds children`);
  for (const [name] of el.attributes) {
    assert.ok(!/[A-Z]/.test(name), `attribute name ${name} not lower-cased`);
  }
  for (const child of el.children) {
    assert.equal(child.parent, el, "a child's parent is not its holder");
    if (child.type === "text") {
      assert.notEqual(child.text, "", "empty text");
      assert.ok(!prevText, "adjacent text runs");
      prevText = true;
    } else {
      prevText = false;
      assert.ok(child.name !== "" && !/[A-Z\t\n\f\r />]/.test(child.name), `tag ${child.name}`);
      checkTree(child);
    }
  }
}

/**
 * Escapes text for the serializer.
 *
 * @param {string} t - The text.
 * @returns {string} The text with `&` and `<` escaped.
 */
const escapeText = (t) => t.replaceAll("&", "&amp;").replaceAll("<", "&lt;");

/**
 * Writes a tree back out with every element closed.
 *
 * @param {import("../dist/html.js").HtmlNode} node - The node.
 * @returns {string} Its HTML.
 */
function serialize(node) {
  if (node.type === "text") return escapeText(node.text);
  const attrs = [...node.attributes]
    .map(([k, v]) => ` ${k}="${v.replaceAll("&", "&amp;").replaceAll('"', "&quot;")}"`)
    .join("");
  if (VOID.has(node.name)) return `<${node.name}${attrs}>`;
  let inner;
  if (RAW.has(node.name)) {
    const text = node.children.map((c) => (c.type === "text" ? c.text : "")).join("");
    inner = RCDATA.has(node.name) ? escapeText(text) : text;
  } else {
    inner = node.children.map(serialize).join("");
  }
  return `<${node.name}${attrs}>${inner}</${node.name}>`;
}

/**
 * Every element under `el`, in document order.
 *
 * @param {import("../dist/html.js").HtmlElement} el - The subtree's root.
 * @param {import("../dist/html.js").HtmlElement[]} out - Where to add them.
 * @returns {import("../dist/html.js").HtmlElement[]} `out`.
 */
function allElements(el, out = []) {
  for (const child of el.children) {
    if (child.type === "element") {
      out.push(child);
      allElements(child, out);
    }
  }
  return out;
}

/**
 * An independent check of one compound written as data.
 *
 * @param {import("../dist/html.js").HtmlElement} el - The element.
 * @param {any} c - The compound: `tag`, `cls`, `id` and `attr`.
 * @returns {boolean} Whether `el` passes.
 */
function passes(el, c) {
  if (c.tag && el.name !== c.tag) return false;
  const classes = (el.attributes.get("class") ?? "").split(/[\t\n\f\r ]+/).filter(Boolean);
  if (c.cls && !classes.includes(c.cls)) return false;
  if (c.id && el.attributes.get("id") !== c.id) return false;
  if (c.attr) {
    const value = el.attributes.get(c.attr.name);
    if (value === undefined) return false;
    if (c.attr.op === "=" && value !== c.attr.value) return false;
    if (c.attr.op === "*=" && (c.attr.value === "" || value.indexOf(c.attr.value) < 0)) {
      return false;
    }
  }
  return true;
}

/**
 * Writes a compound as selector text.
 *
 * @param {any} c - The compound.
 * @returns {string} The selector.
 */
function compoundText(c) {
  let s = c.tag ?? (c.cls || c.id || c.attr ? "" : "*");
  if (c.cls) s += `.${c.cls}`;
  if (c.id) s += `#${c.id}`;
  if (c.attr) {
    s += c.attr.op ? `[${c.attr.name}${c.attr.op}"${c.attr.value}"]` : `[${c.attr.name}]`;
  }
  return s;
}

/**
 * Checks one input against the oracle.
 *
 * @param {string} html - The input.
 * @param {() => number} random - The seeded generator.
 */
function check(html, random) {
  const doc = parseHtml(html);
  checkTree(doc);
  const out = doc.children.map(serialize).join("");
  const again = parseHtml(out);
  assert.equal(
    again.children.map(outline).join(","),
    doc.children.map(outline).join(","),
    `round trip through ${JSON.stringify(out)}`,
  );
  const elements = allElements(doc);
  // A compound built from what the page holds, so matches are likely.
  /**
   * One item at random.
   *
   * @template T
   * @param {T[]} items - The items.
   * @returns {T} One of them.
   */
  const pick = (items) => items[Math.floor(random() * items.length)];
  const sample = elements.length > 0 ? pick(elements) : undefined;
  /**
   * `v` when it is a plain selector identifier.
   *
   * @param {string | undefined} v - The candidate.
   * @returns {string | undefined} `v`, or `undefined`.
   */
  const ident = (v) => (v !== undefined && /^[A-Za-z_][A-Za-z0-9_-]*$/.test(v) ? v : undefined);
  const c = {};
  if (sample && random() < 0.6 && ident(sample.name)) c.tag = sample.name;
  const cls = sample ? ident(pick(sample.classes().concat([undefined]))) : undefined;
  if (cls && random() < 0.5) c.cls = cls;
  if (sample && random() < 0.4) {
    const names = [...sample.attributes.keys()].filter((n) => ident(n));
    const name = names.length > 0 ? pick(names) : undefined;
    const value = name ? sample.attributes.get(name) : undefined;
    if (name && value !== undefined && !/["\\\n\r\f]/.test(value)) {
      const op = pick([undefined, "=", "*="]);
      c.attr = { name, op, value: op === "*=" ? value.slice(0, 3) : value };
    }
  }
  const text = compoundText(c);
  const got = doc.select(text);
  const want = elements.filter((el) => passes(el, c));
  assert.deepEqual(got, want, `selector ${text}`);
  // Any selector: unique, in document order.
  const list = `${text} ${pick(["*", "div", "a", "span"])}, ${text}`;
  const many = doc.select(list);
  assert.equal(new Set(many).size, many.length, `${list} selected an element twice`);
  const order = many.map((el) => elements.indexOf(el));
  assert.deepEqual(
    order,
    [...order].sort((a, b) => a - b),
    `${list} out of document order`,
  );
}

const FRAGMENTS = [
  "<p>",
  "</p>",
  "<li>",
  "<ul>",
  "</ul>",
  "<td>",
  "<tr>",
  "<table>",
  "</table>",
  "<br>",
  "<img src=x>",
  "<script>",
  "</script>",
  "<title>",
  "</title>",
  "<!--",
  "-->",
  "<!x>",
  "</>",
  "< ",
  "&amp;",
  "&#x41;",
  "&bogus;",
  '"',
  "'",
  "=",
  ">",
  "<div class='a b'>",
  "</div>",
  '<a href="/x/y">',
  "</a>",
  "<option>",
  "<dt>",
  "<dd>",
  "<textarea>",
  "</textarea>",
  "<DIV ID=Q>",
  "<input value=v/>",
  "\u0000",
  "é",
  "\t",
  "<b>",
  "</b>",
];

/**
 * One mutation of a seed.
 *
 * @param {string} seed - The seed.
 * @param {() => number} random - The seeded generator.
 * @returns {string} The mutated input.
 */
function mutate(seed, random) {
  let s = seed;
  if (s.length > 16384) {
    const at = Math.floor(random() * (s.length - 4096));
    s = s.slice(at, at + 4096);
  }
  const edits = 1 + Math.floor(random() * 4);
  for (let k = 0; k < edits; k++) {
    const at = Math.floor(random() * (s.length + 1));
    const roll = random();
    if (roll < 0.5) {
      s = s.slice(0, at) + FRAGMENTS[Math.floor(random() * FRAGMENTS.length)] + s.slice(at);
    } else if (roll < 0.8) {
      s = s.slice(0, at) + s.slice(at + 1 + Math.floor(random() * 8));
    } else {
      s = s.slice(0, at) + String.fromCharCode(Math.floor(random() * 128)) + s.slice(at + 1);
    }
  }
  return s;
}

const corpusDir = join(root, "../../../fuzz/corpus/html_parse");
const corpus = readdirSync(corpusDir)
  .sort()
  .map((name) => [name, readFileSync(join(corpusDir, name), "utf8")]);
assert.ok(corpus.length >= 10, "the html_parse corpus is present");
const random = prng(SEED);
for (const [name, html] of corpus) {
  try {
    check(html, random);
  } catch (err) {
    assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
  }
}
for (let i = 0; i < ITERATIONS; i++) {
  const [name, seed] = corpus[Math.floor(random() * corpus.length)];
  const input = mutate(seed, random);
  try {
    check(input, random);
  } catch (err) {
    assert.fail(
      `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${JSON.stringify(input)}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
}
console.log(`ok html fuzz (${ITERATIONS} inputs, seed ${SEED})`);
