#!/usr/bin/env python3
"""The embedding model's training scripts, without the packages they train with.

Checks what can be checked with the standard library: settings, catalog ids,
the texts a book is embedded from, the bar, and the choice of windows and
phrases. A chat server's and Wikipedia's replies are untrusted input
(docs/contributing/fuzzing.md): the corpus is replayed and mutated, and every
answer is held against an oracle that reads the reply on its own.
"""

from __future__ import annotations

import contextlib
import dataclasses
import importlib
import importlib.util
import io
import itertools
import json
import os
import random
import re
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "tools" / "embedding-training"
CORPUS = Path(__file__).resolve().parent / "embedding_training_corpus"
sys.path.insert(0, str(TOOL))

from embedding_training import (  # noqa: E402
    bar,
    card,
    catalog,
    export,
    files,
    general,
    index_words,
    pairs,
    phrases,
    settings,
    testsets,
    texts,
    transcribe,
    unseen,
    wikipedia,
)

#: Titles the Wikipedia corpus is asked about.
ASKED = ("war and peace", "Emma", "Ulysses")

#: Fragments that mutations splice in.
FRAGMENTS = [
    b'"', b"{", b"}", b"[", b"]", b":", b",", b"\\", b"null", b"true", b"NaN", b"1e999", b"\xff",
    b"\\ud800", b'"content"', b'"choices"', b'"query"', b'"pages"', b'"extract"', b'"title"',
    b'"from"', b'"to"', b"Emma", b"\\u0000", " \u2028".encode(),
]  # fmt: skip


def mutate(data: bytes, chance: random.Random) -> bytes:
    """Changes a few places of an input."""
    out = bytearray(data[:4096])
    for _ in range(chance.randint(1, 4)):
        start = chance.randint(0, len(out))
        end = min(len(out), start + chance.choice((0, 0, 1, 2, 8)))
        out[start:end] = chance.choice(FRAGMENTS)
    return bytes(out)


def inputs(name: str, chance: random.Random) -> list[bytes]:
    """The corpus of one reader and mutations of it."""
    seeds = [path.read_bytes() for path in sorted((CORPUS / name).iterdir())]
    assert seeds
    return seeds + [mutate(chance.choice(seeds), chance) for _ in range(40_000)]


def parse(data: bytes) -> Any:
    """The JSON value of an input, or ``None``."""
    try:
        return json.loads(data)
    except (ValueError, RecursionError):
        return None


def expected_answer(data: bytes) -> str | None:
    """Independent oracle: the text of a chat reply, or ``None``."""
    value = parse(data)
    for step in ("choices", 0, "message", "content"):
        if isinstance(step, int):
            if type(value) is not list or not value:
                return None
        elif type(value) is not dict or step not in value:
            return None
        value = value[step]
    return value.strip() if type(value) is str else None


def strings_under(value: Any, name: str) -> list[str]:
    """Every string that stands under a name anywhere in a JSON value."""
    found, todo = [], [value]
    while todo:
        item = todo.pop()
        if type(item) is dict:
            found += [v for k, v in item.items() if k == name and type(v) is str]
            todo += item.values()
        elif type(item) is list:
            todo += item
    return found


