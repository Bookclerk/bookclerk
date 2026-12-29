"""Judges a trained model against the model it would replace.

Both are scored in 8 bits, the form that ships.
"""

from __future__ import annotations

import dataclasses
import json
from typing import Any

from .settings import Bar, Environment, Recipe

#: Measured against a fixed number.
GENRE = "same genre"

#: Measured against the base model.
AGAINST_BASE = (
    "next in series",
    "right series first, held-out books",
    "description, other language",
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
        json.loads(environment.file("scores", f"{which}.json").read_text(encoding="utf-8"))
        for which in ("base", name)
    )
    verdicts = judge(base, model, recipe.bar)
    lines = [f"{'measure':38} {'base':>8} {'bar':>8} {'model':>8}"]
    lines += [
        f"{v.measure:38} {v.base:8.4g} {v.bar:8.4g} {v.model:8.4g}  {'ok' if v.passes else 'MISSES'}"
        for v in verdicts
    ]
    passes = all(verdict.passes for verdict in verdicts)
    return "\n".join([*lines, "passes" if passes else "does not pass"]), passes
