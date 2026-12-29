"""General text in many languages, which keeps the model from forgetting them.

Sentences from Tatoeba (CC BY 2.0 FR) and paragraphs of the European
Parliament's debates (Europarl). Both archives are read in place.
"""

from __future__ import annotations

import io
import random
import re
import tarfile
from collections.abc import Iterator

from .files import Reservoir, write_lines
from .settings import Environment

#: Most texts of one language from one source.
MOST = 6000

#: Languages with fewer texts from a source are left out.
FEWEST = 500

#: Share of the debates' files that is read.
SHARE = 0.08


def sentence(line: str) -> tuple[str, str] | None:
    """Reads one line of Tatoeba's export.

    Args:
        line: A number, a language and a sentence between tabs.

    Returns:
        The language code and the sentence; None for a short sentence or a
        line of another shape.
    """
    parts = line.rstrip("\n").split("\t")
    if len(parts) < 3 or len(parts[2]) < 12 or not re.fullmatch("[a-z]{3}", parts[1]):
        return None
    return parts[1], parts[2]


def paragraphs(text: str) -> Iterator[str]:
    """Splits one session of the debates at its markup.

    Args:
        text: A file of the source release.

    Yields:
        Paragraphs of 200 characters or more, each on one line.
    """
    for part in re.split(r"<[^>]*>", text):
        joined = " ".join(part.split())
        if len(joined) >= 200:
            yield joined


def general(environment: Environment) -> str:
    """Writes ``general.jsonl`` and, held out, ``general-val.jsonl``.

    Args:
        environment: Where the archives and the work folder are.

    Returns:
        A summary with the counts.
    """
    chance = random.Random(5)
    sample = Reservoir(MOST, chance)
    with tarfile.open(environment.paths.tatoeba) as archive:
        for member in archive:
            if file := archive.extractfile(member):
                for line in io.TextIOWrapper(file, encoding="utf-8"):
                    if found := sentence(line):
                        sample.add(f"t-{found[0]}", found[1])
    with tarfile.open(environment.paths.europarl) as archive:
        for member in archive:
            name = re.search(r"txt/([a-z]{2})/[^/]+\.txt$", member.name)
            if not name or not member.isfile() or chance.random() > SHARE:
                continue
            if file := archive.extractfile(member):
                for text in paragraphs(file.read().decode("utf-8", "replace")):
                    sample.add(f"e-{name[1]}", text[: chance.choice((300, 700, 1200))])
    rows = [
        {"src": source, "text": text}
        for source, texts in sample.kept.items()
        if len(texts) >= FEWEST
        for text in texts
    ]
    chance.shuffle(rows)
    held = len(rows) // 20
    write_lines(environment.file("data", "general-val.jsonl"), rows[:held])
    write_lines(environment.file("data", "general.jsonl"), rows[held:])
    return f"{len(rows)} texts in {len({row['src'] for row in rows})} samples"
