"""The HTML reader: the shared vectors (the same expected trees and matches the
TypeScript SDK checks), then seeded fuzzing of ``parse_html`` and ``select``
over ``fuzz/corpus/html_parse/`` against an independent oracle, as the fuzzing
ADR asks of a boundary outside the Rust workspace
(docs/adr/untrusted-input-fuzzing.md, decision 6).

The oracle is the TypeScript test's (``packages/plugin-sdk/scripts/
test-html.mjs``): structural invariants, a write-out and re-read round trip,
and single-compound selectors checked against an independent filter.
``FUZZ_SEED`` and ``FUZZ_ITERATIONS`` pick another run; a failure names the
seed, iteration and input that reproduce it.
"""

from __future__ import annotations

import json
import os
import random
import re
import sys
import unittest
from pathlib import Path
from typing import Any

from bookclerk_plugin_sdk.html_tree import (
    HtmlElement,
    HtmlNode,
    HtmlText,
    parse_html,
    parse_selector,
)

REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
VECTORS = (
    REPO_ROOT / "packages" / "plugin-sdk" / "scripts" / "fixtures" / "html-select-vectors.json"
)
CORPUS = REPO_ROOT / "fuzz" / "corpus" / "html_parse"
SEED = int(os.environ.get("FUZZ_SEED", str(0x4A7E)))
ITERATIONS = int(os.environ.get("FUZZ_ITERATIONS", "2000"))

VOID = {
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
}
RAW = {"iframe", "noembed", "noframes", "noscript", "script", "style", "textarea", "title", "xmp"}
RCDATA = {"textarea", "title"}


def js_string(text: str) -> str:
    """``JSON.stringify`` of a string, as the vectors write text."""
    return json.dumps(text, ensure_ascii=False)


def outline(node: HtmlNode) -> str:
    """One node as the vectors write it."""
    if isinstance(node, HtmlText):
        return js_string(node.text)
    attrs = ",".join(f"{k}={js_string(v)}" for k, v in node.attributes.items())
    inner = ",".join(outline(c) for c in node.children)
    return f"{node.name}{{{attrs}}}({inner})" if attrs else f"{node.name}({inner})"


def doc_outline(doc: HtmlElement) -> str:
    """The root's children as the vectors write them."""
    return ",".join(outline(c) for c in doc.children)


class SharedVectorTests(unittest.TestCase):
    """Trees and matches equal what the TypeScript SDK expects."""

    def setUp(self) -> None:
        self.vectors: dict[str, Any] = json.loads(VECTORS.read_text(encoding="utf-8"))

    def test_trees(self) -> None:
        for v in self.vectors["trees"]:
            self.assertEqual(doc_outline(parse_html(v["html"])), v["outline"], v["html"])

    def test_selects(self) -> None:
        for v in self.vectors["selects"]:
            got = []
            for el in parse_html(v["html"]).select(v["selector"]):
                row: dict[str, Any] = {"name": el.name, "text": el.text()}
                if v.get("attr"):
                    row["value"] = el.attr(v["attr"])
                got.append(row)
            self.assertEqual(got, v["expected"], f"{v['selector']} on {v['html']}")

    def test_errors(self) -> None:
        for s in self.vectors["errors"]:
            with self.assertRaises(ValueError, msg=s):
                parse_selector(s)


