"""Tells which language a description is in, by its letters.

Catalog records often name the wrong language, or none. A naive Bayes
classifier over runs of one to three letters learns the languages from the
general text (``general``), so it needs no download and no trained model.
"""

from __future__ import annotations

import collections
import math
import re
from collections.abc import Iterable

import numpy as np

#: The general text's samples by the catalog's code for their language.
#: ``t-`` marks a sample of Tatoeba and ``e-`` one of Europarl.
SAMPLES = {
    "afr": "t-afr",
    "ara": "t-ara",
    "baq": "t-eus",
    "bul": "t-bul e-bg",
    "cat": "t-cat",
    "chi": "t-cmn",
    "cze": "t-ces e-cs",
    "dan": "t-dan e-da",
    "dut": "t-nld e-nl",
    "eng": "t-eng e-en",
    "est": "t-est e-et",
    "fin": "t-fin e-fi",
    "fre": "t-fra e-fr",
    "ger": "t-deu e-de",
    "gle": "t-gle",
    "glg": "t-glg",
    "gre": "t-ell e-el",
    "heb": "t-heb",
    "hin": "t-hin",
    "hrv": "t-hrv",
    "hun": "t-hun e-hu",
    "ice": "t-isl",
    "ind": "t-ind",
    "ita": "t-ita e-it",
    "jpn": "t-jpn",
    "kor": "t-kor",
    "lat": "t-lat",
    "lav": "t-lvs e-lv",
    "lit": "t-lit e-lt",
    "nor": "t-nob",
    "per": "t-pes",
    "pol": "t-pol e-pl",
    "por": "t-por e-pt",
    "rum": "t-ron e-ro",
    "rus": "t-rus",
    "slo": "t-slk e-sk",
    "slv": "t-slv e-sl",
    "spa": "t-spa e-es",
    "srp": "t-srp",
    "swe": "t-swe e-sv",
    "tur": "t-tur",
    "ukr": "t-ukr",
    "vie": "t-vie",
    "wel": "t-cym",
}

#: Runs a text needs before its language is told.
FEWEST_RUNS = 60

#: How far ahead of the second language the first has to be, in mean log
#: probability a run.
CLEAR = 0.03


def letter_runs(text: str) -> list[str]:
    """Gives the runs of one, two and three letters in a text.

    Args:
        text: Any text.

    Returns:
        Every run, with one space between words and at both ends.
    """
    spaced = " " + " ".join(re.findall(r"[^\W\d_]+", text.lower())) + " "
    return [spaced[i : i + n] for n in (1, 2, 3) for i in range(len(spaced) - n + 1)]


class Languages:
    """What the letters of each language look like."""

    def __init__(self, texts: Iterable[tuple[str, str]]) -> None:
        """Learns the languages.

        Args:
            texts: A sample's name and a text of it; samples that ``SAMPLES``
                does not list are passed over.
        """
        code = {sample: name for name, samples in SAMPLES.items() for sample in samples.split()}
        counts: dict[str, collections.Counter[str]] = collections.defaultdict(collections.Counter)
        for sample, text in texts:
            if sample in code:
                counts[code[sample]].update(letter_runs(text[:300]))
        self.names = sorted(counts)
        known = sorted({run for found in counts.values() for run, n in found.items() if n > 1})
        #: Each run's row in ``scores``; row 0 is for a run never seen.
        self.rows = {run: row for row, run in enumerate(known, 1)}
        self.scores = np.zeros((len(known) + 1, len(self.names)), np.float32)
        for column, name in enumerate(self.names):
            often = {run: n for run, n in counts[name].items() if n > 1}
            total = sum(often.values()) + 100_000
            self.scores[:, column] = math.log(0.5 / total)
            for run, n in often.items():
                self.scores[self.rows[run], column] = math.log((n + 0.5) / total)

    def nearest(self, text: str) -> tuple[str | None, float]:
        """Finds the likeliest language of a text's first 600 characters.

        Args:
            text: Any text.

        Returns:
            The catalog's code, None for too short a text, and how far it is
            ahead of the second.
        """
        found = letter_runs(text[:600])
        if len(found) < FEWEST_RUNS:
            return None, 0.0
        mean = self.scores[[self.rows.get(run, 0) for run in found]].mean(0)
        first, second = np.argsort(-mean)[:2]
        return self.names[first], float(mean[first] - mean[second])

    def of(self, text: str) -> str | None:
        """Tells a text's language when both of its halves agree clearly.

        Args:
            text: A description.

        Returns:
            The catalog's code; None for a doubtful text or one in two
            languages.
        """
        half = len(text) // 2
        (start, ahead), (end, also) = self.nearest(text[:half]), self.nearest(text[half:])
        return start if start == end and min(ahead, also) > CLEAR else None
