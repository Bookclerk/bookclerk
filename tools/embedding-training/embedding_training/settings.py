"""What the steps are told: a recipe, and where they run.

The recipe (``recipe.toml``) says how a model is made and is the same for
everybody. The environment (``environment.toml``) says where one person's
files, graphics card and servers are. Both files are checked when they are
read, so a misspelled name fails at once and not hours into a run.
"""

from __future__ import annotations

import dataclasses
import tomllib
import types
import typing
from pathlib import Path
from typing import Any


class SettingsError(Exception):
    """A settings file is missing something or holds something unknown."""


class Busy(Exception):
    """Another program uses the graphics card."""


@dataclasses.dataclass(frozen=True)
class Hub:
    """A model on Hugging Face, pinned."""

    repository: str
    revision: str


@dataclasses.dataclass(frozen=True)
class Base(Hub):
    """The model that is trained."""

    #: Path of the published 32-bit ONNX graph in the repository.
    graph: str
    #: Path of the tokenizer file in the repository.
    tokenizer: str


@dataclasses.dataclass(frozen=True)
class Teachers:
    """The models whose vectors the first stage copies."""

    #: Text put before every description.
    instruction: str
    #: Each teacher by the name of its folder under ``teachers/``.
    models: dict[str, Hub]


@dataclasses.dataclass(frozen=True)
class Phrases(Hub):
    """The chat model that writes search phrases, and how it is asked."""

    #: Books asked about for training; some answers are rejected.
    books: int
    #: Books asked about for the phrase test.
    test_books: int
    seed: int
    temperature: float
    top_p: float
    max_tokens: int


@dataclasses.dataclass(frozen=True)
class Weights:
    """What each goal of the first stage weighs in the loss; 0 leaves it out."""

    #: Copy how the teachers compare the books of a batch.
    teachers: float
    #: A title finds its own book.
    title: float
    #: A title or description finds itself in another language.
    translations: float
    #: Stay near the base model on general text.
    general_anchor: float
    #: Stay near the base model on the books themselves.
    book_anchor: float
    #: One description of a work finds another.
    second_descriptions: float
    #: A search phrase finds the book it was written for.
    phrases: float


@dataclasses.dataclass(frozen=True)
class Train:
    """The first stage."""

    #: Rows of ``data/train.jsonl`` used, from the first.
    books: int
    batch: int
    #: Highest learning rate of the one-cycle schedule.
    rate: float
    epochs: int
    weights: Weights


@dataclasses.dataclass(frozen=True)
class Tune:
    """The last step, on transcripts of owned audiobooks."""

    steps: int
    rate: float
    #: Weight of staying near the first stage's vectors on catalog books.
    anchor: float
    #: Weight of the translation pairs.
    translations: float


@dataclasses.dataclass(frozen=True)
class Pack:
    """How the 8-bit form is made."""

    #: Nodes of the trained model's graph left in 32-bit floats.
    full_precision: tuple[str, ...]
    #: The same for the base model, which the bar compares with.
    base_full_precision: tuple[str, ...]


@dataclasses.dataclass(frozen=True)
class Bar:
    """What a new model has to reach."""

    #: Least share of same-genre books among the ten nearest, in percent.
    same_genre: float
    #: Most points any other judged measure may lie under the base model.
    slack: float
    #: Least cosine similarity of the 8-bit form to the 32-bit one.
    agreement: float


@dataclasses.dataclass(frozen=True)
class Recipe:
    """How one model is made."""

    #: Catalog id of the model, such as ``bookclerk-a8m-1``.
    id: str
    #: Seed of both training stages.
    seed: int
    base: Base
    teachers: Teachers
    phrases: Phrases
    train: Train
    tune: Tune
    pack: Pack
    bar: Bar


@dataclasses.dataclass(frozen=True)
class Paths:
    """Folders and files on this computer."""

    #: Where every step reads and writes.
    work: Path
    open_library_records: Path
    wikidata_records: Path
    #: Tatoeba's sentence export.
    tatoeba: Path
    #: The Europarl source release.
    europarl: Path
    #: Owned audiobooks, one JSON object a line, or None.
    own_books: Path | None


@dataclasses.dataclass(frozen=True)
class Device:
    """What the steps may use of this computer."""

    #: PyTorch device name.
    train: str
    threads: int
    #: Graphics memory other programs may hold, in MiB; 0 means any.
    busy_mib: int
    #: Characters a batch when vectors are made, padding included.
    batch_chars: int
    #: The same for the teachers, which need more memory a character.
    teacher_batch_chars: int
    #: Whether training recomputes activations to save memory.
    checkpointing: bool


