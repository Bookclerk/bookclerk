"""A small, tolerant HTML reader for store pages.

A tree of elements and text, and a CSS selector subset to find things in it.
Guests that scrape a store's HTML (catalog grids, product pages, account
pages) run it inside the isolate, where no DOM exists. The reader is sans-IO:
:func:`parse_html` takes the page's text and never raises, so the fuzz tests
drive the same code a guest does. It is a line-by-line port of the
TypeScript SDK's ``html`` module, and both check the shared vectors in
``packages/plugin-sdk/scripts/fixtures/html-select-vectors.json``. Inside a
workerd isolate, import it as ``from bookclerk_plugin_sdk.html_tree import
...`` (the module is not named ``html`` so it never shadows the standard
library's).

Tree building follows the common HTML rules a store page relies on, not the
whole HTML5 algorithm:

- void elements (``br``, ``img``, ``input``, ``meta``, ...) never hold
  children;
- ``script``, ``style``, ``textarea``, ``title`` and the other raw text
  elements hold their text up to their own end tag (only ``textarea`` and
  ``title`` decode references in it);
- a new ``li``, ``dt``/``dd``, ``option``, ``tr``, ``td``/``th`` or table
  section, and a block element after an open ``p``, close the element they
  imply;
- an end tag closes the nearest open element of that name, and one with no
  open element is ignored;
- comments, doctypes and processing instructions are dropped, and a tag cut
  off by the end of the input is dropped too;
- at most 512 elements are open at once: past that, a start tag closes the
  innermost element first, so the new element becomes its sibling.

Character references that end in ``;`` decode in text and attribute values
(see :func:`~bookclerk_plugin_sdk.storefront.decode_html_entities`). Tag and
attribute names are lower-cased; the first of two attributes with one name
wins.
"""

from __future__ import annotations

import re
from collections.abc import Iterator
from dataclasses import dataclass
from typing import Literal, NoReturn, Union

from .storefront import decode_html_entities

__all__ = [
    "HtmlElement",
    "HtmlNode",
    "HtmlText",
    "Selector",
    "parse_html",
    "parse_selector",
]

