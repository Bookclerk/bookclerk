"""Seeded mutation fuzzing of the theme check.

The TypeScript SDK's ``scripts/fuzz-theme.mjs`` holds its own check to the
same oracle, over the same seeds: ``theme-cases.json`` and
``fuzz/corpus/theme_package``. The oracle:

- a ``theme.json`` is accepted only when it fits the published JSON schema
  (``crates/bookclerk-theme/schema/theme.json``), its fonts, description and
  paths fit a grammar written here, and its text is readable by this file's
  own WCAG formula. It is refused for its shape only when it does not fit,
  and for a contrast only when the formula finds the same number;
- a logo put together here gives the answer its parts call for, and an
  accepted one with any byte changed, added or cut is not well formed.
"""

from __future__ import annotations

import base64
import json
import random
import re
import string
import struct
from collections import Counter
from pathlib import Path
from typing import Any

from bookclerk_plugin_sdk._theme import check_theme, logo_problem
from bookclerk_plugin_sdk._theme_classic import CLASSIC_THEME_JSON

REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
"""Repository root, found by a folder it holds (the mutation run moves tests)."""

SCHEMA: dict[str, Any] = json.loads(
    (REPO_ROOT / "crates/bookclerk-theme/schema/theme.json").read_text(encoding="utf-8")
)
"""The published schema of ``theme.json``."""

CLASSIC: dict[str, Any] = json.loads(CLASSIC_THEME_JSON)
"""The classic theme, which fills what a document leaves out."""

LOGO = (REPO_ROOT / "examples/plugins-theme-reading-room/assets/logo.png").read_bytes()
"""The logo every path of a fuzzed document resolves to."""

ITERATIONS = 4000
"""Documents and logos per run."""

GENERIC = ("serif", "sans-serif", "monospace")
"""Font families a list may end with."""

FOLLOWS = {
    "mutedText": "textSoft",
    "accent": "attention",
    "line": "panelStrong",
    "buttonBackground": "text",
    "buttonText": "page",
}
"""The ``light`` colour an email colour follows, where the names differ."""

READABLE = [
    *(
        (f"{mode}.{role}", f"{mode}.{on}")
        for mode in ("light", "dark")
        for on in ("page", "bar", "card", "cardInset", "control", "panel")
        for role in ("text", "accentText", "attentionText")
    ),
    ("light.text", "light.panelStrong"),
    ("dark.text", "dark.panelStrong"),
    *(
        (f"player.{role}", f"player.{on}")
        for on in ("page", "bar", "panel")
        for role in ("text", "textSoft", "accent")
    ),
    ("email.text", "email.page"),
    ("email.text", "email.card"),
    ("email.mutedText", "email.card"),
    ("email.buttonText", "email.buttonBackground"),
]
"""Text and what it sits on; every pair needs 4.5."""

FADED = [
    (f"player.{role}", f"player.{on}", share)
    for on in ("page", "bar", "panel")
    for role, share in (("text", 0.85), ("textSoft", 0.8))
]
"""Text drawn at part opacity, with that opacity; every pair needs 4.5."""

HOSTILE: list[Any] = [
    None,
    True,
    0,
    1,
    30,
    85,
    86,
    40.0,
    40.5,
    -1,
    "",
    "x",
    [],
    {},
    "#fff",
    "#12345g",
    "#123456;",
    "#123456\n",
    "url(x)",
    "\ud800",
    "\u202e",
    "\u00a0",
    "caf\u00e9 \U0001f4da",
    "../a.png",
    "a//b.png",
    "a.png",
    ".a.png",
    "a.png\n",
    "square",
    ["serif"],
    ["Inherit", "serif"],
    ["Arial\n", "serif"],
    ["-apple-system", "Gill Sans", "sans-serif"],
    ["serif"] * 9,
]
"""Values a mutation puts in place of a good one."""

MALFORMED = "is not a well-formed PNG"
"""The answer for a file that is no PNG."""

