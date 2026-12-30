"""The command line: ``python -m embedding_training <step>``."""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any

from . import settings
from .files import differences, manifest, write_json

if TYPE_CHECKING:
    from .graph import Runner

#: The committed recipe.
RECIPE = Path(__file__).resolve().parents[1] / "recipe.toml"

#: Exit status when the graphics card is taken, as in sysexits.h: try later.
TRY_LATER = 75


def model_name(text: str) -> str:
    """Checks what a model is called on the command line.

    Every step puts the name into file names, so it must not lead to another
    folder.

    Args:
        text: The name.

    Returns:
        The same name.

    Raises:
        argparse.ArgumentTypeError: It is not a plain name.
    """
    if not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9._-]*", text):
        raise argparse.ArgumentTypeError(
            f"{text!r} is not a plain name of letters, digits, '.', '_' and '-'"
        )
    return text


def arguments() -> argparse.ArgumentParser:
    """Describes the command line.

    Returns:
        The parser.
    """
    parser = argparse.ArgumentParser(prog="embedding_training", description=__doc__)
    parser.add_argument("--environment", type=Path, default=Path("environment.toml"))
    parser.add_argument("--recipe", type=Path, default=RECIPE)
    parser.add_argument(
        "--set",
        action="append",
        default=[],
        metavar="SECTION.NAME=VALUE",
        help="replace one setting of the environment",
    )
    steps = parser.add_subparsers(dest="step", required=True)

    def step(name: str, text: str) -> argparse.ArgumentParser:
        """Adds one step."""
        return steps.add_parser(name, help=text, description=text)

    step("left-out", "find the owned audiobooks' authors in the catalog")
    export = step("export", "write the catalog books to train on")
    export.add_argument("--files", type=int, help="read only this many record files, for a trial")
    step("test-books", "add descriptions to the test books")
    step("wikipedia", "fetch the title test's introductions")
    step("pairs", "write the translation pairs")
    step("second", "write the pairs of descriptions")
    step("general", "write the general text")
    step("phrases", "have a chat model write search phrases")
    unseen = step("unseen", "write the test of descriptions in two languages")
    unseen.add_argument(
        "--find", action="store_true", help="list new works for it in data/unseen-works.jsonl"
    )
    teach = step("teach", "save a teacher's vectors")
    teach.add_argument("teacher", nargs="*", help="names in the recipe; all when left out")
    trust = step("trust-vectors", "accept saved vectors that have no marks, unverified")
    trust.add_argument("teacher", nargs="*", help="names in the recipe; all when left out")
    train = step("train", "run the first stage")
    train.add_argument("name", type=model_name, help="what to call the weights")
    step("transcribe", "hear windows of the owned audiobooks")
    step("split", "hold out a fifth of the owned audiobooks for good")
    tune = step("tune", "run the last step")
    tune.add_argument("start", type=model_name, help="the first stage's weights")
    tune.add_argument("name", type=model_name, help="what to call the new ones")
    graph = step("graph", "write a model's ONNX graphs")
    graph.add_argument("name", type=model_name, help="the weights, or base")
    precision = step("precision", "try leaving more of the graph in 32 bits")
    precision.add_argument("name", type=model_name)
    score = step("score", "run every test on a model")
    score.add_argument("name", type=model_name, help="the graphs, or base")
    score.add_argument("--full-precision", action="store_true", help="score the 32-bit graph")
    score.add_argument("--phrases", action="store_true", help="run the phrase test too")
    bar = step("bar", "compare a model's scores with the base model's")
    bar.add_argument("name", type=model_name)
    weights = step("search-weights", "try what a spoken word counts in the library's search")
    weights.add_argument("name", type=model_name, help="the graphs, or base")
    weights.add_argument("--worth", type=float, nargs="+", default=[0, 0.25, 0.5, 0.75, 1])
    weights.add_argument("--share", type=float, default=0.5, help="books with a transcript, 0 to 1")
    listing = step("manifest", "write the checksums of the work folder")
    listing.add_argument("--check", type=Path, help="compare with this manifest instead")
    return parser


def loaded(environment: settings.Environment, recipe: settings.Recipe, name: str) -> Runner:
    """Loads a model's 8-bit graph.

    Args:
        environment: Where it is.
        recipe: The base model.
        name: The model.

    Returns:
        The loaded graph.
    """
    from .graph import graph_files, runner

    return runner(environment, recipe, graph_files(environment, name)[1])


