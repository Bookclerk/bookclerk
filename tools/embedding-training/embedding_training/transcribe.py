"""Hears sixteen short windows of every audiobook you own.

``paths.own_books`` lists the books, one JSON object a line::

    {"item", "title", "subtitle", "authors", "narrators",
     "series": [{"name", "sequence"}], "description": {"text"},
     "files": ["part 1.m4b", ...],
     "chapters": [{"title", "start", "end"}]}

``item`` is any id of your own. ``files`` are in playing order, relative to
the list. ``chapters`` (seconds in the whole book) may be left out.
"""

from __future__ import annotations

import collections
import dataclasses
import json
import re
import subprocess
from collections.abc import Callable, Sequence
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .files import read_lines
from .settings import Environment, SettingsError
from .texts import runs, words

if TYPE_CHECKING:
    import numpy as np

    #: Turns sound into text, told a hint or nothing.
    Hear = Callable[[np.ndarray, str | None], str]

#: Most windows of one book, and the length of one in seconds.
WINDOWS, SECONDS = 16, 120.0

#: Samples a second the speech model wants.
SAMPLE_RATE = 16_000

#: Fewest characters a window with speech gives.
FEWEST_CHARS = 200

#: Chapters at either end that are not the book itself.
EDGE = re.compile(
    r"\b(credits?|intro(duction)?|outro|copyright|dedication|epigraph|title page|contents|"
    r"acknowledg\w*|about the (author|narrator)|preview|excerpt|also by|foreword|preface|"
    r"front matter|author'?s note)\b",
    re.IGNORECASE,
)

#: What a publisher says at the start and the end, such as the title.
ANNOUNCEMENT = re.compile(
    r"this is audible|audible hopes|has been a production|production of|published by|"
    r"publishing presents|audio presents|(narrated|read|performed) (for you )?by|"
    r"recorded (at|by)|copyright",
    re.IGNORECASE,
)


@dataclasses.dataclass(frozen=True)
class Part:
    """One audio file of a book."""

    path: Path
    #: Where it starts in the book, in seconds.
    start: float
    duration: float


@dataclasses.dataclass(frozen=True)
class Window:
    """A stretch of one file."""

    part: Part
    #: Where it starts in the book, in seconds.
    start: float