class ReplyTests(unittest.TestCase):
    """What comes over the network."""

    def test_chat_replies_match_the_oracle(self) -> None:
        accepted = 0
        for data in inputs("chat", random.Random(1)):
            try:
                found = phrases.read_reply(data)
            except ValueError:
                found = None
            self.assertEqual(found, expected_answer(data), data[:200])
            accepted += found is not None
        self.assertGreater(accepted, 100)

    def test_wikipedia_replies_give_only_texts_they_hold(self) -> None:
        accepted = 0
        for data in inputs("wikipedia", random.Random(2)):
            try:
                found = wikipedia.introductions(data, ASKED)
            except ValueError:
                continue
            held = {text[:2000] for text in strings_under(parse(data), "extract")}
            self.assertLessEqual(set(found), set(ASKED), data[:200])
            self.assertLessEqual(set(found.values()), held, data[:200])
            accepted += bool(found)
        self.assertGreater(accepted, 100)

    def test_built_wikipedia_replies_give_back_what_they_were_built_from(self) -> None:
        chance = random.Random(3)
        for _ in range(500):
            titles = [f"book {i}" for i in range(chance.randint(1, 20))]
            moved: dict[str, list[dict[str, str]]] = {"normalized": [], "redirects": []}
            pages, wanted = {}, {}
            for number, title in enumerate(titles):
                page = title
                for kind in moved:
                    if chance.random() < 0.5:
                        moved[kind].append({"from": page, "to": f"{page} {kind}"})
                        page = f"{page} {kind}"
                if chance.random() < 0.8:
                    text = "x" * chance.randint(1, 3000)
                    pages[str(number)] = {"title": page, "extract": text}
                    wanted[title] = text[:2000]
            data = json.dumps({"query": moved | {"pages": pages}}).encode()
            self.assertEqual(wikipedia.introductions(data, titles), wanted)

    def test_corpus_examples(self) -> None:
        def read(name: str) -> dict[str, str]:
            data = (CORPUS / "wikipedia" / f"{name}.bin").read_bytes()
            return wikipedia.introductions(data, ASKED)

        self.assertEqual(read("redirect"), {"war and peace": "A novel."})
        self.assertEqual(read("missing_page"), {})
        self.assertEqual(len(read("long_extract")["Emma"]), 2000)
        for name in ("query_is_null", "pages_is_list", "title_not_text", "deep"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                read(name)


def expected_sentence(line: str) -> tuple[str, str] | None:
    """Independent oracle: a line's language and sentence, or ``None``."""
    while line.endswith("\n"):
        line = line[:-1]
    _, first, rest = line.partition("\t")
    language, second, rest = rest.partition("\t")
    text = rest.partition("\t")[0]
    letters = "abcdefghijklmnopqrstuvwxyz"
    known = len(language) == 3 and all(letter in letters for letter in language)
    return (language, text) if first and second and known and len(text) >= 12 else None


def expected_paragraphs(text: str) -> list[str]:
    """Independent oracle: reads markup one character at a time."""
    parts, at = [""], 0
    while at < len(text):
        end = text.find(">", at) if text[at] == "<" else -1
        if end >= 0:
            parts.append("")
            at = end + 1
        else:
            parts[-1] += text[at]
            at += 1
    joined = [" ".join(part.split()) for part in parts]
    return [part for part in joined if len(part) >= 200]


class ArchiveTests(unittest.TestCase):
    """What the downloaded text collections hold."""

    #: Fragments that mutations splice in.
    FRAGMENTS = (b"\t", b"\n", b"<", b">", b"<P>", b"eng", b" ", b"\xff", b"\x1c", b"x" * 100)

    def changed(self, name: str, chance: random.Random) -> list[str]:
        """The corpus of one reader and mutations of it, decoded as it is."""
        with mock.patch(f"{__name__}.FRAGMENTS", list(self.FRAGMENTS)):
            return [data.decode("utf-8", "replace") for data in inputs(name, chance)]

    def test_sentences_match_the_oracle(self) -> None:
        accepted = 0
        for line in self.changed("tatoeba", random.Random(4)):
            found = general.sentence(line)
            self.assertEqual(found, expected_sentence(line), line[:200])
            accepted += found is not None
        self.assertGreater(accepted, 100)

    def test_paragraphs_match_the_oracle(self) -> None:
        accepted = 0
        for text in self.changed("europarl", random.Random(5))[:10_000]:
            found = list(general.paragraphs(text))
            self.assertEqual(found, expected_paragraphs(text), text[:200])
            accepted += bool(found)
        self.assertGreater(accepted, 100)


class SettingsTests(unittest.TestCase):
    """The two settings files."""

    def environment(self, *overrides: str) -> settings.Environment:
        return settings.read(
            settings.Environment, TOOL / "environment.example.toml", list(overrides)
        )

    def test_committed_files_are_complete(self) -> None:
        recipe = settings.read(settings.Recipe, TOOL / "recipe.toml")
        self.assertEqual(recipe.id, "bookclerk-a8m-1")
        environment = self.environment()
        self.assertEqual(environment.paths.work, TOOL / "work")
        self.assertIsNone(environment.paths.own_books)

    def test_the_recipe_agrees_with_the_pack_that_ships(self) -> None:
        recipe = settings.read(settings.Recipe, TOOL / "recipe.toml")
        pins = json.loads((ROOT / "scripts/model-packs/models.json").read_text(encoding="utf-8"))
        shipped = pins["models"][recipe.id]
        self.assertEqual(list(recipe.pack.full_precision), shipped["full_precision"])
        tokenizer = shipped["tokenizer"]
        self.assertEqual(recipe.base.repository, tokenizer["repository"])
        self.assertEqual(recipe.base.revision, tokenizer["revision"])
        self.assertEqual(recipe.base.tokenizer, tokenizer["path"])

    def test_every_model_is_pinned_to_a_commit(self) -> None:
        recipe = settings.read(settings.Recipe, TOOL / "recipe.toml")
        for hub in (recipe.base, recipe.phrases, *recipe.teachers.models.values()):
            self.assertRegex(hub.revision, r"\A[0-9a-f]{40}\Z")

    def test_values_can_be_replaced(self) -> None:
        environment = self.environment(
            "device.train=cpu", "device.busy_mib=3000", "paths.own_books=/books/list.jsonl"
        )
        self.assertEqual(environment.device.train, "cpu")
        self.assertEqual(environment.device.busy_mib, 3000)
        self.assertEqual(environment.paths.own_books, Path("/books/list.jsonl"))

    def test_mistakes_are_refused(self) -> None:
        for wrong in (
            "device.trian=cpu",
            "devise.train=cpu",
            "device.threads=four",
            "device.threads=true",
            "device.checkpointing=1",
            "paths.work=",
            "device",
            "device.train",
        ):
            with self.subTest(wrong=wrong), self.assertRaises(settings.SettingsError):
                self.environment(wrong)

    def test_a_missing_setting_is_named(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "recipe.toml"
            text = (TOOL / "recipe.toml").read_text(encoding="utf-8")
            path.write_text(text.replace("steps = 150\n", ""), encoding="utf-8")
            with self.assertRaisesRegex(settings.SettingsError, "tune.steps"):
                settings.read(settings.Recipe, path)

    def test_a_model_folder_is_relative_to_the_settings_file(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "environment.toml"
            example = (TOOL / "environment.example.toml").read_text(encoding="utf-8")
            path.write_text(example + '"a/b" = "models/base"\n', encoding="utf-8")
            found = settings.read(settings.Environment, path)
            self.assertEqual(found.models["a/b"], path.resolve().parent / "models" / "base")
            found = settings.read(settings.Environment, path, ["models.a/b=other"])
            self.assertEqual(found.models["a/b"], path.resolve().parent / "other")


class CatalogTests(unittest.TestCase):
    """Record ids, as tools/catalog writes them."""

    def test_ids_go_both_ways(self) -> None:
        chance = random.Random(4)
        for _ in range(200):
            key = f"{chance.getrandbits(128):032x}"
            printed = catalog.printed_id("W", key)
            self.assertRegex(printed, r"\AW[0-7][0-9A-HJKMNP-TV-Z]{25}\Z")
            self.assertEqual(catalog.key_of(printed), key)

    def test_printed_ids_sort_as_their_keys(self) -> None:
        keys = [f"{number:032x}" for number in (0, 1, 31, 32, 2**127, 2**128 - 1)]
        printed = [catalog.printed_id("P", key) for key in keys]
        self.assertEqual(printed, sorted(printed))
        self.assertEqual(printed[0], "P" + "0" * 26)
        self.assertEqual(printed[-1], "P7" + "Z" * 25)


class TextTests(unittest.TestCase):
    """The texts that are embedded."""

    def test_a_book_is_its_title_and_the_start_of_its_description(self) -> None:
        text = texts.book_text(" Emma ", "<p>A &amp; B</p>\n<br>" + "x" * 3000)
        title, description = text.split("\n")
        self.assertEqual(title, "Emma")
        self.assertTrue(description.startswith("A & B xxx"))
        self.assertEqual(len(description), texts.DESCRIPTION_CHARS)
        self.assertEqual(texts.book_text("Emma", "<p></p>"), "Emma")
        self.assertEqual(texts.body(text), description)

    def test_names_meet_in_any_spelling(self) -> None:
        for other in (
            "GARCÍA MÁRQUEZ, Gabriel",
            "Gabriel Garcia Marquez",
            "Gabriel García-Márquez",
        ):
            with self.subTest(other=other):
                self.assertTrue(
                    texts.name_forms("Gabriel García Márquez") & texts.name_forms(other)
                )
        self.assertFalse(texts.name_forms("Jane Austen") & texts.name_forms("Jane Eyre"))

    def test_a_description_is_cut_between_sentences(self) -> None:
        self.assertEqual(
            texts.cut_in_half("One two. Three four. Five."), ("One two. Three four.", "Five.")
        )
        self.assertEqual(texts.cut_in_half("abcdef"), ("abc", "def"))


class DataTests(unittest.TestCase):
    """How the training data is chosen."""

    def test_authors_who_share_a_work_are_one_group(self) -> None:
        groups = export.Groups()
        for names in (["a", "b"], ["c"], ["d", "c"], ["b", "d"], ["e"]):
            groups.join(names)
        self.assertEqual(len({groups.find(name) for name in "abcd"}), 1)
        self.assertNotEqual(groups.find("e"), groups.find("a"))

    def test_an_owned_author_is_left_out_whether_named_first_or_not(self) -> None:
        tests = testsets.LeftOut(frozenset({"Ptest"}), frozenset({"Wtest"}), frozenset({"a test"}))
        both = tests.and_authors(frozenset({"Powned"}))
        for authors in (["Powned", "Pother"], ["Pother", "Powned"]):
            self.assertFalse(tests.covers("W1", "Any", authors))
            self.assertTrue(both.covers("W1", "Any", authors))
        self.assertFalse(both.covers("W1", "Any", ["Pother"]))
        self.assertTrue(both.covers("W1", "Any", ["Ptest"]))
        self.assertTrue(both.covers("Wtest", "Any", []))
        self.assertTrue(both.covers("W1", "A Test", []))

    def test_a_development_book_is_no_goals_training_row(self) -> None:
        held = {
            "val.jsonl": {"id": "W1", "authors": ["P1", "P2"]},
            "series-dev.jsonl": {"text": "", "series": [], "authors": ["P3", "P4"]},
            "pairs-dev.jsonl": {"work": "W5", "g": "P5", "authors": ["P5", "P6"]},
            "second-dev.jsonl": {"work": "W7", "g": "P7"},
        }
        with tempfile.TemporaryDirectory() as folder:
            environment = settings.read(
                settings.Environment,
                TOOL / "environment.example.toml",
                [f"paths.work={folder}"],
            )
            for name, row in held.items():
                files.write_lines(environment.file("data", name), [row])
            files.write_json(environment.file(*testsets.OWNED_AUTHORS), ["P8"])
            kept_out = testsets.not_trained_on(environment)
        for number in range(1, 9):
            author = f"P{number}"
            with self.subTest(author=author):
                self.assertFalse(kept_out.allows({"id": "W0", "authors": ["P0", author]}))
                self.assertFalse(kept_out.allows({"work": "W0", "g": author}))
        for work in ("W1", "W5", "W7"):
            self.assertFalse(kept_out.allows({"id": work, "authors": ["P0"]}))
            self.assertFalse(kept_out.allows({"work": work, "g": "P0"}))
        self.assertTrue(kept_out.allows({"id": "W0", "authors": ["P0"]}))
        self.assertTrue(kept_out.allows({"text": "general text"}))

    def test_every_file_a_score_is_taken_on_is_kept_out_of_training(self) -> None:
        source = (TOOL / "embedding_training" / "evaluate.py").read_text(encoding="utf-8")
        read = set(re.findall(r'"([a-z-]+\.jsonl)"', source))
        # These come from the committed lists, which left_out covers.
        listed = {"genre-test.jsonl", "genre-dev.jsonl", "wikipedia.jsonl"}
        # So does the first of these; the others only fill the shelves around it.
        listed |= {"unseen.jsonl", "unseen-others.jsonl"}
        self.assertEqual(read - listed, set(testsets.DEVELOPMENT))

    def test_the_series_test_needs_two_books_of_a_series(self) -> None:
        rows = [
            {"id": f"W{t}", "text": t, "authors": [], "series": s}
            for t, s in (
                ("1", ["x"]),
                ("2", ["x", "y"]),
                ("3", ["y", "y"]),
                ("4", ["z", "z"]),
                ("5", []),
            )
        ]
        self.assertEqual([row["text"] for row in export.in_series(rows)], ["1", "2", "3"])

    def test_a_split_never_moves(self) -> None:
        counts = [files.bucket("second", f"P{number}", 20) for number in range(20_000)]
        self.assertEqual(
            counts[:5], [files.bucket("second", f"P{number}", 20) for number in range(5)]
        )
        self.assertTrue(all(800 < counts.count(part) < 1200 for part in range(20)))

    def test_pairs_that_say_the_same_are_dropped(self) -> None:
        work = {"work": "W1", "authors": ["P1"], "desc": {}}
        same = work | {"title": {"eng": "Emma: a novel", "ger": "Emma, a novel"}}
        self.assertEqual(list(pairs.candidates(same, random.Random(0))), [])
        two = work | {"title": {"ger": "Krieg und Frieden", "eng": "War and Peace", "xxx": "?"}}
        (pair,) = pairs.candidates(two, random.Random(0))
        self.assertEqual((pair["a"], pair["b"]), ("War and Peace", "Krieg und Frieden"))

    def test_descriptions_that_repeat_each_other_are_not_paired(self) -> None:
        first = " ".join(f"one{i}" for i in range(40))
        second = " ".join(f"two{i}" for i in range(40))
        found = list(pairs.different(first, [(first + " more", "eng"), (second, "ger")]))
        self.assertEqual([(a[1], b[1]) for a, b in found], [(None, "ger"), ("eng", "ger")])

    def test_phrases_that_give_the_book_away_are_dropped(self) -> None:
        answer = "\n".join(
            (
                "1. a quiet war and peace story",
                "- lonely lighthouse in Winter storms",
                '"story about Natasha growing up"',
                "* two words",
                "families torn apart by war",
            )
        )
        found = phrases.accept("War and Peace: a novel", "We meet young Natasha at a ball.", answer)
        self.assertEqual(
            found, ["lonely lighthouse in Winter storms", "families torn apart by war"]
        )

    def test_a_sample_is_fair(self) -> None:
        sample = files.Reservoir(50, random.Random(5))
        for number in range(5000):
            sample.add("t", str(number))
        self.assertEqual(len(set(sample.kept["t"])), 50)
        self.assertGreater(sum(int(text) >= 2500 for text in sample.kept["t"]), 12)

    def test_the_test_lists_hold_no_descriptions(self) -> None:
        shapes = {
            "genre-test": (765, {"work", "title", "authors", "label"}),
            "genre-dev": (2154, {"work", "title", "authors", "label"}),
            "translated-titles": (758, {"item", "titles", "authors", "label"}),
        }
        for name, (count, keys) in shapes.items():
            with self.subTest(name=name):
                rows = list(files.read_lines(testsets.LISTS / f"{name}.jsonl"))
                self.assertEqual(len(rows), count)
                self.assertTrue(all(set(row) <= keys for row in rows))
        rows = list(files.read_lines(testsets.LISTS / "unseen-works.jsonl"))
        self.assertEqual(len(rows), 1578)
        # A pair that stood there twice would be its own wrong answer.
        for held in (
            [work for row in rows for work in row["works"]],
            [key for row in rows for _, key in row["texts"]],
        ):
            self.assertEqual(len(held), len(set(held)))
        for row in rows:
            self.assertEqual(set(row), {"works", "authors", "texts"})
            self.assertTrue(all(re.fullmatch("W[0-9A-Z]{26}", work) for work in row["works"]))
            self.assertTrue(all(re.fullmatch("P[0-9A-Z]{26}", name) for name in row["authors"]))
            (one, _), (other, _) = row["texts"]
            self.assertNotEqual(one, other)
            for language, key in row["texts"]:
                self.assertRegex(f"{language} {key}", "^[a-z]{3} [0-9a-f]{32}$")


class UnseenTests(unittest.TestCase):
    """The test on works that no goal trains on."""

    WORKS = [f"{number:032x}" for number in range(1, 8)]
    EDITIONS = [f"{number:032x}" for number in range(101, 104)]

    def rows(self) -> list[tuple[str, catalog.Kind, dict[str, Any]]]:
        """Seven works: 1 is trained on, 2 to 4 are held back by it, 5 to 7 are new."""
        kind = catalog.Kind
        titles = ["Seen", "SEEN!", "Copy", "Owned", "New", "Newer", "Newest"]
        writers = ["P1", "P1", "P3", "P4", "P5", "P6", "P7"]
        told = ["seen " * 20, "second " * 20, "seen " * 20, "fourth " * 20, "fifth " * 20]
        editions = [(4, "Neu", "fifth in German " * 10), (0, "", "seen too " * 20)]
        editions += [(6, "", "seventh " * 20)]
        found: list[tuple[str, catalog.Kind, dict[str, Any]]] = []
        for key, title, writer in zip(self.WORKS, titles, writers, strict=True):
            found.append((key, kind.WORK, {"title": title, "authors": [writer]}))
        for key, text in zip(self.WORKS, [*told, "seen too " * 20], strict=False):
            found.append((key, kind.WORK_DESCRIPTION, {"text": text}))
        for key, (place, title, text) in zip(self.EDITIONS, editions, strict=True):
            work = catalog.printed_id("W", self.WORKS[place])
            found.append((key, kind.EDITION, {"title": title, "work": work, "languages": []}))
            found.append((key, kind.EDITION_DESCRIPTION, {"text": text}))
        return found

    def patched(self) -> contextlib.ExitStack[bool | None]:
        """Stands in for the record files and for pyarrow, which the plan job lacks."""
        arrow = types.SimpleNamespace(array=lambda values, _: set(values), string=lambda: None)
        stack: contextlib.ExitStack[bool | None] = contextlib.ExitStack()
        stack.enter_context(mock.patch.dict(sys.modules, {"pyarrow": arrow}))
        for name, value in (
            ("record_files", lambda _: [Path("x")]),
            ("table", lambda _, kinds: [row for row in self.rows() if row[1] in kinds]),
            ("with_keys", lambda rows, keys: [row for row in rows if row[0] in keys]),
            ("parsed", iter),
        ):
            stack.enter_context(mock.patch.object(unseen, name, value))
        return stack

    def test_only_works_and_texts_that_no_goal_has_are_used(self) -> None:
        seen, second, copy, _, new, newer, newest = (
            catalog.printed_id("W", key) for key in self.WORKS
        )
        with self.patched():
            records = unseen.read_records(mock.MagicMock(), {seen})
        found = unseen.usable(records, frozenset({"P4"}))
        # The second has the title and author of the trained one; the fourth's
        # author wrote an owned audiobook.
        self.assertNotIn(second, found)
        self.assertEqual(set(found), {copy, new, newer, newest})
        # The third's text is the trained work's, the sixth's one of its editions'.
        self.assertEqual((found[copy], found[newer]), ([], []))
        self.assertEqual([text.title for text in found[new]], ["New", "Neu"])
        self.assertEqual([text.title for text in found[newest]], ["Newest"])
        self.assertEqual(records.shown(new).title, "New")

    def test_the_files_hold_the_listed_works_and_other_books(self) -> None:
        listed = [catalog.printed_id("W", key) for key in (self.WORKS[4], self.WORKS[0])]
        texts = [["eng", self.WORKS[4]], ["ger", self.EDITIONS[0]]]
        rows = [{"works": [work], "authors": ["P5"], "texts": texts} for work in listed]
        with tempfile.TemporaryDirectory() as folder:
            lists = Path(folder) / "lists"
            lists.mkdir()
            files.write_lines(lists / "unseen-works.jsonl", rows)
            example = TOOL / "environment.example.toml"
            environment = settings.read(settings.Environment, example, [f"paths.work={folder}"])
            files.write_lines(environment.file("data", "train.jsonl"), [{"id": listed[1]}])
            for name in unseen.GOALS:
                files.write_lines(environment.file("data", name), [])
            recipe = settings.read(settings.Recipe, TOOL / "recipe.toml")
            with self.patched(), mock.patch.object(unseen, "LISTS", lists):
                unseen.unseen(environment, recipe)
            tests = list(files.read_lines(environment.file("data", "unseen.jsonl")))
            others = list(files.read_lines(environment.file("data", "unseen-others.jsonl")))
        self.assertEqual([test["works"] for test in tests], [listed[:1]])
        self.assertEqual([text["language"] for text in tests[0]["texts"]], ["eng", "ger"])
        self.assertTrue(tests[0]["texts"][1]["text"].startswith("Neu\nfifth in German"))
        self.assertEqual(
            {row["work"] for row in others},
            {catalog.printed_id("W", self.WORKS[place]) for place in (3, 6)},
        )

    def test_the_last_steps_books_are_trained_on_too(self) -> None:
        recipe = settings.read(settings.Recipe, TOOL / "recipe.toml")
        small = dataclasses.replace(recipe, train=dataclasses.replace(recipe.train, books=1))
        with tempfile.TemporaryDirectory() as folder:
            example = TOOL / "environment.example.toml"
            environment = settings.read(settings.Environment, example, [f"paths.work={folder}"])
            for name in unseen.GOALS:
                files.write_lines(environment.file("data", name), [])
            rows = [{"id": f"W{number}"} for number in range(testsets.ANCHOR_BOOKS + 5)]
            files.write_lines(environment.file("data", "train.jsonl"), rows)
            found = unseen.trained_works(environment, small)
        self.assertEqual(found, {row["id"] for row in rows[: testsets.ANCHOR_BOOKS]})

    def test_the_two_languages_differ_enough(self) -> None:
        def pick(*texts: tuple[str | None, int]) -> list[tuple[str, int]]:
            made = [(name, unseen.Text("", "", "x" * length)) for name, length in texts]
            return [(name, len(t.description)) for name, t in unseen.two_languages(made)]

        self.assertEqual(pick(("ita", 5), ("ger", 3), ("ger", 4)), [("ger", 4), ("ita", 5)])
        self.assertEqual(pick(("nor", 1), ("dan", 1)), [])
        self.assertEqual(pick(("nor", 1), ("dan", 1), ("fin", 1)), [("dan", 1), ("fin", 1)])
        self.assertEqual(pick(("eng", 9), (None, 9)), [])

    def test_the_test_is_kept_out_of_training(self) -> None:
        listed = list(files.read_lines(testsets.LISTS / "unseen-works.jsonl"))
        with (
            mock.patch.object(testsets, "record_files", lambda _: []),
            tempfile.TemporaryDirectory() as folder,
        ):
            example = TOOL / "environment.example.toml"
            environment = settings.read(settings.Environment, example, [f"paths.work={folder}"])
            left_out = testsets.left_out(environment)
        for row in listed:
            self.assertTrue(all(left_out.covers(work, "", []) for work in row["works"]))
            self.assertTrue(all(left_out.covers("W0", "", [name]) for name in row["authors"]))


class FileTests(unittest.TestCase):
    """Writing whole files, and checking a copy of them."""

    def test_a_failed_write_leaves_the_old_file(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "rows.jsonl"
            files.write_lines(path, [{"a": "é"}])

            def rows() -> Any:
                yield 1
                raise RuntimeError

            with self.assertRaises(RuntimeError):
                files.write_lines(path, rows())
            self.assertEqual(list(files.read_lines(path)), [{"a": "é"}])

    def test_a_manifest_finds_what_changed(self) -> None:
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name)
            for part in ("a", "b", "c"):
                (folder / part).write_text(part, encoding="utf-8")
            listed = files.manifest(folder)
            self.assertEqual(files.differences(folder, listed), [])
            (folder / "a").write_text("x", encoding="utf-8")
            (folder / "b").unlink()
            (folder / "new").write_text("new", encoding="utf-8")
            self.assertEqual(files.differences(folder, listed), ["differs: a", "missing: b"])


class ResumeTests(unittest.TestCase):
    """What a stopped step left behind."""

    def test_only_an_unfinished_last_line_is_cut_off(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "rows.jsonl"
            files.drop_unfinished(path)
            self.assertFalse(path.exists())
            long = b"x" * 200_000
            for held, kept in (
                (b"", b""),
                (b'{"a": 1}\n', b'{"a": 1}\n'),
                (b'{"a": 1}\n{"b"', b'{"a": 1}\n'),
                (b'{"a": 1}\n{"b": 2}', b'{"a": 1}\n'),
                (b'{"a"', b""),
                (b"1\n" + long, b"1\n"),
                (long, b""),
            ):
                path.write_bytes(held)
                files.drop_unfinished(path)
                self.assertEqual(path.read_bytes(), kept)


class BarTests(unittest.TestCase):
    """The verdict on a model."""

    BAR = settings.Bar(same_genre=55.0, slack=2.0, agreement=0.99)

    def scores(self, **changed: float) -> dict[str, float]:
        return (
            dict.fromkeys(bar.AGAINST_BASE, 80.0)
            | {bar.GENRE: 43.0, bar.AGREEMENT: 0.992}
            | changed
        )

    def failing(self, model: dict[str, float]) -> list[str]:
        return [v.measure for v in bar.judge(self.scores(), model, self.BAR) if not v.passes]

    def test_each_line_can_fail(self) -> None:
        good = self.scores() | dict.fromkeys(bar.AGAINST_BASE, 78.0) | {bar.GENRE: 55.0}
        self.assertEqual(self.failing(good), [])
        for name in bar.AGAINST_BASE:
            self.assertEqual(self.failing(good | {name: 77.99}), [name])
        self.assertEqual(self.failing(good | {bar.GENRE: 54.99}), [bar.GENRE])
        self.assertEqual(self.failing(good | {bar.AGREEMENT: 0.9899}), [bar.AGREEMENT])

    def test_a_missing_or_undefined_score_never_passes(self) -> None:
        model = self.scores() | {bar.GENRE: 60.0}
        self.assertEqual(self.failing(model | {bar.GENRE: float("nan")}), [bar.GENRE])
        del model["same work en-es"]
        with self.assertRaises(KeyError):
            self.failing(model)

    def test_no_model_name_stands_for_another_form(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            environment = settings.read(
                settings.Environment, TOOL / "environment.example.toml", [f"paths.work={folder}"]
            )
            found = {
                bar.score_file(environment, name, full)
                for name in ("a", "a-32", "32-bit")
                for full in (False, True)
            }
        self.assertEqual(len(found), 6)

    def test_a_model_name_leads_to_no_other_folder(self) -> None:
        command_line = importlib.import_module("embedding_training.__main__")
        for name in ("base", "final", "a-32", "32-bit", "bookclerk-a8m-1", "v1.2_b"):
            self.assertEqual(command_line.arguments().parse_args(["score", name]).name, name)
        wrong = ("32-bit/a", "a/b", "a\\b", "/a", "../a", "a/", ".", "..", ".a", "", " ", "a\n")
        steps = (["score"], ["bar"], ["graph"], ["precision"], ["train"], ["tune", "first"])
        for name in wrong:
            for step in (*steps, ["search-weights"]):
                with (
                    self.subTest(step=step, name=name),
                    contextlib.redirect_stderr(io.StringIO()),
                    self.assertRaises(SystemExit),
                ):
                    command_line.arguments().parse_args([*step, name])
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                command_line.arguments().parse_args(["tune", name, "final"])

    def test_an_agreement_just_under_the_bar_misses(self) -> None:
        self.assertFalse(bar.Verdict(bar.AGREEMENT, 0.992, 0.99, 0.98996).passes)


class NameTests(unittest.TestCase):
    """How an owned book's author is found in the catalog."""

    def test_two_spellings_meet(self) -> None:
        for one, other in (
            ("Saki", "SAKI"),
            ("Ovid", "ovid"),
            ("Александр Пушкин", "Пушкин, Александр"),
            ("村上春樹", "村上春樹"),
            ("Brontë, Charlotte", "Charlotte Bronte"),
        ):
            with self.subTest(one=one):
                self.assertTrue(texts.name_forms(one) & texts.name_forms(other))
        self.assertFalse(texts.name_forms("Лев Толстой") & texts.name_forms("Фёдор Достоевский"))
        for name in ("", "...", "Анна", "Saki"):
            self.assertNotIn("", texts.name_forms(name))

    def test_other_names_of_a_person_count(self) -> None:
        people = [
            ("0" * 31 + "1", {"name": "Jane Marrow", "alternateNames": ["Ellis Thornby"]}),
            ("0" * 31 + "2", {"name": "Ellis Thornby"}),
            ("0" * 31 + "3", {"name": "Ellis Marrow", "alternateNames": []}),
        ]
        with tempfile.TemporaryDirectory() as folder:
            books = Path(folder) / "own.jsonl"
            changes = [f"paths.work={folder}", f"paths.own_books={books}"]
            example = TOOL / "environment.example.toml"
            environment = settings.read(settings.Environment, example, changes)
            with self.assertRaises(settings.SettingsError):
                testsets.owned_authors(environment)
            files.write_lines(books, [{"authors": ["Ellis Thornby"]}])
            with (
                mock.patch.object(testsets, "record_files", lambda _: [Path("x")]),
                mock.patch.object(testsets, "table", lambda *_: None),
                mock.patch.object(
                    testsets, "parsed", lambda _: [(k, catalog.Kind.PERSON, r) for k, r in people]
                ),
            ):
                testsets.find_owned_authors(environment)
            found = testsets.owned_authors(environment)
        self.assertEqual(found, {catalog.printed_id("P", key) for key, _ in people[:2]})


class IndexWordTests(unittest.TestCase):
    """The same examples as the tests of ``bookclerk-search``'s text.rs."""

    def words(self, text: str) -> str:
        return " ".join(word for word, _ in index_words.pieces(text))

    def test_what_is_written_and_typed_are_the_same_words(self) -> None:
        for written, typed in (
            ("Harry Potter and the Sorcerer’s Stone", "harry potter and the sorcerers stone"),
            ("Les Misérables", "les miserables"),
            ("J. K. Rowling", "JK Rowling"),
            ("J.R.R. Tolkien", "j r r tolkien"),
            ("Dune: Messiah", "dune messiah"),
            ("Smørrebrød", "smorrebrod"),
            ("The A.B.C. Murders", "the abc murders"),
        ):
            self.assertEqual(self.words(written), self.words(typed))
        self.assertEqual(self.words("I, Robot"), "i robot")
        self.assertEqual(self.words(" -- \U0001f41d "), "")
        self.assertEqual(self.words("x" * 41), "")
        self.assertEqual(self.words("X & Y"), "x y")

    def test_compounds_and_elisions_keep_their_other_spelling(self) -> None:
        for text, also in (
            ("Spider-Man", ["spiderman"]),
            ("L'Étranger", ["etranger"]),
            ("O'Brien", ["brien"]),
            ("Ender's Game", []),
            ("J.K.", []),
        ):
            self.assertEqual(index_words.pieces(text)[0][1], also)

    def test_a_question_leaves_out_common_words(self) -> None:
        with mock.patch.object(index_words, "stemmed", lambda found: found):
            self.assertEqual(
                index_words.question_stems("The Dragon of the North"), {"dragon", "north"}
            )
            self.assertEqual(index_words.question_stems("To the"), {"to", "the"})


@unittest.skipUnless(importlib.util.find_spec("numpy"), "needs numpy, which the plan job lacks")
class NumberTests(unittest.TestCase):
    """The parts that need numpy; run where the requirements are installed."""

    def test_a_pair_that_never_counts_is_no_answer(self) -> None:
        import numpy as np
        from embedding_training import scoring

        vectors, none = np.eye(2), np.zeros((2, 2), bool)
        self.assertEqual(scoring.same_label(vectors, np.array(["a", "b"]), none), 0)
        self.assertEqual(scoring.same_label(vectors, np.array(["a", "a"]), none), 1)

    def test_of_equal_scores_one_comes_first(self) -> None:
        import numpy as np
        from embedding_training import scoring

        places = scoring.places(np.zeros((3, 3)), np.arange(3))
        self.assertEqual(places.tolist(), [0, 1, 2])
        found = scoring.finds(np.ones((3, 1)), np.ones((3, 1)))
        self.assertEqual((places == 0).tolist(), (found == 1).tolist())

    def test_a_language_is_told_by_its_letters(self) -> None:
        from embedding_training.languages import Languages

        english = "the ship that sailed through the thick fog with nobody at the wheel"
        german = "das Schiff, das ohne Steuermann durch den dichten Nebel gefahren ist"
        samples = [("t-eng", english), ("e-en", english), ("t-deu", german), ("e-de", german)]
        languages = Languages([*samples, ("t-tlh", english)])
        self.assertEqual(languages.names, ["eng", "ger"])
        self.assertEqual(languages.of(f"{english} {english}"), "eng")
        self.assertEqual(languages.of(f"{german} {german}"), "ger")
        self.assertIsNone(languages.of(f"{english} {german}"))
        self.assertIsNone(languages.of("the ship"))

    def test_many_books_hide_a_translation(self) -> None:
        import numpy as np
        from embedding_training import evaluate

        places = {"one": [1.0, 0.0], "eins": [0.8, 0.6], "two": [0.0, 1.0], "zwei": [0.0, 1.0]}
        places |= {"near": [0.96, 0.28], "far": [-1.0, 0.0]}

        def embed(asked: Any) -> Any:
            return np.array([places[text.split("\n")[-1]] for text in asked])

        def shelf(*names: str) -> list[dict[str, Any]]:
            return [{"language": "eng", "text": f"T\n{name}"} for name in names]

        tests = [{"authors": ["P1"], "texts": shelf("one", "eins")}]
        tests += [{"authors": ["P2"], "texts": shelf("two", "zwei")}]
        for others, first in ((["far"], 100.0), (["far", "near"], 50.0)):
            data = {"unseen.jsonl": tests, "unseen-others.jsonl": shelf(*others)}
            with mock.patch.object(evaluate, "rows", lambda _, name, data=data: data[name]):
                found = evaluate.many_books(mock.MagicMock(), embed)
            self.assertEqual(found["description, other language, many books"], first)
            self.assertEqual(found["description, other language, many books, first ten"], 100.0)

    def test_vectors_of_other_books_are_refused(self) -> None:
        import numpy as np
        from embedding_training import teachers

        hub = settings.Hub("a/b", "1")
        made = teachers.marks(["one", "two", "three"], hub, "told")
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "train.npy"
            with self.assertRaises(settings.SettingsError):
                teachers.check_marks(path, made)
            np.save(teachers.marks_path(path), made)
            teachers.check_marks(path, made)
            teachers.check_marks(path, made[:2])
            for other in (
                teachers.marks(["two", "one", "three"], hub, "told"),
                teachers.marks(["one", "two", "three", "four"], hub, "told"),
                teachers.marks(["one", "two", "three"], hub, "else"),
                teachers.marks(["one", "two", "three"], settings.Hub("a/b", "2"), "told"),
            ):
                with self.assertRaises(settings.SettingsError):
                    teachers.check_marks(path, other)

    def test_vectors_without_marks_can_be_trusted(self) -> None:
        import numpy as np
        from embedding_training import teachers

        recipe = settings.read(settings.Recipe, TOOL / "recipe.toml")
        teacher, hub = next(iter(recipe.teachers.models.items()))
        example = TOOL / "environment.example.toml"
        with tempfile.TemporaryDirectory() as folder:
            environment = settings.read(settings.Environment, example, [f"paths.work={folder}"])
            texts = [f"book {i}" for i in range(5)]
            paths = {s: teachers.vectors_path(environment, teacher, s) for s in ("val", "train")}
            for split, path in paths.items():
                data = environment.file("data", f"{split}.jsonl")
                files.write_lines(data, [{"text": text} for text in texts])
                np.save(path, np.ones((5, 3), np.float16))
            wanted = teachers.marks(texts, hub, recipe.teachers.instruction)
            empty = np.ones((5, 3), np.float16)
            empty[4] = 0
            for wrong in (np.ones((4, 3)), np.ones((6, 3)), empty):
                np.save(paths["train"], wrong)
                with self.assertRaises(settings.SettingsError):
                    teachers.trust_vectors(environment, recipe, teacher)
                self.assertFalse(teachers.marks_path(paths["train"]).exists())
            np.save(paths["train"], np.ones((5, 3), np.float16))
            teachers.trust_vectors(environment, recipe, teacher)
            for path in paths.values():
                teachers.check_marks(path, wanted)
            np.save(teachers.marks_path(paths["val"]), wanted[::-1])
            with self.assertRaises(settings.SettingsError):
                teachers.trust_vectors(environment, recipe, teacher)

    def test_a_split_that_holds_nothing_out_is_not_kept(self) -> None:
        from embedding_training import own

        books = [{"item": str(i), "authors": ["One"], "series": []} for i in range(50)]
        example = TOOL / "environment.example.toml"
        with tempfile.TemporaryDirectory() as folder:
            environment = settings.read(settings.Environment, example, [f"paths.work={folder}"])
            with (
                mock.patch.object(own, "owned_books", lambda _: books),
                self.assertRaises(settings.SettingsError),
            ):
                own.split(environment)
            self.assertFalse(environment.file("own", "split.json").exists())

    def test_another_spelling_of_a_held_out_author_is_noticed(self) -> None:
        from embedding_training import own

        books = [{"item": "1", "authors": ["Ann Lee"], "series": []}]
        books.append({"item": "2", "authors": ["ANN  LEE"], "series": []})
        example = TOOL / "environment.example.toml"
        with tempfile.TemporaryDirectory() as folder:
            environment = settings.read(settings.Environment, example, [f"paths.work={folder}"])
            files.write_json(environment.file("own", "split.json"), {"held": ["1"]})
            with self.assertRaises(ValueError):
                own.held_out(environment, books)

    @unittest.skipUnless(importlib.util.find_spec("pyarrow"), "needs pyarrow")
    def test_a_record_that_two_files_share_stays_whole(self) -> None:
        import pyarrow as pa

        rows = [("a", 2), ("a", 5), ("b", 2), ("c", 2), ("c", 5), ("d", 5)]
        for cuts in ((), (1,), (2,), (4,), (1, 1, 4), (3, 4, 5)):
            edges = [0, *cuts, len(rows)]
            tables = [
                pa.table(
                    {
                        "key": pa.array([k for k, _ in rows[a:b]], pa.string()),
                        "kind": pa.array([n for _, n in rows[a:b]], pa.int64()),
                    }
                )
                for a, b in itertools.pairwise(edges)
            ]
            found = [t["key"].to_pylist() for t in catalog.whole_records(tables)]
            self.assertEqual([key for part in found for key in part], [key for key, _ in rows])
            seen = [key for part in found for key in set(part)]
            self.assertEqual(len(seen), len(set(seen)), cuts)

    def test_equal_similarities_leave_it_to_the_words(self) -> None:
        import numpy as np
        from embedding_training import search_weights

        self.assertEqual(search_weights.standing(np.full((2, 50), 0.3)).tolist(), [[0.0] * 50] * 2)
        found = search_weights.standing(np.array([[0.0, 0.0, 0.0, 1.0]]))
        self.assertGreater(found[0, 3], 0)

    def test_the_base_model_keeps_its_own_nodes(self) -> None:
        from embedding_training import graph

        recipe = settings.read(settings.Recipe, TOOL / "recipe.toml")
        self.assertEqual(graph.kept_nodes(recipe, "base"), recipe.pack.base_full_precision)
        self.assertEqual(graph.kept_nodes(recipe, "first"), recipe.pack.full_precision)


class CardTests(unittest.TestCase):
    """Which graphics card is looked at, on a computer with two."""

    #: Memory in use by card, in the order nvidia-smi lists them.
    USED = {"GPU-aaa": 100, "GPU-bbb": 8000}

    def check(
        self,
        device: str,
        limit: int,
        order: tuple[str, ...] = ("aaa", "bbb"),
        programs: dict[str, str] | None = None,
    ) -> int:
        """Runs the check and says how often nvidia-smi was asked.

        ``order`` is CUDA's numbering; ``programs`` is what runs on each card.
        """
        asked = 0

        def smi(command: list[str], **_: Any) -> types.SimpleNamespace:
            """Answers like nvidia-smi: for every card unless one is named."""
            nonlocal asked
            asked += 1
            self.assertEqual(command[0], "nvidia-smi")
            cards = [command[command.index("-i") + 1]] if "-i" in command else list(self.USED)
            if "--query-gpu=memory.used" in command:
                lines = [str(self.USED[card]) for card in cards]
            else:
                lines = [(programs or {}).get(card, "") for card in cards]
            return types.SimpleNamespace(stdout="".join(f"{line}\n" for line in lines if line))

        cuda = types.SimpleNamespace(
            get_device_properties=lambda number: types.SimpleNamespace(uuid=order[number])
        )
        torch = types.SimpleNamespace(cuda=cuda)
        with (
            mock.patch.dict(sys.modules, {"torch": torch}),
            mock.patch.object(subprocess, "run", smi),
        ):
            card.check_card(device, limit)
        return asked

    def test_only_the_named_card_counts(self) -> None:
        for device in ("cuda", "cuda:0"):
            self.assertEqual(self.check(device, 500), 2)
        with self.assertRaisesRegex(settings.Busy, "8000 MiB of the memory of cuda:1"):
            self.check("cuda:1", 500)

    def test_the_number_is_the_one_cuda_gives(self) -> None:
        swapped = ("bbb", "aaa")
        self.check("cuda:1", 500, swapped)
        with self.assertRaises(settings.Busy):
            self.check("cuda:0", 500, swapped)
        with self.assertRaises(settings.Busy):
            self.check("cuda", 500, ("bbb",))  # CUDA_VISIBLE_DEVICES=1

    def test_only_this_programs_memory_on_that_card_is_taken_off(self) -> None:
        mine = f"{os.getpid()}, 7900"
        self.check("cuda:1", 500, programs={"GPU-bbb": f"1, 100\n{mine}"})
        with self.assertRaises(settings.Busy):
            self.check("cuda:1", 500, programs={"GPU-aaa": mine})
        with self.assertRaises(settings.Busy):
            self.check("cuda:1", 500, programs={"GPU-bbb": f"{os.getpid()}, [N/A]"})

    def test_no_card_is_asked_about_without_need(self) -> None:
        self.assertEqual(self.check("cuda:1", 0), 0)
        self.assertEqual(self.check("cpu", 500), 0)

    def test_a_device_is_a_kind_and_a_number(self) -> None:
        self.assertEqual(card.split_device("cpu"), ("cpu", 0))
        self.assertEqual(card.split_device("cuda"), ("cuda", 0))
        self.assertEqual(card.split_device("cuda:1"), ("cuda", 1))
        for name in ("cuda:", "cuda:x", "cuda:-1"):
            with self.assertRaises(settings.SettingsError):
                card.split_device(name)


class TranscriptTests(unittest.TestCase):
    """Which windows of an audiobook are heard, and which texts are kept."""

    def parts(self, *lengths: float) -> list[transcribe.Part]:
        starts = [sum(lengths[:i]) for i in range(len(lengths))]
        return [transcribe.Part(Path("x"), s, d) for s, d in zip(starts, lengths, strict=True)]

    def test_windows_stay_inside_one_file_and_out_of_the_credits(self) -> None:
        parts = self.parts(1800, 9000, 7200)
        chapters = [
            {"title": "Opening Credits", "start": 0, "end": 900},
            {"title": "Chapter 1", "start": 900, "end": 16500},
            {"title": "About the Author", "start": 16500, "end": 18000},
        ]
        found = transcribe.windows(parts, chapters)
        self.assertEqual(len(found), transcribe.WINDOWS)
        for window in found:
            self.assertGreaterEqual(window.start, window.part.start)
            end = window.start + transcribe.SECONDS
            self.assertLessEqual(end, window.part.start + window.part.duration)
        self.assertGreaterEqual(found[0].start, 900)
        self.assertLessEqual(found[-1].start + transcribe.SECONDS, 16500)

    def test_a_short_window_is_placed_by_its_own_middle(self) -> None:
        parts = self.parts(*[60] * 20)
        chapters = [{"title": str(i), "start": 60 * i, "end": 60 * i + 60} for i in range(20)]
        silence = [0.0] * (60 * transcribe.SAMPLE_RATE)
        with mock.patch.object(transcribe, "decode", lambda _: silence):
            found = transcribe.transcribe_book(
                {"title": "T", "authors": [], "narrators": [], "series": [], "chapters": chapters},
                parts,
                lambda _sound, _told: " ".join(f"word{i}" for i in range(200)),
            )
        self.assertTrue(found)
        for passage in found:
            self.assertEqual(passage["chapter"], passage["start_ms"] // 60_000 + 1)

    def test_a_short_file_gives_one_window_from_its_start(self) -> None:
        (window,) = transcribe.windows(self.parts(60), [])
        self.assertEqual(window.start, 0)

    def test_made_up_text_is_found_and_replaced(self) -> None:
        told = "War and Peace by Leo Tolstoy. Narrated by Someone Else."
        repeat = "and then he said to her " * 5
        plain = " ".join(f"word{i}" for i in range(30))
        self.assertEqual(transcribe.faults(plain, told), set())
        self.assertEqual(transcribe.faults(f"{plain} War and Peace by Leo Tolstoy", told), {"hint"})
        self.assertEqual(transcribe.faults(repeat, told), {"repeat"})
        self.assertEqual(transcribe.better(repeat, plain, told), plain)
        self.assertEqual(transcribe.better(plain, repeat, told), plain)
        self.assertEqual(
            transcribe.better(plain, plain + " and more" * 5, told), plain + " and more" * 5
        )
        self.assertEqual(transcribe.better(repeat, "too short", told), repeat)

    def test_announcements_count_only_at_the_ends(self) -> None:
        text = "This is Audible. " + "x" * 300
        self.assertFalse(transcribe.usable(text, 0, 16))
        self.assertFalse(transcribe.usable(text, 14, 16))
        self.assertTrue(transcribe.usable(text, 8, 16))
        self.assertFalse(transcribe.usable("music", 8, 16))


if __name__ == "__main__":
    unittest.main()
