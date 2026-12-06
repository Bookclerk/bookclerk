/**
 * A small, tolerant HTML reader for store pages: a tree of elements and text
 * and a CSS selector subset to find things in it.
 *
 * Guests that scrape a store's HTML (catalog grids, product pages, account
 * pages) run it inside the isolate, where no DOM exists. The reader is
 * sans-IO: {@link parseHtml} takes the page's text and never throws, so the
 * fuzz tests drive the same code a guest does. The Python SDK's
 * `html_tree` module is a line-by-line port, and both check the shared vectors in
 * `scripts/fixtures/html-select-vectors.json`.
 *
 * Tree building follows the common HTML rules a store page relies on, not
 * the whole HTML5 algorithm:
 *
 * - void elements (`br`, `img`, `input`, `meta`, …) never hold children;
 * - `script`, `style`, `textarea`, `title` and the other raw text elements
 *   hold their text up to their own end tag (only `textarea` and `title`
 *   decode references in it);
 * - a new `li`, `dt`/`dd`, `option`, `tr`, `td`/`th` or table section, and a
 *   block element after an open `p`, close the element they imply;
 * - an end tag closes the nearest open element of that name, and one with
 *   no open element is ignored;
 * - comments, doctypes and processing instructions are dropped, and a tag
 *   cut off by the end of the input is dropped too;
 * - at most 512 elements are open at once: past that, a start tag closes
 *   the innermost element first, so the new element becomes its sibling.
 *
 * Character references that end in `;` decode in text and attribute values
 * (see {@link decodeHtmlEntities}). Tag and attribute names are lower-cased;
 * the first of two attributes with one name wins.
 *
 * @module
 */

import { decodeHtmlEntities } from "./storefront.js";

/** A run of text in the tree. */
export interface HtmlText {
  /** Always `"text"`. */
  readonly type: "text";
  /** The text, references decoded. */
  readonly text: string;
  /** The element holding it. */
  readonly parent: HtmlElement;
}

/** An element, or text. */
export type HtmlNode = HtmlElement | HtmlText;

/** Elements that never hold children. */
const VOID = new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "keygen",
  "link",
  "meta",
  "param",
  "source",
  "track",
  "wbr",
]);

/** Elements whose content is text up to their own end tag. */
const RAW_TEXT = new Set([
  "iframe",
  "noembed",
  "noframes",
  "noscript",
  "script",
  "style",
  "textarea",
  "title",
  "xmp",
]);

/** Raw text elements whose text decodes references. */
const RCDATA = new Set(["textarea", "title"]);

/** Elements whose start closes an open `p`. */
const CLOSES_P = new Set([
  "address",
  "article",
  "aside",
  "blockquote",
  "details",
  "div",
  "dl",
  "fieldset",
  "figcaption",
  "figure",
  "footer",
  "form",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hr",
  "main",
  "menu",
  "nav",
  "ol",
  "p",
  "pre",
  "section",
  "table",
  "ul",
]);

/** Elements an implied end does not look past. */
const SCOPE = new Set(["#document", "html", "body", "table", "td", "th", "caption", "button"]);

/**
 * The most elements open at once, the root included. A start tag past it
 * closes the innermost element first (as browsers cap nesting), so the
 * implied-end and end-tag scans of the open list stay bounded and a page
 * nested without end costs linear time.
 */
const MAX_OPEN = 512;

/** ASCII white space, as HTML defines it. */
const SPACE = new Set(["\t", "\n", "\f", "\r", " "]);

/** An element: its name, attributes and children. */
export class HtmlElement {
  /** Always `"element"`. */
  readonly type = "element";
  /** The lower-cased tag name; the root of a parsed page is `#document`. */
  readonly name: string;
  /** The parent element; `null` only for the root. */
  readonly parent: HtmlElement | null;
  /** Attributes by lower-cased name, values decoded. */
  readonly attributes: ReadonlyMap<string, string>;
  /** Child elements and text, in order. */
  readonly children: HtmlNode[] = [];

  /**
   * Makes an element.
   *
   * @param name - The lower-cased tag name.
   * @param attributes - Its attributes.
   * @param parent - The parent element, or `null` for a root.
   */
  constructor(name: string, attributes: ReadonlyMap<string, string>, parent: HtmlElement | null) {
    this.name = name;
    this.attributes = attributes;
    this.parent = parent;
  }

  /**
   * One attribute's value.
   *
   * @param name - The attribute name, any case.
   * @returns The decoded value, or `undefined` when absent.
   */
  attr(name: string): string | undefined {
    return this.attributes.get(asciiLower(name));
  }