def windows(parts: Sequence[Part], chapters: Sequence[dict[str, Any]]) -> list[Window]:
    """Spreads windows evenly over the body of a book.

    Args:
        parts: The book's files in order.
        chapters: Its chapters, which may be none.

    Returns:
        The windows, each inside one file.
    """
    total = parts[-1].start + parts[-1].duration
    low, high = 0.03 * total, 0.97 * total
    for chapter in chapters:
        if not EDGE.search(chapter["title"] or ""):
            continue
        if chapter["start"] < 0.10 * total:
            low = max(low, min(chapter["end"], 0.15 * total))
        if chapter["start"] > 0.85 * total:
            high = min(high, chapter["start"])
    count = max(1, min(WINDOWS, int((high - low) // SECONDS)))
    found = []
    for place in range(count):
        middle = low + (high - low) * (place + 0.5) / count
        part = next((p for p in parts if p.start <= middle < p.start + p.duration), parts[-1])
        latest = part.start + part.duration - SECONDS
        found.append(Window(part, max(part.start, min(middle - SECONDS / 2, latest))))
    return found


def hint(book: dict[str, Any]) -> str:
    """Writes what the speech model is told, so that names come out right.

    Args:
        book: The book.

    Returns:
        Its title, authors, series and narrators in one line.
    """
    text = str(book["title"])
    if book["authors"]:
        text += " by " + ", ".join(book["authors"][:4])
    if book["series"]:
        text += ". Series: " + "; ".join(series["name"] for series in book["series"])
    if book["narrators"]:
        text += ". Narrated by " + ", ".join(book["narrators"][:4])
    return (text + ".")[:400]


def faults(text: str, told: str) -> set[str]:
    """Finds the two ways a speech model makes text up.

    Args:
        text: What it heard.
        told: The hint it was given.

    Returns:
        ``hint`` when it repeats six words of the hint, ``repeat`` when it
        says six words four times or more.
    """
    found = set()
    spoken = words(text)
    if len(spoken) >= 6 and len(words(told)) >= 6 and runs(text, 6) & runs(told, 6):
        found.add("hint")
    counts = collections.Counter(tuple(spoken[i : i + 6]) for i in range(len(spoken) - 5))
    if max(counts.values(), default=0) >= 4:
        found.add("repeat")
    return found


def better(first: str, second: str, told: str) -> str:
    """Chooses between a text heard with a hint and one heard without.

    Args:
        first: With the hint.
        second: Without it.
        told: The hint.

    Returns:
        The second when it is less made up and not much shorter, or no worse
        and clearly longer; else the first.
    """
    before, after = len(faults(first, told)), len(faults(second, told))
    had, has = len(words(first)), len(words(second))
    if (after < before and has > 0.6 * had) or (after <= before and has > 1.15 * had):
        return second
    return first


def usable(text: str, place: int, count: int) -> bool:
    """Says whether a window's text is part of the book.

    Args:
        text: The text.
        place: Which window it is, from 0.
        count: How many the book has.

    Returns:
        False for music and silence, and for a publisher's announcement in
        the first or last two windows.
    """
    outer = place < 2 or place >= count - 2
    return len(text) >= FEWEST_CHARS and not (outer and ANNOUNCEMENT.search(text))


def transcribe_book(
    book: dict[str, Any], parts: Sequence[Part], hear: Hear
) -> list[dict[str, Any]]:
    """Hears one book's windows, the doubtful ones twice.

    Args:
        book: The book.
        parts: Its files.
        hear: The speech model.

    Returns:
        The passages, in order.
    """
    told, chapters = hint(book), book.get("chapters") or []
    chosen = windows(parts, chapters)
    sounds = [decode(window) for window in chosen]
    texts = [hear(sound, told) for sound in sounds]
    kept = sorted(len(words(text)) for i, text in enumerate(texts) if usable(text, i, len(texts)))
    usual = kept[len(kept) // 2] if kept else 0
    passages = []
    total = parts[-1].start + parts[-1].duration
    for place, (window, sound, text) in enumerate(zip(chosen, sounds, texts, strict=True)):
        seconds = len(sound) / SAMPLE_RATE
        slow = len(words(text)) < max(0.6 * usual, 150 * seconds / SECONDS)
        if slow or faults(text, told) or not usable(text, place, len(texts)):
            again = hear(sound, None)
            text = better(text, again, told) if usable(text, place, len(texts)) else again
        if not usable(text, place, len(texts)):
            continue
        middle = window.start + SECONDS / 2
        numbers = [i for i, c in enumerate(chapters, 1) if c["start"] <= middle < c["end"]]
        passages.append(
            {
                "start_ms": round(window.start * 1000),
                "end_ms": round((window.start + seconds) * 1000),
                "position": round(middle / total, 4),
                "chapter": numbers[0] if numbers else None,
                "text": text,
            }
        )
    return passages


def measure(folder: Path, names: Sequence[str]) -> list[Part]:
    """Asks ``ffprobe`` how long a book's files are.

    Args:
        folder: What the names are relative to.
        names: The files in playing order.

    Returns:
        The files with their place in the book.
    """
    parts, start = [], 0.0
    for name in names:
        path = folder / name
        command = ["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]
        # "file:" keeps a name with a colon from being read as an address.
        reply = subprocess.run(
            [*command, f"file:{path}"], capture_output=True, text=True, check=True, timeout=600
        )
        parts.append(Part(path, start, float(reply.stdout)))
        start += parts[-1].duration
    return parts


def decode(window: Window) -> np.ndarray:
    """Reads one window's sound with ``ffmpeg``.

    Args:
        window: The window.

    Returns:
        One channel at ``SAMPLE_RATE``, as 32-bit floats.
    """
    import numpy as np

    offset = window.start - window.part.start
    command = ["ffmpeg", "-v", "error", "-nostdin", "-ss", f"{offset:.3f}", "-t", str(SECONDS)]
    command += ["-i", f"file:{window.part.path}", "-vn", "-ac", "1", "-ar", str(SAMPLE_RATE)]
    reply = subprocess.run(
        [*command, "-f", "f32le", "pipe:1"], capture_output=True, check=True, timeout=600
    )
    return np.frombuffer(reply.stdout, np.float32)


def split_device(name: str) -> tuple[str, int]:
    """Splits a device's name as PyTorch writes it.

    The speech library takes the kind and the number apart.

    Args:
        name: ``cpu``, ``cuda`` or, for one card of several, ``cuda:1``.

    Returns:
        The kind and the number; 0 when the name has none.

    Raises:
        SettingsError: What follows the colon is not a number.
    """
    kind, colon, number = name.partition(":")
    if colon and not (number.isascii() and number.isdigit()):
        raise SettingsError(f"device.train: {name!r} is not a device")
    return kind, int(number or 0)


def transcribe(environment: Environment) -> str:
    """Writes ``own/transcripts.jsonl``.

    Can be stopped at any time and goes on where it was.

    Args:
        environment: The list of books and the speech model.

    Returns:
        A summary with counts only.

    Raises:
        SettingsError: No list of books is set.
    """
    if environment.paths.own_books is None:
        raise SettingsError("set paths.own_books to the list of your audiobooks")
    from faster_whisper import BatchedInferencePipeline, WhisperModel

    speech, device = environment.speech, environment.device
    kind, index = split_device(device.train)
    network = WhisperModel(
        speech.model,
        device=kind,
        device_index=index,
        compute_type=speech.compute_type,
        cpu_threads=device.threads,
    )
    pipeline = BatchedInferencePipeline(network)

    def hear(sound: np.ndarray, told: str | None) -> str:
        """Runs the speech model on one window."""
        segments, _ = pipeline.transcribe(
            sound, batch_size=speech.batch, vad_filter=True, initial_prompt=told
        )
        return " ".join(segment.text.strip() for segment in segments).strip()

    out = environment.file("own", "transcripts.jsonl")
    done = {book["item"] for book in read_lines(out)} if out.exists() else set()
    books = list(read_lines(environment.paths.own_books))
    failed = count = 0
    with out.open("a", encoding="utf-8") as file:
        for book in books:
            if book["item"] in done:
                continue
            try:
                parts = measure(environment.paths.own_books.parent, book["files"])
                passages = transcribe_book(book, parts, hear)
            except (OSError, ValueError, IndexError, subprocess.SubprocessError) as error:
                # Only the kind of error: its text can name the book.
                failed += 1
                print(f"a book failed: {type(error).__name__}", flush=True)
                continue
            row = {key: value for key, value in book.items() if key != "files"}
            file.write(json.dumps(row | {"passages": passages}, ensure_ascii=False) + "\n")
            file.flush()
            count += len(passages)
            print(f"{count} passages", flush=True)
    return f"{len(books)} books, {failed} failed"