DEPTHS = {
    *((depth, 0) for depth in (1, 2, 4, 8, 16)),
    *((depth, 3) for depth in (1, 2, 4, 8)),
    *((depth, kind) for depth in (8, 16) for kind in (2, 4, 6)),
}
"""Bit depths and colour types PNG defines."""

CHUNKS: list[tuple[bytes, str | None]] = [
    (b"IDAT", None),
    (b"IDAT", None),
    (b"PLTE", None),
    (b"tEXt", None),
    (b"tRNS", None),
    (b"acTL", "is animated"),
    (b"fcTL", "is animated"),
    (b"fdAT", "is animated"),
    (b"ABCD", MALFORMED),
    (b"IHDR", MALFORMED),
]
"""Chunks between the header and the end, and the answer each calls for."""


def _fits(value: Any, rule: dict[str, Any]) -> bool:
    """Whether a value fits a rule of the schema.

    Args:
        value: A JSON value.
        rule: The rule, in the keywords the theme schema uses.

    Returns:
        ``True`` when it fits.
    """
    if "$ref" in rule:
        return _fits(value, SCHEMA["$defs"][rule["$ref"].rsplit("/", 1)[1]])
    number = isinstance(value, (int, float)) and not isinstance(value, bool)
    if "const" in rule:
        return number and value == rule["const"]
    if "enum" in rule:
        return isinstance(value, str) and value in rule["enum"]
    kind = rule["type"]
    if kind == "string":
        return (
            isinstance(value, str)
            and rule.get("minLength", 0) <= len(value) <= rule.get("maxLength", len(value))
            # In a JSON schema `$` is only the very end.
            and re.search(rule.get("pattern", "").replace("$", r"\Z"), value) is not None
        )
    if kind == "integer":
        return number and value % 1 == 0 and rule["minimum"] <= value <= rule["maximum"]
    if kind == "array":
        return (
            isinstance(value, list)
            and rule["minItems"] <= len(value) <= rule["maxItems"]
            and all(_fits(item, rule["items"]) for item in value)
        )
    assert kind == "object", rule
    return (
        isinstance(value, dict)
        and set(rule.get("required", ())) <= set(value) <= set(rule["properties"])
        and all(_fits(item, rule["properties"][key]) for key, item in value.items())
    )


def _plain_fonts(names: list[str]) -> bool:
    """Whether a font list holds nothing CSS could read as more than names.

    Args:
        names: The list.

    Returns:
        ``True`` when every name is plain and the last is generic.
    """
    reserved = {"inherit", "initial", "unset", "revert", "revert-layer", "default", "none"}
    allowed = set(string.ascii_letters + string.digits + " -")
    return names[-1] in GENERIC and all(
        name == "-apple-system"
        or (
            name != ""
            and set(name) <= allowed
            and name[0] in string.ascii_letters
            and name[-1] not in " -"
            and name.lower() not in reserved
        )
        for name in names
    )


def _plain_label(label: str) -> bool:
    """Whether a description is one line that reads as it is written.

    Args:
        label: The description.

    Returns:
        ``True`` when it does.
    """
    marks = {
        *range(0x20),
        *range(0x7F, 0xA0),
        0x61C,
        0x200E,
        0x200F,
        *range(0x2028, 0x202F),
        *range(0x2066, 0x206A),
    }
    return label.strip() != "" and not marks & set(map(ord, label))


def _inside_package(file: str) -> bool:
    """Whether a logo path stays in the package.

    Args:
        file: The path.

    Returns:
        ``True`` when it does.
    """
    allowed = set(string.ascii_letters + string.digits + "._-")
    return all(part and part[0] != "." and set(part) <= allowed for part in file.split("/"))


def _well_shaped(document: Any) -> bool:
    """Whether a parsed document has the right shape, colours aside.

    Args:
        document: The document.

    Returns:
        ``True`` when it fits the format.
    """
    if not _fits(document, SCHEMA):
        return False
    stacks = [
        document.get(section, {}).get(key)
        for section in ("typography", "email")
        for key in ("heading", "body")
    ]
    if not all(names is None or _plain_fonts(names) for names in stacks):
        return False
    logos = document.get("logos")
    return logos is None or (
        _plain_label(logos["alt"])
        and _inside_package(logos["light"])
        and _inside_package(logos.get("dark", logos["light"]))
    )