  /**
   * The element's class names.
   *
   * @returns The `class` attribute split on white space.
   */
  classes(): string[] {
    return splitSpace(this.attr("class") ?? "");
  }

  /**
   * All the text under the element, in order, as written (raw text such as
   * a script's included).
   *
   * @returns The text.
   */
  text(): string {
    // A stack rather than recursion: a page may nest deeper than the call stack.
    let out = "";
    const stack: HtmlNode[] = [this];
    for (let node = stack.pop(); node !== undefined; node = stack.pop()) {
      if (node.type === "text") out += node.text;
      else for (const child of [...node.children].reverse()) stack.push(child);
    }
    return out;
  }

  /**
   * The child elements, without text.
   *
   * @returns The elements, in order.
   */
  elements(): HtmlElement[] {
    return this.children.filter((c): c is HtmlElement => c.type === "element");
  }

  /**
   * The ancestors, nearest first, ending with the root.
   *
   * @returns The ancestors.
   */
  ancestors(): HtmlElement[] {
    const out: HtmlElement[] = [];
    for (let at = this.parent; at !== null; at = at.parent) out.push(at);
    return out;
  }

  /**
   * Every descendant element matching `selector`, in document order, each
   * once. Ancestors above this element count for descendant combinators,
   * as in a browser's `querySelectorAll`.
   *
   * @param selector - A selector in the supported subset (see {@link parseSelector}).
   * @returns The matching elements.
   * @throws `SyntaxError` when the selector is outside the subset.
   */
  select(selector: string | Selector): HtmlElement[] {
    const parsed = typeof selector === "string" ? parseSelector(selector) : selector;
    const out: HtmlElement[] = [];
    // A stack rather than recursion: a page may nest deeper than the call stack.
    const stack = this.elements().reverse();
    for (let el = stack.pop(); el !== undefined; el = stack.pop()) {
      if (parsed.matches(el)) out.push(el);
      for (const child of el.elements().reverse()) stack.push(child);
    }
    return out;
  }

  /**
   * The first descendant element matching `selector`.
   *
   * @param selector - A selector in the supported subset.
   * @returns The element, or `undefined`.
   * @throws `SyntaxError` when the selector is outside the subset.
   */
  selectFirst(selector: string | Selector): HtmlElement | undefined {
    return this.select(selector)[0];
  }
}

/**
 * Splits on ASCII white space, dropping empty pieces.
 *
 * @param text - The text.
 * @returns The pieces.
 */
function splitSpace(text: string): string[] {
  const out: string[] = [];
  let piece = "";
  for (const ch of text) {
    if (SPACE.has(ch)) {
      if (piece !== "") out.push(piece);
      piece = "";
    } else piece += ch;
  }
  if (piece !== "") out.push(piece);
  return out;
}

/**
 * ASCII letters lower-cased, everything else kept, as HTML lower-cases names.
 *
 * @param text - The text.
 * @returns The text with `A`–`Z` lower-cased.
 */
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}

/**
 * Whether `ch` is an ASCII letter.
 *
 * @param ch - One character, or `undefined`.
 * @returns Whether it is `A`–`Z` or `a`–`z`.
 */