_VOID = frozenset(
    {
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
)
"""Elements that never hold children."""

_RAW_TEXT = frozenset(
    {"iframe", "noembed", "noframes", "noscript", "script", "style", "textarea", "title", "xmp"}
)
"""Elements whose content is text up to their own end tag."""

_RCDATA = frozenset({"textarea", "title"})
"""Raw text elements whose text decodes references."""

_CLOSES_P = frozenset(
    {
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
    }
)
"""Elements whose start closes an open ``p``."""

_SCOPE = frozenset({"#document", "html", "body", "table", "td", "th", "caption", "button"})
"""Elements an implied end does not look past."""

_MAX_OPEN = 512
"""The most elements open at once, the root included.

A start tag past it closes the innermost element first (as browsers cap
nesting), so the implied-end and end-tag scans of the open list stay bounded
and a page nested without end costs linear time.
"""

_SPACE = frozenset("\t\n\f\r ")
"""ASCII white space, as HTML defines it."""

_NAME_CHAR = re.compile(r"[A-Za-z0-9_-]")
"""An ASCII character allowed unescaped in a selector name."""


@dataclass(eq=False)
class HtmlText:
    """A run of text in the tree.

    Attributes:
        text: The text, references decoded.
        parent: The element holding it.
    """

    text: str
    parent: HtmlElement

    @property
    def type(self) -> Literal["text"]:
        """Always ``"text"``."""
        return "text"


HtmlNode = Union["HtmlElement", HtmlText]
"""An element, or text."""


class HtmlElement:
    """An element: its name, attributes and children.

    Attributes:
        name: The lower-cased tag name; the root of a parsed page is
            ``#document``.
        parent: The parent element; ``None`` only for the root.
        attributes: Attributes by lower-cased name, values decoded.
        children: Child elements and text, in order.
    """

    def __init__(self, name: str, attributes: dict[str, str], parent: HtmlElement | None) -> None:
        """Makes an element.

        Args:
            name: The lower-cased tag name.
            attributes: Its attributes.
            parent: The parent element, or ``None`` for a root.
        """
        self.name = name
        self.attributes = attributes
        self.parent = parent
        self.children: list[HtmlNode] = []

    @property
    def type(self) -> Literal["element"]:
        """Always ``"element"``."""
        return "element"

    def attr(self, name: str) -> str | None:
        """One attribute's value.

        Args:
            name: The attribute name, any case.

        Returns:
            The decoded value, or ``None`` when absent.
        """
        return self.attributes.get(_ascii_lower(name))

    def classes(self) -> list[str]:
        """The element's class names.

        Returns:
            The ``class`` attribute split on white space.
        """
        return _split_space(self.attr("class") or "")

    def text(self) -> str:
        """All the text under the element, in order, as written.

        Raw text such as a script's is included.

        Returns:
            The text.
        """
        out: list[str] = []
        stack: list[HtmlNode] = [self]
        while stack:
            node = stack.pop()
            if isinstance(node, HtmlText):
                out.append(node.text)
            else:
                stack.extend(reversed(node.children))
        return "".join(out)

    def elements(self) -> list[HtmlElement]:
        """The child elements, without text.

        Returns:
            The elements, in order.
        """
        return [c for c in self.children if isinstance(c, HtmlElement)]

    def ancestors(self) -> list[HtmlElement]:
        """The ancestors, nearest first, ending with the root.

        Returns:
            The ancestors.
        """
        out: list[HtmlElement] = []
        at = self.parent
        while at is not None:
            out.append(at)
            at = at.parent
        return out

    def select(self, selector: str | Selector) -> list[HtmlElement]:
        """Every descendant element matching ``selector``, in document order.

        Each element is listed once. Ancestors above this element count for
        descendant combinators, as in a browser's ``querySelectorAll``.

        Args:
            selector: A selector in the supported subset (see
                :func:`parse_selector`).

        Returns:
            The matching elements.

        Raises:
            ValueError: When the selector is outside the subset.
        """
        parsed = parse_selector(selector) if isinstance(selector, str) else selector
        out: list[HtmlElement] = []
        stack: list[HtmlElement] = list(reversed(self.elements()))
        while stack:
            el = stack.pop()
            if parsed.matches(el):
                out.append(el)
            stack.extend(reversed(el.elements()))
        return out

    def select_first(self, selector: str | Selector) -> HtmlElement | None:
        """The first descendant element matching ``selector``.

        Args:
            selector: A selector in the supported subset.

        Returns:
            The element, or ``None``.

        Raises:
            ValueError: When the selector is outside the subset.
        """
        found = self.select(selector)
        return found[0] if found else None


def _split_space(text: str) -> list[str]:
    """Splits on ASCII white space, dropping empty pieces.

    Args:
        text: The text.

    Returns:
        The pieces.
    """
    out: list[str] = []
    piece: list[str] = []
    for ch in text:
        if ch in _SPACE:
            if piece:
                out.append("".join(piece))
            piece = []
        else:
            piece.append(ch)
    if piece:
        out.append("".join(piece))
    return out


def _ascii_lower(text: str) -> str:
    """ASCII letters lower-cased, everything else kept, as HTML lower-cases names.

    Args:
        text: The text.

    Returns:
        The text with ``A``-``Z`` lower-cased.
    """
    return re.sub(r"[A-Z]", lambda m: chr(ord(m.group(0)) + 32), text)


def _is_ascii_letter(ch: str) -> bool:
    """Whether ``ch`` is an ASCII letter.

    Args:
        ch: One character, or ``""`` past the end.

    Returns:
        Whether it is ``A``-``Z`` or ``a``-``z``.
    """
    return ch != "" and ("a" <= ch <= "z" or "A" <= ch <= "Z")


def _at(text: str, i: int) -> str:
    """The character at ``i``, or ``""`` past the end.

    Args:
        text: The text.
        i: The index.

    Returns:
        One character, or ``""``.
    """
    return text[i] if 0 <= i < len(text) else ""


class _TreeBuilder:
    """Builds the tree as the tokenizer hands it tags and text."""

    def __init__(self) -> None:
        """Starts an empty tree."""
        self.root = HtmlElement("#document", {}, None)
        self._open: list[HtmlElement] = [self.root]
        self._pending: list[str] = []

    def _current(self) -> HtmlElement:
        """The innermost open element."""
        return self._open[-1]

    def text(self, text: str) -> None:
        """Queues text for the innermost open element.

        Runs between tags are joined once, when the next tag changes the
        tree, so a page cut into many runs costs linear time.

        Args:
            text: The decoded text.
        """
        if text != "":
            self._pending.append(text)

    def settle(self) -> None:
        """Adds the queued text to the innermost open element."""
        if not self._pending:
            return
        text = "".join(self._pending)
        self._pending = []
        parent = self._current()
        last = parent.children[-1] if parent.children else None
        if isinstance(last, HtmlText):
            parent.children[-1] = HtmlText(last.text + text, parent)
        else:
            parent.children.append(HtmlText(text, parent))

    def _find(self, names: frozenset[str], stop: frozenset[str]) -> int:
        """Index of the nearest open element named in ``names``.

        Args:
            names: Names to find.
            stop: Names that end the search.

        Returns:
            The index in the open list, or ``-1``.
        """
        for i in range(len(self._open) - 1, 0, -1):
            name = self._open[i].name
            if name in names:
                return i
            if name in stop:
                return -1
        return -1

    def _close_from(self, at: int) -> None:
        """Closes the open elements from index ``at`` inwards.

        Args:
            at: The outermost element to close; ``-1`` closes nothing.
        """
        if at > 0:
            del self._open[at:]

    def _imply_ends(self, name: str) -> None:
        """Closes what a new ``name`` element implies.

        Args:
            name: The new element's name.
        """
        if name in _CLOSES_P:
            self._close_from(self._find(frozenset({"p"}), _SCOPE))
        if name == "li":
            self._close_from(self._find(frozenset({"li"}), _SCOPE | {"ul", "ol", "menu"}))
        elif name in ("dt", "dd"):
            self._close_from(self._find(frozenset({"dt", "dd"}), _SCOPE | {"dl"}))
        elif name in ("option", "optgroup"):
            if self._current().name == "option":
                self._open.pop()
            if name == "optgroup" and self._current().name == "optgroup":
                self._open.pop()
        elif name == "tr":
            self._close_from(self._find(frozenset({"tr"}), frozenset({"#document", "table"})))
        elif name in ("td", "th"):
            self._close_from(
                self._find(frozenset({"td", "th"}), frozenset({"#document", "table", "tr"}))
            )
        elif name in ("thead", "tbody", "tfoot"):
            self._close_from(
                self._find(
                    frozenset({"thead", "tbody", "tfoot"}), frozenset({"#document", "table"})
                )
            )

    def start(self, name: str, attributes: dict[str, str]) -> HtmlElement:
        """Opens an element (or adds a void one).

        Args:
            name: The lower-cased name.
            attributes: Its attributes.

        Returns:
            The element.
        """
        self.settle()
        self._imply_ends(name)
        # Past the depth cap the innermost element closes, so the new one
        # becomes its sibling and every scan of the open list stays short.
        # That close is an end tag the page did not write, so what the new
        # element implies is read again from where it leaves the open list:
        # a closed `ul` no longer shields an outer `li`, as it would not if
        # the page had closed it.
        if name not in _VOID and len(self._open) >= _MAX_OPEN:
            self._open.pop()
            self._imply_ends(name)
        parent = self._current()
        el = HtmlElement(name, attributes, parent)
        parent.children.append(el)
        if name not in _VOID:
            self._open.append(el)
        return el

    def end(self, name: str) -> None:
        """Closes the nearest open element named ``name``; ignored when none is open.

        Args:
            name: The lower-cased name.
        """
        for i in range(len(self._open) - 1, 0, -1):
            if self._open[i].name == name:
                self.settle()
                del self._open[i:]
                return


def parse_html(html: str) -> HtmlElement:
    """Reads a page into a tree.

    Never raises: anything it cannot read becomes text or is dropped (see
    the module notes).

    Args:
        html: The page's text.

    Returns:
        The root (``#document``), whose children are the page's top-level
        nodes.
    """
    tree = _TreeBuilder()
    n = len(html)
    i = 0
    text_start = 0

    def flush(end: int) -> None:
        if end > text_start:
            tree.text(decode_html_entities(html[text_start:end]))

    def past_gt(start: int) -> int:
        gt = html.find(">", start)
        return n if gt < 0 else gt + 1

    while i < n:
        lt = html.find("<", i)
        if lt < 0:
            break
        i = lt
        nxt = _at(html, i + 1)
        if html.startswith("<!--", i):
            flush(i)
            close = html.find("-->", i + 4)
            i = n if close < 0 else close + 3
            text_start = i
        elif nxt in ("!", "?"):
            flush(i)
            i = past_gt(i + 2)
            text_start = i
        elif nxt == "/":
            flush(i)
            if _is_ascii_letter(_at(html, i + 2)):
                j = i + 2
                while j < n and html[j] not in _SPACE and html[j] != "/" and html[j] != ">":
                    j += 1
                name = _ascii_lower(html[i + 2 : j])
                end = html.find(">", j)
                if end < 0:
                    i = n
                else:
                    tree.end(name)
                    i = end + 1
            else:
                i = past_gt(i + 2)
            text_start = i
        elif _is_ascii_letter(nxt):
            tag = _read_start_tag(html, i + 1)
            if tag is None:
                # Cut off by the end of the input: dropped.
                flush(i)
                i = n
                text_start = n
                break
            flush(i)
            tree.start(tag.name, tag.attributes)
            i = tag.end
            text_start = i
            if tag.name in _RAW_TEXT and tag.name not in _VOID:
                close = _raw_text_end(html, i, tag.name)
                raw = html[i:close]
                tree.text(decode_html_entities(raw) if tag.name in _RCDATA else raw)
                tree.end(tag.name)
                i = past_gt(close) if close < n else n
                text_start = i
        else:
            # A `<` that starts no tag is text.
            i += 1
    flush(n)
    tree.settle()
    return tree.root


def _raw_text_end(html: str, start: int, name: str) -> int:
    """Where a raw text element's content ends.

    Args:
        html: The page.
        start: Where the content starts.
        name: The element's name.

    Returns:
        The index of its own end tag's ``<``, or the input's length.
    """
    at = html.find("</", start)
    while at >= 0:
        after = _at(html, at + 2 + len(name))
        if _ascii_lower(html[at + 2 : at + 2 + len(name)]) == name and (
            after in ("", ">", "/") or after in _SPACE
        ):
            return at
        at = html.find("</", at + 2)
    return len(html)


@dataclass
class _StartTag:
    """A start tag the tokenizer read.

    Attributes:
        name: The lower-cased name.
        attributes: Its attributes, first of each name kept.
        end: Index just past its ``>``.
    """

    name: str
    attributes: dict[str, str]
    end: int


def _read_start_tag(html: str, start: int) -> _StartTag | None:
    """Reads a start tag's name and attributes.

    Args:
        html: The page.
        start: Index of the name's first letter.

    Returns:
        The tag, or ``None`` when the input ends inside it.
    """
    n = len(html)
    i = start
    while i < n and html[i] not in _SPACE and html[i] != "/" and html[i] != ">":
        i += 1
    name = _ascii_lower(html[start:i])
    attributes: dict[str, str] = {}
    while True:
        while i < n and (html[i] in _SPACE or html[i] == "/"):
            i += 1
        if i >= n:
            return None
        if html[i] == ">":
            return _StartTag(name, attributes, i + 1)
        # An attribute name runs to white space, `/`, `>` or `=` (a leading
        # `=` belongs to the name).
        name_start = i
        i += 1
        while i < n and html[i] not in _SPACE and html[i] not in ("/", ">", "="):
            i += 1
        attr = _ascii_lower(html[name_start:i])
        j = i
        while j < n and html[j] in _SPACE:
            j += 1
        value = ""
        if _at(html, j) == "=":
            j += 1
            while j < n and html[j] in _SPACE:
                j += 1
            quote = _at(html, j)
            if quote in ('"', "'"):
                close = html.find(quote, j + 1)
                if close < 0:
                    return None
                value = html[j + 1 : close]
                i = close + 1
            else:
                value_start = j
                while j < n and html[j] not in _SPACE and html[j] != ">":
                    j += 1
                value = html[value_start:j]
                i = j
        if attr not in attributes:
            attributes[attr] = decode_html_entities(value)


_AttrOp = Literal["exists", "=", "*=", "^=", "$=", "~="]
"""How an attribute test compares."""


@dataclass(frozen=True)
class _AttrTest:
    """One ``[name op "value"]`` test.

    Attributes:
        name: The lower-cased attribute name.
        op: The comparison.
        value: The value compared with (empty for ``exists``).
    """

    name: str
    op: _AttrOp
    value: str


@dataclass(frozen=True)
class _Compound:
    """One compound selector: a tag and the tests on one element.

    Attributes:
        tag: The lower-cased tag, or ``None`` for any.
        classes: Classes the element must have.
        ids: Ids the element must have.
        attrs: Attribute tests.
    """

    tag: str | None
    classes: tuple[str, ...]
    ids: tuple[str, ...]
    attrs: tuple[_AttrTest, ...]


_Combinator = Literal["descendant", "child"]
"""How a compound relates to the one before it."""


@dataclass(frozen=True)
class _Step:
    """A compound, and how it relates to the compound on its left.

    Attributes:
        compound: The compound.
        combinator: Its relation to the previous step; ``None`` for the first.
    """

    compound: _Compound
    combinator: _Combinator | None


class Selector:
    """A parsed selector list, reusable across calls.

    Supported: type selectors and ``*``; ``.class``, ``#id`` and ``[attr]``,
    ``[attr=v]``, ``[attr*=v]``, ``[attr^=v]``, ``[attr$=v]`` and
    ``[attr~=v]`` (values quoted or bare); the descendant (space) and child
    (``>``) combinators; and comma-separated lists. A backslash escapes the
    next character in a name.
    """

    def __init__(self, alternatives: list[list[_Step]]) -> None:
        """Wraps parsed alternatives.

        Args:
            alternatives: The steps of each comma-separated alternative,
                left to right.
        """
        self._alternatives = alternatives

    def matches(self, el: HtmlElement) -> bool:
        """Whether ``el`` matches any alternative.

        Args:
            el: The element.

        Returns:
            Whether it matches.
        """
        return any(_matches_from(el, steps, len(steps) - 1, set()) for steps in self._alternatives)


def _matches_from(
    el: HtmlElement, steps: list[_Step], at: int, failed: set[tuple[int, int]]
) -> bool:
    """Whether ``el`` matches steps ``0..=at``, with step ``at`` on ``el`` itself.

    ``failed`` holds the ``(step, element)`` pairs already known not to match,
    so a descendant chain tries each pair once rather than every ancestor
    combination. The search keeps its own stack instead of recursing, so
    neither a selector as long as the nesting cap nor a tracing wrapper
    around this function (a coverage or mutation tool) reaches the
    recursion limit.

    Args:
        el: The element.
        steps: The alternative's steps.
        at: The step ``el`` must match.
        failed: The pairs known not to match, as ``(step, id(element))``.

    Returns:
        Whether it matches.
    """
    first = _enter_step(el, steps, at, failed)
    if isinstance(first, bool):
        return first
    # Each entry: the pair being tried, its step, and the elements still to
    # try for the step before it.
    stack = [first]
    while stack:
        key, step_at, candidates = stack[-1]
        nxt = next(candidates, None)
        if nxt is None:
            failed.add(key)
            stack.pop()
            continue
        entered = _enter_step(nxt, steps, step_at - 1, failed)
        if entered is True:
            return True
        if entered is not False:
            stack.append(entered)
    return False


def _enter_step(
    el: HtmlElement, steps: list[_Step], at: int, failed: set[tuple[int, int]]
) -> bool | tuple[tuple[int, int], int, Iterator[HtmlElement]]:
    """Starts matching step ``at`` on ``el``.

    Args:
        el: The element.
        steps: The alternative's steps.
        at: The step ``el`` must match.
        failed: The pairs known not to match, as ``(step, id(element))``.

    Returns:
        ``True`` when ``el`` matches step ``at`` and ``at`` is the first
        step; ``False`` when the pair is known to fail or ``el`` fails the
        step's compound (the pair is then recorded in ``failed``);
        otherwise the pair's key, ``at``, and the elements to try for step
        ``at - 1``: the parent for a child combinator, every ancestor
        below the document for a descendant one.
    """
    key = (at, id(el))
    if key in failed:
        return False
    step = steps[at]
    if not _matches_compound(el, step.compound):
        failed.add(key)
        return False
    if at == 0:
        return True
    if step.combinator == "child":
        parent = el.parent
        if parent is not None and parent.name != "#document":
            return key, at, iter((parent,))
        return key, at, iter(())
    return key, at, _ancestors_below_document(el)


def _ancestors_below_document(el: HtmlElement) -> Iterator[HtmlElement]:
    """Yields ``el``'s ancestors, nearest first, stopping at the document.

    Args:
        el: The element.

    Yields:
        Each ancestor element, never the ``#document`` root.
    """
    up = el.parent
    while up is not None and up.name != "#document":
        yield up
        up = up.parent


def _matches_compound(el: HtmlElement, c: _Compound) -> bool:
    """Whether one element passes one compound's tests.

    Args:
        el: The element.
        c: The compound.

    Returns:
        Whether it passes.
    """
    if c.tag is not None and el.name != c.tag:
        return False
    if c.classes:
        have = el.classes()
        if not all(cls in have for cls in c.classes):
            return False
    if any(el.attr("id") != i for i in c.ids):
        return False
    for test in c.attrs:
        value = el.attributes.get(test.name)
        if value is None:
            return False
        if test.op == "exists":
            continue
        if test.op == "=":
            ok = value == test.value
        elif test.op == "*=":
            ok = test.value != "" and test.value in value
        elif test.op == "^=":
            ok = test.value != "" and value.startswith(test.value)
        elif test.op == "$=":
            ok = test.value != "" and value.endswith(test.value)
        else:
            ok = test.value in _split_space(value)
        if not ok:
            return False
    return True


def _is_name_char(ch: str) -> bool:
    """Whether ``ch`` may appear unescaped in a selector name.

    Args:
        ch: One character.

    Returns:
        Whether it is a letter, digit, ``-``, ``_`` or non-ASCII.
    """
    return ch != "" and (_NAME_CHAR.fullmatch(ch) is not None or ord(ch) >= 0x80)


def parse_selector(text: str) -> Selector:
    """Parses a selector list in the supported subset (see :class:`Selector`).

    Args:
        text: The selector.

    Returns:
        The parsed selector.

    Raises:
        ValueError: When it is empty or outside the subset.
    """
    chars = text
    pos = [0]

    def fail(why: str) -> NoReturn:
        raise ValueError(f"selector {text!r}: {why}")

    def ch_at(k: int) -> str:
        return _at(chars, k)

    def skip_space() -> bool:
        begin = pos[0]
        while pos[0] < len(chars) and chars[pos[0]] in _SPACE:
            pos[0] += 1
        return pos[0] > begin

    def name() -> str:
        out: list[str] = []
        while pos[0] < len(chars):
            ch = chars[pos[0]]
            if ch == "\\":
                escaped = ch_at(pos[0] + 1)
                if escaped == "":
                    fail("a trailing backslash")
                out.append(escaped)
                pos[0] += 2
            elif _is_name_char(ch):
                out.append(ch)
                pos[0] += 1
            else:
                break
        if not out:
            fail(f"a name expected at {pos[0]}")
        return "".join(out)

    def attr_test() -> _AttrTest:
        pos[0] += 1  # `[`
        skip_space()
        attr = _ascii_lower(name())
        skip_space()
        if ch_at(pos[0]) == "]":
            pos[0] += 1
            return _AttrTest(attr, "exists", "")
        op: _AttrOp
        two = ch_at(pos[0]) + ch_at(pos[0] + 1)
        if two == "*=":
            op = "*="
        elif two == "^=":
            op = "^="
        elif two == "$=":
            op = "$="
        elif two == "~=":
            op = "~="
        elif ch_at(pos[0]) == "=":
            op = "="
        else:
            fail(f"an attribute operator expected at {pos[0]}")
        pos[0] += 1 if op == "=" else 2
        skip_space()
        quote = ch_at(pos[0])
        if quote in ('"', "'"):
            pos[0] += 1
            value: list[str] = []
            while pos[0] < len(chars) and chars[pos[0]] != quote:
                if chars[pos[0]] == "\\" and pos[0] + 1 < len(chars):
                    pos[0] += 1
                value.append(chars[pos[0]])
                pos[0] += 1
            if pos[0] >= len(chars):
                fail("an unterminated string")
            pos[0] += 1
            joined = "".join(value)
        else:
            joined = name()
        skip_space()
        if ch_at(pos[0]) != "]":
            fail(f"`]` expected at {pos[0]}")
        pos[0] += 1
        return _AttrTest(attr, op, joined)

    def compound() -> _Compound:
        tag: str | None = None
        classes: list[str] = []
        ids: list[str] = []
        attrs: list[_AttrTest] = []
        found = False
        if ch_at(pos[0]) == "*":
            pos[0] += 1
            found = True
        elif _is_name_char(ch_at(pos[0])):
            tag = _ascii_lower(name())
            found = True
        while True:
            ch = ch_at(pos[0])
            if ch == ".":
                pos[0] += 1
                classes.append(name())
            elif ch == "#":
                pos[0] += 1
                ids.append(name())
            elif ch == "[":
                attrs.append(attr_test())
            else:
                break
            found = True
        if not found:
            fail(f"a selector expected at {pos[0]}")
        return _Compound(tag, tuple(classes), tuple(ids), tuple(attrs))

    alternatives: list[list[_Step]] = []
    steps: list[_Step] = []
    combinator: _Combinator | None = None
    skip_space()
    while True:
        steps.append(_Step(compound(), combinator))
        spaced = skip_space()
        ch = ch_at(pos[0])
        if ch == "":
            break
        if ch == ",":
            pos[0] += 1
            alternatives.append(steps)
            steps = []
            combinator = None
            skip_space()
            continue
        if ch == ">":
            pos[0] += 1
            skip_space()
            combinator = "child"
        elif spaced:
            combinator = "descendant"
        else:
            fail(f"unexpected {ch!r} at {pos[0]}")
    alternatives.append(steps)
    return Selector(alternatives)