def _color_of(document: dict[str, Any], at: str) -> str:
    """The colour a document gives a role.

    Args:
        document: A document of the right shape.
        at: The role, written like ``light.page``.

    Returns:
        A lower-case ``#rrggbb``.
    """
    section, role = at.split(".")
    own = document.get(section, {}).get(role)
    if own is not None:
        return str(own).lower()
    if section == "email":
        web = f"light.{FOLLOWS.get(role, role)}"
        followed = _color_of(document, web)
        if followed != _color_of({}, web):
            return followed
    return str(CLASSIC[section][role])


def _contrast_of(top: str, under: str, share: float = 1.0) -> float:
    """WCAG contrast of one colour on another.

    Args:
        top: The colour on top.
        under: The colour behind it.
        share: The top colour's opacity.

    Returns:
        The ratio, 1 to 21.
    """

    def light(channels: list[float]) -> float:
        linear = [
            c / 255 / 12.92 if c / 255 <= 0.04045 else ((c / 255 + 0.055) / 1.055) ** 2.4
            for c in channels
        ]
        return linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722 + 0.05

    back = list(bytes.fromhex(under[1:]))
    front = [c * share + b * (1 - share) for c, b in zip(bytes.fromhex(top[1:]), back, strict=True)]
    ratio = light(front) / light([float(b) for b in back])
    return max(ratio, 1 / ratio)


def _parsed(data: bytes) -> Any:
    """Read a file as the host's JSON reader would.

    Args:
        data: The file.

    Returns:
        The document, or ``None`` when it is not JSON.
    """
    try:
        document = json.loads(data.decode("utf-8"))
        # Half of a surrogate pair is no character.
        return document if _is_text(document) else None
    except (ValueError, RecursionError):
        return None


def _is_text(value: Any) -> bool:
    """Whether every string of a JSON value is made of characters.

    Args:
        value: The value.

    Returns:
        ``False`` when one holds half of a surrogate pair.
    """
    if isinstance(value, str):
        return not any(0xD800 <= ord(c) <= 0xDFFF for c in value)
    if isinstance(value, dict):
        return all(_is_text(key) and _is_text(item) for key, item in value.items())
    return not isinstance(value, list) or all(map(_is_text, value))


def _check_document(data: bytes) -> str:
    """Hold the check to the oracle for one file.

    Args:
        data: The file.

    Returns:
        ``accepted``, or what it was refused for.
    """
    refusal = None
    files: list[str] = []
    try:
        files = check_theme(data, "Fuzzed", lambda _: LOGO)
    except ValueError as err:
        refusal = str(err)
    document = _parsed(data)
    shaped = len(data) <= 16384 and _well_shaped(document)
    if refusal is None:
        assert shaped, (data, "accepted a document that does not fit the format")
        opaque = [(text, on, 1.0) for text, on in READABLE]
        for text, on, share in opaque + FADED:
            found = _contrast_of(_color_of(document, text), _color_of(document, on), share)
            # A hair under, for the two formulas' rounding.
            assert found >= 4.499, (data, text, on, found)
        logos = document.get("logos")
        named = [] if logos is None else [logos["light"], logos.get("dark", logos["light"])]
        assert files == sorted(set(named), key=named.index), data
        return "accepted"
    low = re.fullmatch(
        r"(\S+): contrast with (\S+?)(?: at (\d+)% opacity)? is ([\d.]+), needs ([\d.]+)", refusal
    )
    if low:
        text, on, percent, said, needed = low.groups()
        found = _contrast_of(
            _color_of(document, text), _color_of(document, on), int(percent or 100) / 100
        )
        assert abs(found - float(said)) < 0.0051, (data, refusal, found)
        assert found < float(needed) + 1e-9, (data, refusal)
        return "contrast"
    swapped = re.fullmatch(r"(light|dark)\.page: must be (?:lighter|darker) than the text", refusal)
    if swapped:
        page, words = (
            _contrast_of(_color_of(document, f"{swapped[1]}.{role}"), "#000000")
            for role in ("page", "text")
        )
        assert (page > words) == (swapped[1] == "dark"), (data, refusal)
        return "contrast"
    assert not shaped, (data, refusal)
    return "shape"