function isAsciiLetter(ch: string | undefined): boolean {
  return ch !== undefined && ((ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z"));
}

/** Builds the tree as the tokenizer hands it tags and text. */
class TreeBuilder {
  /** The root. */
  readonly root = new HtmlElement("#document", new Map(), null);
  /** Open elements, root first; never longer than {@link MAX_OPEN}. */
  private readonly open: HtmlElement[] = [this.root];
  /** Text read since the last tag that changed the tree, not yet added. */
  private pending: string[] = [];

  /**
   * The innermost open element.
   *
   * @returns It.
   */
  private current(): HtmlElement {
    return this.open[this.open.length - 1] ?? this.root;
  }

  /**
   * Queues text for the innermost open element. Runs between tags are
   * joined once, when the next tag changes the tree, so a page cut into
   * many runs costs linear time.
   *
   * @param text - The decoded text.
   */
  text(text: string): void {
    if (text !== "") this.pending.push(text);
  }

  /** Adds the queued text to the innermost open element. */
  settle(): void {
    if (this.pending.length === 0) return;
    const text = this.pending.join("");
    this.pending = [];
    const parent = this.current();
    const last = parent.children[parent.children.length - 1];
    if (last !== undefined && last.type === "text") {
      parent.children[parent.children.length - 1] = {
        type: "text",
        text: last.text + text,
        parent,
      };
    } else parent.children.push({ type: "text", text, parent });
  }

  /**
   * Index of the nearest open element named in `names`, not looking past an
   * element named in `stop`.
   *
   * @param names - Names to find.
   * @param stop - Names that end the search.
   * @returns The index in the open list, or `-1`.
   */
  private find(names: ReadonlySet<string>, stop: ReadonlySet<string>): number {
    for (let i = this.open.length - 1; i > 0; i--) {
      const name = this.open[i]?.name ?? "";
      if (names.has(name)) return i;
      if (stop.has(name)) return -1;
    }
    return -1;
  }

  /**
   * Closes the open elements from index `at` inwards.
   *
   * @param at - The outermost element to close.
   */
  private closeFrom(at: number): void {
    if (at > 0) this.open.length = at;
  }

  /**
   * Closes what a new `name` element implies.
   *
   * @param name - The new element's name.
   */
  private implyEnds(name: string): void {
    if (CLOSES_P.has(name)) this.closeFrom(this.find(new Set(["p"]), SCOPE));
    if (name === "li") {
      this.closeFrom(this.find(new Set(["li"]), new Set([...SCOPE, "ul", "ol", "menu"])));
    } else if (name === "dt" || name === "dd") {
      this.closeFrom(this.find(new Set(["dt", "dd"]), new Set([...SCOPE, "dl"])));
    } else if (name === "option" || name === "optgroup") {
      if (this.current().name === "option") this.open.pop();
      if (name === "optgroup" && this.current().name === "optgroup") this.open.pop();
    } else if (name === "tr") {
      this.closeFrom(this.find(new Set(["tr"]), new Set(["#document", "table"])));
    } else if (name === "td" || name === "th") {
      this.closeFrom(this.find(new Set(["td", "th"]), new Set(["#document", "table", "tr"])));
    } else if (name === "thead" || name === "tbody" || name === "tfoot") {
      this.closeFrom(
        this.find(new Set(["thead", "tbody", "tfoot"]), new Set(["#document", "table"])),
      );
    }
  }

  /**
   * Opens an element (or adds a void one).
   *
   * @param name - The lower-cased name.
   * @param attributes - Its attributes.
   * @returns The element.
   */
  start(name: string, attributes: ReadonlyMap<string, string>): HtmlElement {
    this.settle();
    this.implyEnds(name);
    // Past the depth cap the innermost element closes, so the new one
    // becomes its sibling and every scan of the open list stays short.
    // That close is an end tag the page did not write, so what the new
    // element implies is read again from where it leaves the open list: a
    // closed `ul` no longer shields an outer `li`, as it would not if the
    // page had closed it.
    if (!VOID.has(name) && this.open.length >= MAX_OPEN) {
      this.open.pop();
      this.implyEnds(name);
    }
    const parent = this.current();
    const el = new HtmlElement(name, attributes, parent);
    parent.children.push(el);
    if (!VOID.has(name)) this.open.push(el);
    return el;
  }

  /**
   * Closes the nearest open element named `name`; ignored when none is open.
   *
   * @param name - The lower-cased name.
   */
  end(name: string): void {
    for (let i = this.open.length - 1; i > 0; i--) {
      if (this.open[i]?.name === name) {
        this.settle();
        this.open.length = i;
        return;
      }
    }
  }
}

/**
 * Reads a page into a tree. Never throws: anything it cannot read becomes
 * text or is dropped (see the module notes).
 *
 * @param html - The page's text.
 * @returns The root (`#document`), whose children are the page's top-level nodes.
 */
export function parseHtml(html: string): HtmlElement {
  const tree = new TreeBuilder();
  const n = html.length;
  let i = 0;
  let textStart = 0;
  const flush = (end: number): void => {
    if (end > textStart) tree.text(decodeHtmlEntities(html.slice(textStart, end)));
  };
  /**
   * Index just past the next `>`.
   *
   * @param from - Where to start looking.
   * @returns The index after the `>`, or the input's length when none follows.
   */
  const pastGt = (from: number): number => {
    const gt = html.indexOf(">", from);
    return gt < 0 ? n : gt + 1;
  };
  while (i < n) {
    const lt = html.indexOf("<", i);
    if (lt < 0) break;
    i = lt;
    const next = html[i + 1];
    if (html.startsWith("<!--", i)) {
      flush(i);
      const close = html.indexOf("-->", i + 4);
      i = close < 0 ? n : close + 3;
      textStart = i;
    } else if (next === "!" || next === "?") {
      flush(i);
      i = pastGt(i + 2);
      textStart = i;
    } else if (next === "/") {
      flush(i);
      if (isAsciiLetter(html[i + 2])) {
        let j = i + 2;
        while (j < n && !SPACE.has(html[j] ?? "") && html[j] !== "/" && html[j] !== ">") j++;
        const name = asciiLower(html.slice(i + 2, j));
        const end = html.indexOf(">", j);
        if (end < 0) {
          i = n;
        } else {
          tree.end(name);
          i = end + 1;
        }
      } else {
        i = pastGt(i + 2);
      }
      textStart = i;
    } else if (isAsciiLetter(next)) {
      const tag = readStartTag(html, i + 1);
      if (tag === undefined) {
        // Cut off by the end of the input: dropped.
        flush(i);
        i = n;
        textStart = n;
        break;
      }
      flush(i);
      tree.start(tag.name, tag.attributes);
      i = tag.end;
      textStart = i;
      if (RAW_TEXT.has(tag.name) && !VOID.has(tag.name)) {
        const close = rawTextEnd(html, i, tag.name);
        const raw = html.slice(i, close);
        tree.text(RCDATA.has(tag.name) ? decodeHtmlEntities(raw) : raw);
        tree.end(tag.name);
        i = close < n ? pastGt(close) : n;
        textStart = i;
      }
    } else {
      // A `<` that starts no tag is text.
      i++;
    }
  }
  flush(n);
  tree.settle();
  return tree.root;
}

/**
 * Where a raw text element's content ends: its own end tag, or the end of
 * the input.
 *
 * @param html - The page.
 * @param from - Where the content starts.
 * @param name - The element's name.
 * @returns The index of the end tag's `<`, or the input's length.
 */
function rawTextEnd(html: string, from: number, name: string): number {
  let at = html.indexOf("</", from);
  while (at >= 0) {
    const after = html[at + 2 + name.length];
    if (
      asciiLower(html.slice(at + 2, at + 2 + name.length)) === name &&
      (after === undefined || after === ">" || after === "/" || SPACE.has(after))
    ) {
      return at;
    }
    at = html.indexOf("</", at + 2);
  }
  return html.length;
}

/** A start tag the tokenizer read. */
interface StartTag {
  /** The lower-cased name. */
  name: string;
  /** Its attributes, first of each name kept. */
  attributes: Map<string, string>;
  /** Index just past its `>`. */
  end: number;
}

/**
 * Reads a start tag's name and attributes.
 *
 * @param html - The page.
 * @param from - Index of the name's first letter.
 * @returns The tag, or `undefined` when the input ends inside it.
 */
function readStartTag(html: string, from: number): StartTag | undefined {
  const n = html.length;
  let i = from;
  while (i < n && !SPACE.has(html[i] ?? "") && html[i] !== "/" && html[i] !== ">") i++;
  const name = asciiLower(html.slice(from, i));
  const attributes = new Map<string, string>();
  for (;;) {
    while (i < n && (SPACE.has(html[i] ?? "") || html[i] === "/")) i++;
    if (i >= n) return undefined;
    if (html[i] === ">") return { name, attributes, end: i + 1 };
    // An attribute name runs to white space, `/`, `>` or `=` (a leading `=`
    // belongs to the name).
    const nameStart = i;
    i++;
    while (
      i < n &&
      !SPACE.has(html[i] ?? "") &&
      html[i] !== "/" &&
      html[i] !== ">" &&
      html[i] !== "="
    ) {
      i++;
    }
    const attr = asciiLower(html.slice(nameStart, i));
    let j = i;
    while (j < n && SPACE.has(html[j] ?? "")) j++;
    let value = "";
    if (html[j] === "=") {
      j++;
      while (j < n && SPACE.has(html[j] ?? "")) j++;
      const quote = html[j];
      if (quote === '"' || quote === "'") {
        const close = html.indexOf(quote, j + 1);
        if (close < 0) return undefined;
        value = html.slice(j + 1, close);
        i = close + 1;
      } else {
        const start = j;
        while (j < n && !SPACE.has(html[j] ?? "") && html[j] !== ">") j++;
        value = html.slice(start, j);
        i = j;
      }
    }
    if (!attributes.has(attr)) attributes.set(attr, decodeHtmlEntities(value));
  }
}

/** How an attribute test compares. */
type AttrOp = "exists" | "=" | "*=" | "^=" | "$=" | "~=";

/** One `[name op "value"]` test. */
interface AttrTest {
  /** The lower-cased attribute name. */
  readonly name: string;
  /** The comparison. */
  readonly op: AttrOp;
  /** The value compared with (empty for `exists`). */
  readonly value: string;
}

/** One compound selector: a tag and the tests on one element. */
interface Compound {
  /** The lower-cased tag, or `undefined` for any. */
  readonly tag: string | undefined;
  /** Classes the element must have. */
  readonly classes: readonly string[];
  /** Ids the element must have. */
  readonly ids: readonly string[];
  /** Attribute tests. */
  readonly attrs: readonly AttrTest[];
}

/** How a compound relates to the one before it. */
type Combinator = "descendant" | "child";

/** A compound, and how it relates to the compound on its left. */
interface Step {
  /** The compound. */
  readonly compound: Compound;
  /** Its relation to the previous step; `undefined` for the first. */
  readonly combinator: Combinator | undefined;
}

/**
 * A parsed selector list, reusable across calls.
 *
 * Supported: type selectors and `*`; `.class`, `#id` and `[attr]`,
 * `[attr=v]`, `[attr*=v]`, `[attr^=v]`, `[attr$=v]` and `[attr~=v]` (values
 * quoted or bare); the descendant (space) and child (`>`) combinators; and
 * comma-separated lists. A backslash escapes the next character in a name.
 */
export class Selector {
  /** Each comma-separated alternative's steps, left to right. */
  private readonly alternatives: readonly (readonly Step[])[];

  /**
   * Wraps parsed alternatives.
   *
   * @param alternatives - The steps of each alternative.
   */
  constructor(alternatives: readonly (readonly Step[])[]) {
    this.alternatives = alternatives;
  }

  /**
   * Whether `el` matches any alternative.
   *
   * @param el - The element.
   * @returns Whether it matches.
   */
  matches(el: HtmlElement): boolean {
    return this.alternatives.some((steps) => matchesFrom(el, steps, steps.length - 1, new Map()));
  }
}

/**
 * Whether `el` matches steps `0..=at`, with step `at` on `el` itself.
 *
 * `failed` holds, per step, the elements already known not to match it, so a
 * descendant chain tries each pair once rather than every ancestor
 * combination.
 *
 * @param el - The element.
 * @param steps - The alternative's steps.
 * @param at - The step `el` must match.
 * @param failed - The pairs known not to match, by step.
 * @returns Whether it matches.
 */
function matchesFrom(
  el: HtmlElement,
  steps: readonly Step[],
  at: number,
  failed: Map<number, Set<HtmlElement>>,
): boolean {
  let known = failed.get(at);
  if (known?.has(el) === true) return false;
  const matched = stepMatches(el, steps, at, failed);
  if (!matched) {
    if (known === undefined) {
      known = new Set();
      failed.set(at, known);
    }
    known.add(el);
  }
  return matched;
}

/**
 * {@link matchesFrom} without the lookup in `failed`.
 *
 * @param el - The element.
 * @param steps - The alternative's steps.
 * @param at - The step `el` must match.
 * @param failed - The pairs known not to match, by step.
 * @returns Whether it matches.
 */
function stepMatches(
  el: HtmlElement,
  steps: readonly Step[],
  at: number,
  failed: Map<number, Set<HtmlElement>>,
): boolean {
  const step = steps[at];
  if (step === undefined || !matchesCompound(el, step.compound)) return false;
  if (at === 0) return true;
  if (step.combinator === "child") {
    const parent = el.parent;
    return (
      parent !== null && parent.name !== "#document" && matchesFrom(parent, steps, at - 1, failed)
    );
  }
  for (let up = el.parent; up !== null && up.name !== "#document"; up = up.parent) {
    if (matchesFrom(up, steps, at - 1, failed)) return true;
  }
  return false;
}

/**
 * Whether one element passes one compound's tests.
 *
 * @param el - The element.
 * @param c - The compound.
 * @returns Whether it passes.
 */
function matchesCompound(el: HtmlElement, c: Compound): boolean {
  if (c.tag !== undefined && el.name !== c.tag) return false;
  if (c.classes.length > 0) {
    const have = el.classes();
    if (!c.classes.every((cls) => have.includes(cls))) return false;
  }
  if (c.ids.some((id) => el.attr("id") !== id)) return false;
  return c.attrs.every((test) => {
    const value = el.attributes.get(test.name);
    if (value === undefined) return false;
    switch (test.op) {
      case "exists":
        return true;
      case "=":
        return value === test.value;
      case "*=":
        return test.value !== "" && value.includes(test.value);
      case "^=":
        return test.value !== "" && value.startsWith(test.value);
      case "$=":
        return test.value !== "" && value.endsWith(test.value);
      case "~=":
        return splitSpace(value).includes(test.value);
    }
  });
}

/**
 * Whether `ch` may appear unescaped in a selector name.
 *
 * @param ch - One character.
 * @returns Whether it is a letter, digit, `-`, `_` or non-ASCII.
 */
function isNameChar(ch: string): boolean {
  return /^[A-Za-z0-9_-]$/.test(ch) || ch.charCodeAt(0) >= 0x80;
}

/**
 * Parses a selector list in the supported subset (see {@link Selector}).
 *
 * @param text - The selector.
 * @returns The parsed selector.
 * @throws `SyntaxError` when it is empty or outside the subset.
 */
export function parseSelector(text: string): Selector {
  const chars = [...text];
  let i = 0;
  const fail = (why: string): never => {
    throw new SyntaxError(`selector ${JSON.stringify(text)}: ${why}`);
  };
  const skipSpace = (): boolean => {
    const start = i;
    while (i < chars.length && SPACE.has(chars[i] ?? "")) i++;
    return i > start;
  };
  const name = (): string => {
    let out = "";
    while (i < chars.length) {
      const ch = chars[i] ?? "";
      if (ch === "\\") {
        const escaped = chars[i + 1];
        if (escaped === undefined) fail("a trailing backslash");
        out += escaped;
        i += 2;
      } else if (isNameChar(ch)) {
        out += ch;
        i++;
      } else break;
    }
    if (out === "") fail(`a name expected at ${i}`);
    return out;
  };
  const attrTest = (): AttrTest => {
    i++; // `[`
    skipSpace();
    const attr = asciiLower(name());
    skipSpace();
    if (chars[i] === "]") {
      i++;
      return { name: attr, op: "exists", value: "" };
    }
    let op: AttrOp;
    const two = (chars[i] ?? "") + (chars[i + 1] ?? "");
    if (["*=", "^=", "$=", "~="].includes(two)) {
      op = two as AttrOp;
      i += 2;
    } else if (chars[i] === "=") {
      op = "=";
      i++;
    } else {
      return fail(`an attribute operator expected at ${i}`);
    }
    skipSpace();
    let value: string;
    const quote = chars[i];
    if (quote === '"' || quote === "'") {
      i++;
      value = "";
      while (i < chars.length && chars[i] !== quote) {
        if (chars[i] === "\\" && i + 1 < chars.length) i++;
        value += chars[i] ?? "";
        i++;
      }
      if (i >= chars.length) fail("an unterminated string");
      i++;
    } else {
      value = name();
    }
    skipSpace();
    if (chars[i] !== "]") fail(`\`]\` expected at ${i}`);
    i++;
    return { name: attr, op, value };
  };
  const compound = (): Compound => {
    let tag: string | undefined;
    const classes: string[] = [];
    const ids: string[] = [];
    const attrs: AttrTest[] = [];
    let any = false;
    if (chars[i] === "*") {
      i++;
      any = true;
    } else if (i < chars.length && isNameChar(chars[i] ?? "")) {
      tag = asciiLower(name());
      any = true;
    }
    for (;;) {
      const ch = chars[i];
      if (ch === ".") {
        i++;
        classes.push(name());
      } else if (ch === "#") {
        i++;
        ids.push(name());
      } else if (ch === "[") {
        attrs.push(attrTest());
      } else break;
      any = true;
    }
    if (!any) fail(`a selector expected at ${i}`);
    return { tag, classes, ids, attrs };
  };
  const alternatives: Step[][] = [];
  let steps: Step[] = [];
  let combinator: Combinator | undefined;
  skipSpace();
  for (;;) {
    steps.push({ compound: compound(), combinator });
    const spaced = skipSpace();
    const ch = chars[i];
    if (ch === undefined) break;
    if (ch === ",") {
      i++;
      alternatives.push(steps);
      steps = [];
      combinator = undefined;
      skipSpace();
      continue;
    }
    if (ch === ">") {
      i++;
      skipSpace();
      combinator = "child";
    } else if (spaced) {
      combinator = "descendant";
    } else {
      fail(`unexpected ${JSON.stringify(ch)} at ${i}`);
    }
  }
  alternatives.push(steps);
  return new Selector(alternatives);
}