def score(environment: settings.Environment, recipe: settings.Recipe, given: Any) -> str:
    """Scores a model and saves the file that ``bar`` reads.

    Args:
        environment: Where the work folder is.
        recipe: The base model.
        given: The command line.

    Returns:
        The scores.
    """
    from . import bar, evaluate, graph, own

    full, rounded = graph.graph_files(environment, given.name)
    embed = graph.runner(environment, recipe, full if given.full_precision else rounded).embed
    result: dict[str, Any] = {"form": "32 bits" if given.full_precision else "8 bits"}
    result |= evaluate.everything(environment, embed, given.phrases)
    if environment.file("own", "split.json").exists():
        result |= own.library_scores(environment, embed)
    # Not rounded: 0.98996 must not pass a bar of 0.99.
    result[bar.AGREEMENT] = graph.agreement(environment, recipe, given.name)
    write_json(bar.score_file(environment, given.name, given.full_precision), result)
    return json.dumps(result, indent=1)


def run(environment: settings.Environment, recipe: settings.Recipe, given: Any) -> tuple[str, bool]:
    """Runs one step.

    Each step's module is imported here and not above, so that the steps
    which need no graphics card need no PyTorch either.

    Args:
        environment: Where to run.
        recipe: How the model is made.
        given: The command line.

    Returns:
        What to print, and whether the step found everything in order.
    """
    match given.step:
        case "left-out":
            from .testsets import find_owned_authors

            return find_owned_authors(environment), True
        case "export":
            from .export import export

            return export(environment, recipe, given.files), True
        case "test-books":
            from .testsets import write_test_books

            return write_test_books(environment), True
        case "wikipedia":
            from .wikipedia import wikipedia

            return wikipedia(environment), True
        case "pairs":
            from .pairs import translations

            return translations(environment, recipe), True
        case "second":
            from .pairs import second_descriptions

            return second_descriptions(environment), True
        case "general":
            from .general import general

            return general(environment), True
        case "phrases":
            from .phrases import phrases

            return phrases(environment, recipe), True
        case "unseen":
            from .unseen import unseen

            return unseen(environment, recipe, given.find), True
        case "teach":
            from .teachers import teach

            names = given.teacher or list(recipe.teachers.models)
            return "\n".join(teach(environment, recipe, name) for name in names), True
        case "trust-vectors":
            from .teachers import trust_vectors

            names = given.teacher or list(recipe.teachers.models)
            return "\n".join(trust_vectors(environment, recipe, name) for name in names), True
        case "train":
            from .train import train

            return train(environment, recipe, given.name), True
        case "transcribe":
            from .transcribe import transcribe

            return transcribe(environment), True
        case "split":
            from .own import split

            return split(environment), True
        case "tune":
            from .own import tune

            return tune(environment, recipe, given.start, given.name), True
        case "graph":
            from .graph import make_graphs

            return make_graphs(environment, recipe, given.name), True
        case "precision":
            from .graph import try_precision

            return try_precision(environment, recipe, given.name), True
        case "score":
            return score(environment, recipe, given), True
        case "bar":
            from .bar import report

            return report(environment, recipe, given.name)
        case "search-weights":
            from .search_weights import search_weights

            embed = loaded(environment, recipe, given.name).embed
            return search_weights(environment, embed, given.worth, given.share), True
        case "manifest":
            if given.check:
                expected = json.loads(given.check.read_text(encoding="utf-8"))
                problems = differences(environment.paths.work, expected)
                return "\n".join(problems) or "every listed file is as it was", not problems
            write_json(environment.file("manifest.json"), manifest(environment.paths.work))
            return str(environment.file("manifest.json")), True
    raise AssertionError(given.step)


def main() -> int:
    """Runs the command line.

    Returns:
        0 when the step is done and in order, 1 when it found a problem, 2
        for wrong settings and 75 when the graphics card is taken.
    """
    # Transcripts and drafts of a private library: for this user only.
    os.umask(0o077)
    # Transformers would otherwise fetch faster kernels, which are code, from
    # Hugging Face for models that ask for them.
    os.environ["USE_HUB_KERNELS"] = "0"
    given = arguments().parse_args()
    try:
        environment = settings.read(settings.Environment, given.environment, given.set)
        recipe = settings.read(settings.Recipe, given.recipe)
        text, fine = run(environment, recipe, given)
    except settings.SettingsError as error:
        print(error, file=sys.stderr)
        return 2
    except settings.Busy as error:
        print(error, file=sys.stderr)
        return TRY_LATER
    print(text)
    return 0 if fine else 1


if __name__ == "__main__":
    sys.exit(main())