class ElementApiTests(unittest.TestCase):
    """The element API beyond what the vectors pin."""

    def test_element_api(self) -> None:
        doc = parse_html('<div class="a b"><p id=x>one <b>two</b></p>tail</div>')
        p = doc.select_first("#x")
        assert p is not None
        self.assertEqual(p.type, "element")
        self.assertEqual(p.text(), "one two")
        self.assertEqual([a.name for a in p.ancestors()], ["div", "#document"])
        div = doc.select_first("div")
        assert div is not None
        self.assertEqual(div.classes(), ["a", "b"])
        self.assertEqual([e.name for e in div.elements()], ["p"])
        self.assertEqual(p.attr("ID"), "x")
        self.assertIsNone(doc.select_first("nope"))
        reusable = parse_selector("b")
        self.assertEqual(len(doc.select(reusable)), 1)
        self.assertTrue(reusable.matches(doc.select("b")[0]))
        self.assertEqual(div.children[-1].type, "text")

    def test_deep_and_wide_pages(self) -> None:
        # Nesting deeper than the recursion limit still parses and selects.
        deep = parse_html("<div>" * 200_000 + "x")
        self.assertEqual(len(deep.select("div")), 200_000)
        self.assertEqual(deep.text(), "x")
        self.assertEqual(len(parse_html("<br>" * 200_000).select("br")), 200_000)
        # Patterns that would rescan the open elements, or re-copy a growing
        # text run, on every tag finish in linear time.
        busy = parse_html("<p><button>" + "<b>" * 50_000 + "<div>" * 50_000)
        self.assertEqual(len(busy.select("div")), 50_000)
        self.assertEqual(len(parse_html("a<!---->" * 200_000).text()), 200_000)
        self.assertEqual(len(parse_html("<i>" + "a</x>" * 200_000).text()), 200_000)
        # A descendant chain whose first step never matches tries each pair once.
        chain = ".missing div div div div div div div div"
        self.assertEqual(parse_html("<div>" * 400).select(chain), [])
        # A child chain as long as the nesting cap stays within the recursion limit.
        self.assertEqual(len(parse_html("<div>" * 500).select(" > ".join(["div"] * 500))), 1)
        # Matching keeps its own stack: a long chain needs no Python frames
        # per step, so a tracing wrapper (coverage, mutation testing) that
        # multiplies the frames of each call still fits.
        page = parse_html("<div>" * 500)
        long_chain = " > ".join(["div"] * 500)
        depth = 0
        frame = sys._getframe()
        while frame is not None:
            depth += 1
            frame = frame.f_back
        limit = sys.getrecursionlimit()
        sys.setrecursionlimit(depth + 100)
        try:
            self.assertEqual(len(page.select(long_chain)), 1)
            self.assertEqual(len(page.select("div div div")), 498)
        finally:
            sys.setrecursionlimit(limit)
        # The depth cap: the 512th open element closes before the next opens.
        capped = parse_html("<div>" * 600).select("div")
        self.assertEqual(len(capped[510].ancestors()), 511)
        self.assertIs(capped[511].parent, capped[509])
        # A list closed by the cap no longer shields its outer item.
        items = parse_html("<s>" * 507 + "<li><i><b><b><ul><li>x").select("li")
        self.assertEqual(len(items), 2)
        self.assertIs(items[1].parent, items[0].parent)
        self.assertEqual(items[1].text(), "x")


def check_tree(el: HtmlElement) -> None:
    """Structural invariants of a parsed tree."""
    prev_text = False
    if el.name in VOID:
        assert not el.children, f"void {el.name} holds children"
    for name in el.attributes:
        assert not re.search(r"[A-Z]", name), f"attribute name {name} not lower-cased"
    for child in el.children:
        assert child.parent is el, "a child's parent is not its holder"
        if isinstance(child, HtmlText):
            assert child.text != "", "empty text"
            assert not prev_text, "adjacent text runs"
            prev_text = True
        else:
            prev_text = False
            assert child.name and not re.search(r"[A-Z\t\n\f\r />]", child.name), child.name
            check_tree(child)


def escape_text(text: str) -> str:
    """Escapes text for the serializer."""
    return text.replace("&", "&amp;").replace("<", "&lt;")


def serialize(node: HtmlNode) -> str:
    """Writes a tree back out with every element closed."""
    if isinstance(node, HtmlText):
        return escape_text(node.text)
    attrs = "".join(
        f' {k}="{v.replace("&", "&amp;").replace(chr(34), "&quot;")}"'
        for k, v in node.attributes.items()
    )
    if node.name in VOID:
        return f"<{node.name}{attrs}>"
    if node.name in RAW:
        text = "".join(c.text for c in node.children if isinstance(c, HtmlText))
        inner = escape_text(text) if node.name in RCDATA else text
    else:
        inner = "".join(serialize(c) for c in node.children)
    return f"<{node.name}{attrs}>{inner}</{node.name}>"


def all_elements(el: HtmlElement) -> list[HtmlElement]:
    """Every element under ``el``, in document order."""
    out: list[HtmlElement] = []
    for child in el.children:
        if isinstance(child, HtmlElement):
            out.append(child)
            out.extend(all_elements(child))
    return out


def passes(el: HtmlElement, c: dict[str, Any]) -> bool:
    """An independent check of one compound written as data."""
    if c.get("tag") and el.name != c["tag"]:
        return False
    classes = [p for p in re.split(r"[\t\n\f\r ]+", el.attributes.get("class", "")) if p]
    if c.get("cls") and c["cls"] not in classes:
        return False
    if c.get("id") and el.attributes.get("id") != c["id"]:
        return False
    if c.get("attr"):
        a = c["attr"]
        value = el.attributes.get(a["name"])
        if value is None:
            return False
        if a["op"] == "=" and value != a["value"]:
            return False
        if a["op"] == "*=" and (a["value"] == "" or a["value"] not in value):
            return False
    return True