@dataclasses.dataclass(frozen=True)
class Chat:
    """The chat server that writes search phrases."""

    #: Address without the ``/v1/…`` path.
    url: str
    #: Requests sent at once.
    parallel: int


@dataclasses.dataclass(frozen=True)
class Speech:
    """The speech model that transcribes owned audiobooks."""

    #: faster-whisper model name or folder.
    model: str
    compute_type: str
    batch: int


@dataclasses.dataclass(frozen=True)
class Wikipedia:
    """How Wikipedia is asked for the introductions of the title test."""

    #: ``User-Agent`` header; Wikimedia wants a name and a contact in it.
    user_agent: str


@dataclasses.dataclass(frozen=True)
class Environment:
    """Where the steps run."""

    paths: Paths
    device: Device
    chat: Chat
    speech: Speech
    wikipedia: Wikipedia
    #: Local folders to use for Hugging Face repositories.
    models: dict[str, Path]

    def file(self, *parts: str) -> Path:
        """Gives a path in the work folder and makes the folders above it.

        Args:
            *parts: Path below the work folder.

        Returns:
            The path; the file itself may not exist yet.
        """
        path = self.paths.work.joinpath(*parts)
        path.parent.mkdir(parents=True, exist_ok=True)
        return path


def build(kind: Any, value: Any, name: str, root: Path) -> Any:
    """Checks one parsed TOML value against a type and converts it.

    Args:
        kind: A dataclass, or a type one of the dataclasses here uses.
        value: What the file holds.
        name: Where the value stands, for messages.
        root: Folder that relative paths start at.

    Returns:
        The converted value.

    Raises:
        SettingsError: The value does not fit.
    """
    if dataclasses.is_dataclass(kind) and isinstance(kind, type):
        if not isinstance(value, dict):
            raise SettingsError(f"{name}: expected a table")
        hints = typing.get_type_hints(kind)
        prefix = f"{name}." if name else ""
        unknown = sorted(set(value) - set(hints))
        missing = sorted(set(hints) - set(value))
        if unknown:
            raise SettingsError(f"unknown setting {prefix}{unknown[0]}")
        if missing:
            raise SettingsError(f"missing setting {prefix}{missing[0]}")
        return kind(**{k: build(hints[k], v, prefix + k, root) for k, v in value.items()})
    origin = typing.get_origin(kind)
    if origin is dict:
        if not isinstance(value, dict):
            raise SettingsError(f"{name}: expected a table")
        inner = typing.get_args(kind)[1]
        return {k: build(inner, v, f"{name}.{k}", root) for k, v in value.items()}
    if origin is tuple:
        if not isinstance(value, list):
            raise SettingsError(f"{name}: expected a list")
        inner = typing.get_args(kind)[0]
        return tuple(build(inner, v, name, root) for v in value)
    if origin is types.UnionType:  # an optional path; empty means none
        return None if value == "" else build(Path, value, name, root)
    if kind is Path:
        if not isinstance(value, str) or not value:
            raise SettingsError(f"{name}: expected a path")
        return root / Path(value).expanduser()
    if kind is float and type(value) is int:
        return float(value)
    if type(value) is not kind:
        raise SettingsError(f"{name}: expected {kind.__name__}")
    return value


def override(table: dict[str, Any], assignment: str) -> None:
    """Applies one ``section.name=value`` from the command line.

    Args:
        table: The parsed file, changed in place.
        assignment: The setting and its value. The value is read as TOML and,
            when it is not TOML, taken as text.

    Raises:
        SettingsError: There is no ``=`` or no section.
    """
    name, equals, text = assignment.partition("=")
    section, dot, key = name.strip().partition(".")
    if not equals or not dot:
        raise SettingsError(f"--set wants section.name=value, not {assignment!r}")
    try:
        value = tomllib.loads(f"value = {text}")["value"]
    except tomllib.TOMLDecodeError:
        value = text
    table.setdefault(section, {})[key] = value


def read(kind: Any, path: Path, overrides: typing.Sequence[str] = ()) -> Any:
    """Reads a recipe or an environment.

    Args:
        kind: ``Recipe`` or ``Environment``.
        path: The TOML file.
        overrides: ``section.name=value`` replacements.

    Returns:
        The checked settings.

    Raises:
        SettingsError: The file cannot be read or does not fit.
    """
    try:
        table = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise SettingsError(f"{path}: {error}") from error
    for assignment in overrides:
        override(table, assignment)
    return build(kind, table, "", path.resolve().parent)
