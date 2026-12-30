"""Judges a trained model against the model it would replace.

Both are scored in 8 bits, the form that ships.
"""

from __future__ import annotations

import dataclasses
import json
from pathlib import Path
from typing import Any

from .settings import Bar, Environment, Recipe

#: Measured against a fixed number.
GENRE = "same genre"

#: Measured against the base model.
AGAINST_BASE = (
    "next in series",
    "right series first, held-out books",
    "description, other language",
    "description, other language, many books",
    "titles en-de",
    "titles en-es",
    "titles en-fr",
    "same work en-es",
)

#: Least similarity of the two forms.
AGREEMENT = "8-bit agreement"


@dataclasses.dataclass(frozen=True)
class Verdict:
    """How one measure came out."""

    measure: str
    base: float
    #: Least value that passes.
    bar: float
    model: float

    @property
    def passes(self) -> bool:
        """Whether the model reaches the bar."""
        return self.model >= self.bar


def score_file(environment: Environment, name: str, full_precision: bool = False) -> Path:
    """Says where a model's scores are.

    Args:
        environment: Where the work folder is.
        name: The model.
        full_precision: Whether the 32-bit form was scored.

    Returns:
        The file. The 32-bit scores have a folder of their own, so that no
        model's name can stand for them.
    """
    folder = ("32-bit",) if full_precision else ()
    return environment.file("scores", *folder, f"{name}.json")


def judge(base: dict[str, Any], model: dict[str, Any], bar: Bar) -> list[Verdict]:
    """Applies the bar.

    Args:
        base: The base model's scores.
        model: The trained model's.
        bar: What to reach.

    Returns:
        One verdict for each judged measure.

    Raises:
        KeyError: A judged measure was not scored. A missing score is never
            taken for a pass.
    """
    least = {GENRE: bar.same_genre}
    least |= {name: round(base[name] - bar.slack, 2) for name in AGAINST_BASE}
    least |= {AGREEMENT: bar.agreement}
    return [Verdict(name, base[name], value, model[name]) for name, value in least.items()]


def report(environment: Environment, recipe: Recipe, name: str) -> tuple[str, bool]:
    """Compares two saved score files.

    Args:
        environment: Where the work folder is.
        recipe: The bar.
        name: The trained model.

    Returns:
        A table, and whether every line passes.
    """
    base, model = (
        json.loads(score_file(environment, which).read_text(encoding="utf-8"))
        for which in ("base", name)
    )
    verdicts = judge(base, model, recipe.bar)
    lines = [f"{'measure':40} {'base':>8} {'bar':>8} {'model':>8}"]
    lines += [
        f"{v.measure:40} {v.base:8.5g} {v.bar:8.5g} {v.model:8.5g}  {'ok' if v.passes else 'MISSES'}"
        for v in verdicts
    ]
    passes = all(verdict.passes for verdict in verdicts)
    return "\n".join([*lines, "passes" if passes else "does not pass"]), passes