def compound_text(c: dict[str, Any]) -> str:
    """Writes a compound as selector text."""
    s = c.get("tag") or ("" if c.get("cls") or c.get("id") or c.get("attr") else "*")
    if c.get("cls"):
        s += f".{c['cls']}"
    if c.get("attr"):
        a = c["attr"]
        s += f'[{a["name"]}{a["op"]}"{a["value"]}"]' if a["op"] else f"[{a['name']}]"
    return s


IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_-]*")


def ident(v: str | None) -> str | None:
    """``v`` when it is a plain selector identifier."""
    return v if v is not None and IDENT.fullmatch(v) else None


def check(html: str, rng: random.Random) -> None:
    """Checks one input against the oracle."""
    doc = parse_html(html)
    check_tree(doc)
    out = "".join(serialize(c) for c in doc.children)
    again = parse_html(out)
    assert doc_outline(again) == doc_outline(doc), f"round trip through {out!r}"
    elements = all_elements(doc)
    sample = rng.choice(elements) if elements else None
    c: dict[str, Any] = {}
    if sample is not None and rng.random() < 0.6 and ident(sample.name):
        c["tag"] = sample.name
    if sample is not None:
        cls = ident(rng.choice([*sample.classes(), None]))
        if cls and rng.random() < 0.5:
            c["cls"] = cls
    if sample is not None and rng.random() < 0.4:
        names = [n for n in sample.attributes if ident(n)]
        name = rng.choice(names) if names else None
        value = sample.attributes.get(name) if name else None
        if name and value is not None and not re.search(r'["\\\n\r\f]', value):
            op = rng.choice([None, "=", "*="])
            c["attr"] = {"name": name, "op": op, "value": value[:3] if op == "*=" else value}
    text = compound_text(c)
    got = doc.select(text)
    want = [el for el in elements if passes(el, c)]
    assert [id(e) for e in got] == [id(e) for e in want], f"selector {text}"
    selector_list = f"{text} {rng.choice(['*', 'div', 'a', 'span'])}, {text}"
    many = doc.select(selector_list)
    assert len({id(e) for e in many}) == len(many), f"{selector_list} selected an element twice"
    index = {id(e): k for k, e in enumerate(elements)}
    order = [index[id(e)] for e in many]
    assert order == sorted(order), f"{selector_list} out of document order"


FRAGMENTS = [
    "<p>", "</p>", "<li>", "<ul>", "</ul>", "<td>", "<tr>", "<table>", "</table>", "<br>",
    "<img src=x>", "<script>", "</script>", "<title>", "</title>", "<!--", "-->", "<!x>",
    "</>", "< ", "&amp;", "&#x41;", "&bogus;", '"', "'", "=", ">", "<div class='a b'>",
    "</div>", '<a href="/x/y">', "</a>", "<option>", "<dt>", "<dd>", "<textarea>",
    "</textarea>", "<DIV ID=Q>", "<input value=v/>", "\u0000", "é", "\t", "<b>", "</b>",
]  # fmt: skip


def mutate(seed: str, rng: random.Random) -> str:
    """One mutation of a seed."""
    s = seed
    if len(s) > 16384:
        at = rng.randrange(len(s) - 4096)
        s = s[at : at + 4096]
    for _ in range(1 + rng.randrange(4)):
        at = rng.randrange(len(s) + 1)
        roll = rng.random()
        if roll < 0.5:
            s = s[:at] + rng.choice(FRAGMENTS) + s[at:]
        elif roll < 0.8:
            s = s[:at] + s[at + 1 + rng.randrange(8) :]
        else:
            s = s[:at] + chr(rng.randrange(128)) + s[at + 1 :]
    return s


class FuzzTests(unittest.TestCase):
    """The corpus replayed, then mutated, against the oracle."""

    def test_corpus_and_mutations(self) -> None:
        corpus = [
            (p.name, p.read_text(encoding="utf-8")) for p in sorted(CORPUS.iterdir()) if p.is_file()
        ]
        self.assertGreaterEqual(len(corpus), 10, "the html_parse corpus is present")
        rng = random.Random(SEED)
        # The oracle's helpers recurse a few frames per level, and a seed
        # nests as deep as the parser's cap (512), past Python's default
        # limit of 1000 frames.
        limit = sys.getrecursionlimit()
        sys.setrecursionlimit(max(limit, 5000))
        self.addCleanup(sys.setrecursionlimit, limit)
        for name, html in corpus:
            try:
                check(html, rng)
            except AssertionError as err:
                self.fail(f"seed {name}: {err}")
        for i in range(ITERATIONS):
            name, seed = rng.choice(corpus)
            data = mutate(seed, rng)
            try:
                check(data, rng)
            except AssertionError as err:
                self.fail(f"FUZZ_SEED={SEED} iteration {i} (from {name}) input {data!r}: {err}")


if __name__ == "__main__":
    unittest.main()