def _color(rng: random.Random, classic: str) -> str:
    """A colour near another, which usually stays readable, or now and then any.

    Args:
        rng: Seeded generator.
        classic: The colour to stay near.

    Returns:
        A ``#rrggbb``, sometimes in capitals.
    """
    if rng.random() < 0.05:
        return f"#{rng.randrange(1 << 24):06x}"
    channels = bytes.fromhex(classic[1:])
    text = bytes(min(255, max(0, c + rng.randint(-6, 6))) for c in channels).hex()
    return "#" + (text.upper() if rng.random() < 0.2 else text)


def _document(rng: random.Random) -> bytes:
    """A document that mostly fits the format, now and then with a bad value.

    Args:
        rng: Seeded generator.

    Returns:
        The file.
    """
    document: dict[str, Any] = {"schemaVersion": 1}
    for _ in range(rng.randint(1, 5)):
        name, rule = rng.choice(list(SCHEMA["properties"].items()))
        rule = SCHEMA["$defs"]["mode"] if "$ref" in rule else rule
        if "enum" in rule:
            document[name] = rng.choice(rule["enum"])
        if name == "logos":
            document[name] = {"light": "a.png", "alt": rng.choice(["Shelf", "\u2003a"])}
        if "properties" not in rule:
            continue
        section = document.setdefault(name, {})
        key, value = rng.choice(list(rule["properties"].items()))
        kind = value.get("$ref", "").rsplit("/", 1)[-1]
        if kind == "color":
            section[key] = _color(rng, CLASSIC[name][key])
        elif kind == "fonts":
            section[key] = rng.choice([["Georgia", "serif"], ["monospace"]])
        elif key == "scrimOpacity":
            section[key] = rng.randint(30, 85)
        elif key == "dark":
            section[key] = rng.choice(["a.png", "art/b.png"])
    if rng.random() < 0.3:
        holder = rng.choice([document, *(v for v in document.values() if isinstance(v, dict))])
        holder[rng.choice([*holder, "constructor", "css"])] = rng.choice(HOSTILE)
    return json.dumps(document).encode()


def _mutate(rng: random.Random, data: bytes) -> bytes:
    """Apply a few random edits to a file.

    Args:
        rng: Seeded generator.
        data: The file.

    Returns:
        The edited file.
    """
    pieces = [b'"', b"{", b"}", b",", b":", b"1", b".0", b"e0", b"\\ud800", b"#", b" ", b"f"]
    for _ in range(rng.randint(1, 3)):
        at = rng.randint(0, len(data))
        piece = rng.randbytes(1) if rng.random() < 0.2 else rng.choice(pieces)
        cut = rng.choice([0, 0, 1, 1, rng.randint(1, 6)])
        data = data[:at] + (piece if rng.random() < 0.7 else b"") + data[at + cut :]
    return data


def _chunk(kind: bytes, data: bytes) -> bytes:
    """One PNG chunk.

    Args:
        kind: Its type.
        data: Its data.

    Returns:
        The chunk with its length and checksum.
    """
    crc = 0xFFFFFFFF
    for byte in kind + data:
        crc ^= byte
        for _ in range(8):
            crc = crc >> 1 ^ (0xEDB88320 if crc & 1 else 0)
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc ^ 0xFFFFFFFF)


