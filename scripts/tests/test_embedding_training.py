#!/usr/bin/env python3
"""The embedding model's training scripts, without the packages they train with.

Checks what can be checked with the standard library: settings, catalog ids,
the texts a book is embedded from, the bar, and the choice of windows and
phrases. A chat server's and Wikipedia's replies are untrusted input
(docs/contributing/fuzzing.md): the corpus is replayed and mutated, and every
answer is held against an oracle that reads the reply on its own.
"""

from __future__ import annotations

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
    pairs,
    phrases,
    settings,
    testsets,
    texts,
    transcribe,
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
        # These three come from the committed lists, which left_out covers.
        listed = {"genre-test.jsonl", "genre-dev.jsonl", "wikipedia.jsonl"}
        self.assertEqual(read - listed, set(testsets.DEVELOPMENT))

    def test_the_series_test_needs_two_books_of_a_series(self) -> None:
        rows = [
            {"text": t, "authors": [], "series": s}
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