def _logo(rng: random.Random) -> tuple[bytes, str | None]:
    """A logo from random parts.

    Args:
        rng: Seeded generator.

    Returns:
        The file, and the start of the answer its parts call for.
    """
    usual = rng.random() < 0.6
    width = rng.randint(1, 180) if usual else rng.choice([0, 1, 180, 181, 1024, 1025, 2**31])
    height = rng.randint(30, 200) if usual else rng.choice([0, 29, 30, 31, 1024, 1025, 2**32 - 1])
    depth, kind = (8, 6)
    if rng.random() < 0.2:
        depth, kind = rng.choice([0, 1, 2, 4, 8, 16, 32]), rng.randint(0, 7)
    tail = (0, 0, rng.randint(0, 1))
    if rng.random() < 0.2:
        tail = (rng.randint(0, 1), rng.randint(0, 1), rng.randint(0, 2))
    parts = [CHUNKS[0], *rng.choices(CHUNKS, k=rng.randint(0, 3))]
    if rng.random() < 0.1:
        del parts[0]
    rng.shuffle(parts)
    data = (
        b"\x89PNG\r\n\x1a\n"
        + _chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, depth, kind, *tail))
        + b"".join(_chunk(name, rng.randbytes(rng.randint(0, 40))) for name, _ in parts)
        + _chunk(b"IEND", b"")
    )
    if (depth, kind) not in DEPTHS or tail[:2] != (0, 0) or tail[2] > 1:
        return data, MALFORMED
    for _, problem in parts:
        if problem is not None:
            return data, problem
    if not any(name == b"IDAT" for name, _ in parts):
        return data, MALFORMED
    if 30 <= height <= 1024 and 1 <= width <= 1024 and width / height <= 6:
        return data, None
    return data, "must be 30 to 1024 pixels high"


def _seeds() -> tuple[list[bytes], list[bytes]]:
    """The seeds the SDKs and the host share.

    Returns:
        The theme documents and the logos.
    """
    documents: list[bytes] = []
    logos: list[bytes] = []
    for file in sorted((REPO_ROOT / "fuzz/corpus/theme_package").iterdir()):
        data = file.read_bytes()
        if data[0] % 4 == 0:
            documents.append(data[1:])
        elif data[0] % 4 != 3:
            logos.append(data[1:])
    cases = REPO_ROOT / "crates/bookclerk-plugin-abi/fixtures/tools/theme-cases.json"
    for case in json.loads(cases.read_text(encoding="utf-8"))["cases"]:
        documents.append(case["document"].encode())
        logos += map(base64.b64decode, case.get("files", {}).values())
    return documents, logos


def test_seeds_hold_the_oracle() -> None:
    documents, logos = _seeds()
    for document in documents:
        _check_document(document)
    accepted = [logo for logo in logos if logo_problem(logo) is None]
    assert accepted
    for logo in accepted:
        width, height = struct.unpack(">II", logo[16:24])
        assert len(logo) <= 32768 and width <= 1024 and 30 <= height <= 1024
        assert logo.endswith(_chunk(b"IEND", b""))


def test_mutated_documents_hold_the_oracle() -> None:
    rng = random.Random(0x7E3E)
    seeds, _ = _seeds()
    counts: Counter[str] = Counter()
    for _ in range(ITERATIONS):
        base = _document(rng) if rng.random() < 0.6 else rng.choice(seeds)
        counts[_check_document(_mutate(rng, base) if rng.random() < 0.4 else base)] += 1
    assert min(counts[kind] for kind in ("accepted", "contrast", "shape")) >= ITERATIONS / 100


def test_logos_give_the_answer_their_parts_call_for() -> None:
    rng = random.Random(0x7E3E)
    accepted = 0
    for _ in range(ITERATIONS):
        data, answer = _logo(rng)
        said = logo_problem(data)
        if answer is not None:
            assert said is not None and said.startswith(answer), (data, said, answer)
            continue
        assert said is None, (data, said)
        accepted += 1
        at = rng.randrange(len(data))
        changed = data[:at] + bytes([data[at] ^ rng.randint(1, 255)]) + data[at + 1 :]
        for other in (changed, data[:at], data + rng.randbytes(1)):
            assert logo_problem(other) == MALFORMED, other
    assert accepted >= ITERATIONS / 100
