#!/usr/bin/env python3
"""Build, check and publish the model packs.

A model pack is the directory a first-party model plugin reads. An embedding
pack (`docs/internals/model-packs.md`, the `embedder` plugin) is `model.json`,
the cut ONNX graph, the SentencePiece Lite tokenizer and the token rows. A
speech pack (`docs/internals/speech-model-packs.md`, the `transcriber`
plugin) is `model.json` and the model's graphs: for a transducer the
published encoder and decoder with the vocabulary in `model.json`, for a
Whisper model three graphs with 8-bit weights made here from the published
full-precision ones, and a token table. This script makes one from a published model, proves the
plugin gives the published model's answers from it, and publishes it to a
container registry as an OCI artifact.

Everything it reads is pinned in `scripts/model-packs/models.json`: the
upstream repository, revision, and the size and SHA-256 of each file it
downloads, and the SHA-256 of the `model.json` and of the OCI manifest the
build must produce. A build that produces anything else fails, so the packs a
node downloads are the ones a reviewer could rebuild.

Commands (each takes `--model <id>`; see `--help`):

    fetch    download the pinned upstream files into the work directory
    build    write the pack and its OCI manifest
    check    compare the plugin's answers with the published model's
    pin      compare the built digests with models.json (or rewrite them)
    publish  push the pack's files and manifest to a registry

`fetch`, `pin` and `publish` use only the standard library. `build` and
`check` need the packages in `scripts/model-packs/requirements.txt`, the
upstream `spm_to_fb` tool (`scripts/model-packs/build-spm-to-fb.sh`) and, for
`check`, the plugin's `embed` and `tokens` examples. A speech pack needs no
converter, and its `check` runs the plugin's `transcribe` example and, for a
Whisper model, its `hint_tokens` example.
"""

from __future__ import annotations

import argparse
import base64
import dataclasses
import email.message
import hashlib
import http.client
import json
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import wave
from pathlib import Path
from typing import Any, BinaryIO, Callable, Sequence

#: The pins: upstream sources and the digests a build must produce.
MODELS_FILE = Path(__file__).resolve().parent / "model-packs" / "models.json"
#: Texts the checks embed, in every language the packs are offered for.
CHECK_TEXTS_FILE = Path(__file__).resolve().parent / "model-packs" / "check-texts.json"

#: Layout version written to `model.json` (`PACK_FORMAT` in bookclerk-model-pack).
PACK_FORMAT = 2
#: First bytes of a row pack (`ROWS_MAGIC` in bookclerk-model-pack).
ROWS_MAGIC = b"BCROWS2\0"
#: Most bytes one block of rows has, unless one row is longer (`BLOCK_BYTES`
#: in bookclerk-model-pack).
BLOCK_BYTES = 4096
#: Names of the files in a model directory.
MANIFEST_NAME = "model.json"
#: `format` of a speech pack's `model.json` (`SPEECH_FORMAT`).
SPEECH_FORMAT = 1
#: File names of a speech pack's graphs.
ENCODER_NAME = "encoder.onnx"
DECODER_NAME = "decoder.onnx"
#: Samples per second of the audio a speech model hears.
SPEECH_RATE = 16000
#: File names of a Whisper pack's later-step decoder and token table.
DECODER_WITH_PAST_NAME = "decoder-with-past.onnx"
TOKENS_NAME = "tokens.bin"
#: First bytes of a token table (`TOKENS_MAGIC` in bookclerk-model-pack).
TOKENS_MAGIC = b"BCTOKS1\0"
#: Most bytes of one token's text (`MAX_TOKEN_BYTES` in bookclerk-model-pack).
MAX_TOKEN_BYTES = 128
#: Frames of features in a Whisper model's window of 30 seconds, and the
#: frames its encoder gives for them.
WHISPER_FRAMES = 3000
WHISPER_ENCODED_FRAMES = 1500
GRAPH_NAME = "core.onnx"
TOKENIZER_NAME = "tokenizer.spm.fb"
BASE_ROWS_NAME = "base.rows"
#: Name of the OCI manifest `build` writes beside the pack's files.
OCI_MANIFEST_NAME = "oci-manifest.json"

#: OCI media types of a model pack artifact.
OCI_MANIFEST_TYPE = "application/vnd.oci.image.manifest.v1+json"
OCI_EMPTY_TYPE = "application/vnd.oci.empty.v1+json"
OCI_ARTIFACT_TYPE = "application/vnd.bookclerk.model-pack.v1"
OCI_FILE_TYPE = "application/vnd.bookclerk.model-pack.file.v1"
#: OCI media types of the artifact that holds a model's own source files.
OCI_SOURCE_ARTIFACT_TYPE = "application/vnd.bookclerk.model-source.v1"
OCI_SOURCE_FILE_TYPE = "application/vnd.bookclerk.model-source.file.v1"
#: Longest description GitHub's registry shows on a package page.
MAX_DESCRIPTION_CHARS = 512
#: The empty JSON object every artifact manifest names as its config.
OCI_EMPTY_BLOB = b"{}"

#: Largest difference allowed between a plugin vector and the one ONNX
#: Runtime gives from the same pack, in any number. The two round the same
#: 8-bit arithmetic a little differently (measured: under 7e-3 on x86-64 and
#: 1.1e-2 on ARM).
VECTOR_TOLERANCE = 2e-2
#: Least cosine similarity allowed between a plugin vector and the published
#: 32-bit model's (measured on the check texts: 0.992 or more).
LEAST_COSINE = 0.99
#: Bytes read at a time when hashing or copying a file.
CHUNK = 1 << 20

#: Seconds to wait before each new attempt at a download that failed in a
#: way that may pass (a server error, a reset connection, a time-out). Its
#: length plus one is the number of attempts.
FETCH_BACKOFF = (5.0, 20.0, 60.0)

#: HTTP statuses worth asking again for besides every 5xx server error: a
#: request time-out and rate limiting. Anything else (404, 403) is an answer
#: that a retry would not change.
RETRY_STATUSES = frozenset({408, 429})


class PackError(Exception):
    """A pin, a download or a check did not hold; the message says which."""


# ---------------------------------------------------------------------------
# Pins
# ---------------------------------------------------------------------------


@dataclasses.dataclass(frozen=True)
class FilePin:
    """Size and digest of one file.

    Attributes:
        bytes: The file's length in bytes.
        sha256: Its SHA-256, 64 lowercase hexadecimal characters.
    """

    bytes: int
    sha256: str


@dataclasses.dataclass(frozen=True)
class SourcePin:
    """Where one upstream file comes from.

    A file comes from one of two places: a Hugging Face repository at one
    commit, or an OCI registry repository as the blob with the pinned digest.

    Attributes:
        repository: Hugging Face repository, `owner/name`; empty for a
            registry blob.
        revision: Full commit of that repository, 40 hexadecimal characters;
            empty for a registry blob.
        path: The file's path in the repository, or the name a registry
            blob is given in the work directory.
        pin: The file's size and digest.
        registry: `host/path` of the OCI repository that holds the file as
            a blob; empty for a Hugging Face file.
    """

    repository: str
    revision: str
    path: str
    pin: FilePin
    registry: str = ""

    @property
    def url(self) -> str:
        """The download address of this exact revision of the file."""
        if self.registry:
            host, _, repository = self.registry.partition("/")
            return f"https://{host}/v2/{repository}/blobs/sha256:{self.pin.sha256}"
        return f"https://huggingface.co/{self.repository}/resolve/{self.revision}/{urllib.parse.quote(self.path)}"

    @property
    def page(self) -> str:
        """Where a person finds the file: what a pack says it was built from."""
        if self.registry:
            return f"{self.registry}@sha256:{self.pin.sha256}"
        return f"https://huggingface.co/{self.repository}/tree/{self.revision}"

    @property
    def local_name(self) -> str:
        """File name in the work directory: the upstream base name."""
        return self.path.rsplit("/", 1)[-1]


@dataclasses.dataclass(frozen=True)
class ModelSpec:
    """One model the packs are built for, as `models.json` describes it.

    Attributes:
        model_id: Directory and artifact name; the plugin serves it as
            `@embedder/<model_id>`.
        license: SPDX expression of the published model's license.
        summary: What the model is for, in the words its package page
            shows (see `pack_description`).
        graph: The published ONNX graph.
        tokenizer: The published `tokenizer.json`.
        dimensions: Numbers in one vector.
        max_tokens: Longest input in tokens, framing included.
        pooling: `mean` when the graph gives one vector per token, `none`
            when it gives the text's vector.
        output: Name of the graph output to read.
        query_prefix: Text put before a search query.
        document_prefix: Text put before a document.
        literal_pieces: `added` when the tokenizer's added tokens must be
            matched before tokenizing (a Metaspace tokenizer), else `none`.
        full_precision: Graph nodes left in 32-bit floats when the layers
            are rounded to 8 bits, because rounding them loses quality.
        model_json_sha256: Digest the built `model.json` must have.
        manifest_sha256: Digest the built OCI manifest must have.
    """

    model_id: str
    license: str
    summary: str
    graph: SourcePin
    tokenizer: SourcePin
    dimensions: int
    max_tokens: int
    pooling: str
    output: str
    query_prefix: str
    document_prefix: str
    literal_pieces: str
    full_precision: tuple[str, ...]
    model_json_sha256: str
    manifest_sha256: str

    @property
    def kind(self) -> str:
        """What the model does: `embedding`."""
        return "embedding"

    @property
    def upstream(self) -> SourcePin:
        """The upstream file whose repository the pack is described by."""
        return self.graph

    def sources(self) -> list[SourcePin]:
        """Every upstream file the build reads."""
        return [self.graph, self.tokenizer]

    def sources_digest(self) -> str:
        """A SHA-256 over every upstream file's address and pin.

        It changes exactly when what `fetch` downloads changes (a repository,
        revision, path, size or digest), and not when anything else in
        `models.json` does, so CI keys its cache of upstream files on it.
        """
        return _sources_digest(self.sources())


def _sources_digest(sources: Sequence[SourcePin]) -> str:
    """A SHA-256 over upstream files' addresses and pins, in order."""
    listed = [[pin.registry or pin.repository, pin.revision, pin.path, pin.pin.bytes, pin.pin.sha256] for pin in sources]
    return hashlib.sha256(json.dumps(listed, separators=(",", ":")).encode()).hexdigest()


@dataclasses.dataclass(frozen=True)
class SpeechSpec:
    """One speech model the packs are built for, as `models.json` describes it.

    The published graphs go into the pack unchanged; the build adds the
    `model.json` that tells the plugin how to drive them.

    Attributes:
        model_id: Directory and artifact name; the plugin serves it as
            `@transcriber/<model_id>`.
        license: SPDX expression of the published model's license.
        summary: What the model is for, in the words its package page
            shows (see `pack_description`).
        encoder: The published encoder graph.
        decoder: The published decoder and joint graph.
        vocabulary: The published piece list, one `piece id` per line with
            the blank piece last.
        features_graph: The published graph that turns samples into
            features. Not in the pack: `check` compares the plugin's own
            features with it.
        recordings: Short WAV recordings `check` transcribes.
        languages: Language tags the model transcribes, ascending.
        max_audio_ms: Longest audio one run takes, in milliseconds.
        word_times: Whether the model gives each word a time.
        features: The feature extractor's numbers (`FeatureSpec`).
        encoder_io: The encoder's input and output names, width and stride
            (`TdtEncoderSpec` without its file).
        decoder_io: The decoder's names, state shape, durations and symbol
            limit (`TdtDecoderSpec` without its file).
        model_json_sha256: Digest the built `model.json` must have.
        manifest_sha256: Digest the built OCI manifest must have.
    """

    model_id: str
    license: str
    summary: str
    encoder: SourcePin
    decoder: SourcePin
    vocabulary: SourcePin
    features_graph: SourcePin
    recordings: tuple[SourcePin, ...]
    languages: tuple[str, ...]
    max_audio_ms: int
    word_times: bool
    features: dict[str, int]
    encoder_io: dict[str, Any]
    decoder_io: dict[str, Any]
    model_json_sha256: str
    manifest_sha256: str

    @property
    def kind(self) -> str:
        """What the model does: `speech`."""
        return "speech"

    @property
    def upstream(self) -> SourcePin:
        """The upstream file whose repository the pack is described by."""
        return self.encoder

    def sources(self) -> list[SourcePin]:
        """Every upstream file the build and the check read."""
        return [self.encoder, self.decoder, self.vocabulary, self.features_graph, *self.recordings]

    def sources_digest(self) -> str:
        """A SHA-256 over every upstream file's address and pin (see `ModelSpec`)."""
        return _sources_digest(self.sources())


@dataclasses.dataclass(frozen=True)
class WhisperSpec:
    """One Whisper model the packs are built for, as `models.json` describes it.

    The published full-precision graphs are not the pack's: the build gives
    both decoder graphs an output with the attention word times are worked
    out from, and rounds the weights of all three to 8 bits.

    Attributes:
        model_id: Directory and artifact name; the plugin serves it as
            `@transcriber/<model_id>`.
        license: SPDX expression of the published model's license.
        summary: What the model is for, in the words its package page
            shows (see `pack_description`).
        encoder: The published encoder graph.
        encoder_data: The encoder's weights, a file the graph names.
        decoder: The published decoder graph for the first step.
        decoder_with_past: The published decoder graph for later steps.
        tokenizer: The published tokenizer (`tokenizer.json`).
        generation_config: The published decoding settings: control
            tokens, language tokens and the tokens never written.
        recordings: Short WAV recordings `check` transcribes.
        max_audio_ms: Longest audio one run takes, in milliseconds.
        word_times: Whether the pack gives each word a time.
        shape: The model's sizes: `mel_bins`, `width`, `layers`,
            `decoder_heads` and `max_tokens`.
        alignment_heads: `(layer, head)` of each decoder attention head
            whose attention follows the speech.
        hints: Hints `check` passes with every recording.
        model_json_sha256: Digest the built `model.json` must have.
        manifest_sha256: Digest the built OCI manifest must have.
    """

    model_id: str
    license: str
    summary: str
    encoder: SourcePin
    encoder_data: SourcePin
    decoder: SourcePin
    decoder_with_past: SourcePin
    tokenizer: SourcePin
    generation_config: SourcePin
    recordings: tuple[SourcePin, ...]
    max_audio_ms: int
    word_times: bool
    shape: dict[str, int]
    alignment_heads: tuple[tuple[int, int], ...]
    hints: tuple[str, ...]
    model_json_sha256: str
    manifest_sha256: str

    @property
    def kind(self) -> str:
        """What the model does: `speech`."""
        return "speech"

    @property
    def upstream(self) -> SourcePin:
        """The upstream file whose repository the pack is described by."""
        return self.encoder

    def sources(self) -> list[SourcePin]:
        """Every upstream file the build and the check read."""
        return [self.encoder, self.encoder_data, self.decoder, self.decoder_with_past, self.tokenizer, self.generation_config, *self.recordings]

    def sources_digest(self) -> str:
        """A SHA-256 over every upstream file's address and pin (see `ModelSpec`)."""
        return _sources_digest(self.sources())


#: Any model `models.json` lists.
AnySpec = ModelSpec | SpeechSpec | WhisperSpec


@dataclasses.dataclass(frozen=True)
class Pins:
    """The whole of `models.json`.

    Attributes:
        source: Repository the artifacts are built from; written into each
            OCI manifest so the registry links the package to it.
        registry: Registry path the packs are published under; a model's
            artifact is `<registry>/<model_id>`.
        models: The models, by id.
    """

    source: str
    registry: str
    models: dict[str, AnySpec]


#: An OCI repository as `host/path`, in lowercase.
_REGISTRY_REFERENCE = re.compile(r"[a-z0-9.-]+(:[0-9]+)?/[a-z0-9._/-]+")


def _is_hex(value: object, length: int) -> bool:
    """Whether `value` is `length` lowercase hexadecimal characters."""
    return isinstance(value, str) and len(value) == length and all(c in "0123456789abcdef" for c in value)


def _is_file_name(value: str) -> bool:
    """Whether `value` is a name the pack layout allows (`PackFileName`)."""
    allowed = "abcdefghijklmnopqrstuvwxyz0123456789._-"
    return 1 <= len(value) <= 64 and all(c in allowed for c in value) and value[0] not in "._-"


def _source(raw: dict[str, Any], where: str) -> SourcePin:
    """Reads one upstream file's pin.

    Args:
        raw: The JSON object.
        where: Path of the object in the file, for error messages.

    An entry with `registry` names a blob of an OCI repository and must not
    also name a Hugging Face `repository` or `revision`; any other entry is
    a Hugging Face file.

    Raises:
        PackError: A field is missing or malformed.
    """
    repository, revision, path = raw.get("repository"), raw.get("revision"), raw.get("path")
    size, digest = raw.get("bytes"), raw.get("sha256")
    registry = raw.get("registry")
    if registry is not None:
        if not isinstance(registry, str) or not _REGISTRY_REFERENCE.fullmatch(registry) or ".." in registry:
            raise PackError(f"{where}.registry must be `host/path` in lowercase")
        if repository is not None or revision is not None:
            raise PackError(f"{where} names a registry, so it has no repository or revision")
    else:
        if not isinstance(repository, str) or repository.count("/") != 1 or ".." in repository:
            raise PackError(f"{where}.repository must be `owner/name`")
        if not _is_hex(revision, 40):
            raise PackError(f"{where}.revision must be a full commit id")
    if not isinstance(path, str) or not path or path.startswith("/") or ".." in path.split("/"):
        raise PackError(f"{where}.path must be a relative path")
    if not isinstance(size, int) or isinstance(size, bool) or size <= 0:
        raise PackError(f"{where}.bytes must be a positive integer")
    if not _is_hex(digest, 64):
        raise PackError(f"{where}.sha256 must be 64 lowercase hexadecimal characters")
    assert isinstance(digest, str)
    if isinstance(registry, str):
        return SourcePin("", "", path, FilePin(size, digest), registry)
    assert isinstance(repository, str) and isinstance(revision, str)
    return SourcePin(repository, revision, path, FilePin(size, digest))


def _is_positive(value: object) -> bool:
    """Whether `value` is an integer above zero (and not a boolean)."""
    return isinstance(value, int) and not isinstance(value, bool) and value > 0


def _embedding_spec(model_id: str, entry: dict[str, Any], where: str) -> ModelSpec:
    """Reads one embedding model's entry.

    Args:
        model_id: The model's id.
        entry: Its JSON object, with `license`, `summary` and `pack` already checked.
        where: Path of the object in the file, for error messages.

    Raises:
        PackError: A field is missing or malformed.
    """
    for key in ("graph", "tokenizer"):
        if not isinstance(entry.get(key), dict):
            raise PackError(f"{where}.{key} must be an object")
    for key in ("output", "query_prefix", "document_prefix"):
        if not isinstance(entry.get(key), str):
            raise PackError(f"{where}.{key} must be a string")
    for key in ("dimensions", "max_tokens"):
        if not _is_positive(entry.get(key)):
            raise PackError(f"{where}.{key} must be a positive integer")
    if entry.get("pooling") not in ("mean", "none"):
        raise PackError(f"{where}.pooling must be `mean` or `none`")
    if entry.get("literal_pieces") not in ("added", "none"):
        raise PackError(f"{where}.literal_pieces must be `added` or `none`")
    kept = entry.get("full_precision")
    if not isinstance(kept, list) or not all(isinstance(node, str) and node for node in kept):
        raise PackError(f"{where}.full_precision must be a list of graph node names")
    return ModelSpec(
        model_id=model_id,
        license=entry["license"],
        summary=entry["summary"],
        graph=_source(entry["graph"], f"{where}.graph"),
        tokenizer=_source(entry["tokenizer"], f"{where}.tokenizer"),
        dimensions=entry["dimensions"],
        max_tokens=entry["max_tokens"],
        pooling=entry["pooling"],
        output=entry["output"],
        query_prefix=entry["query_prefix"],
        document_prefix=entry["document_prefix"],
        literal_pieces=entry["literal_pieces"],
        full_precision=tuple(kept),
        model_json_sha256=entry["pack"]["model_json_sha256"],
        manifest_sha256=entry["pack"]["manifest_sha256"],
    )


#: Integer fields of a speech model's `features` object.
FEATURE_KEYS = ("mel_bins", "fft_samples", "window_samples", "hop_samples", "preemphasis_milli")
#: Name fields, then integer fields, of `encoder_io`.
ENCODER_NAMES, ENCODER_NUMBERS = ("features_input", "length_input", "output"), ("width", "stride")
#: Name fields, name-pair fields, then integer fields, of `decoder_io`.
DECODER_NAMES = ("frame_input", "token_input", "token_length_input", "output")
DECODER_PAIRS = ("state_inputs", "state_outputs")
DECODER_NUMBERS = ("state_layers", "state_width", "max_symbols_per_frame")
#: Fields of the encoder and the decoder in the order `model.json` lists them.
ENCODER_ORDER = ("features_input", "length_input", "output", "width", "stride")
DECODER_ORDER = (
    "frame_input",
    "token_input",
    "token_length_input",
    "state_inputs",
    "output",
    "state_outputs",
    "state_layers",
    "state_width",
    "durations",
    "max_symbols_per_frame",
)


def _shape(raw: object, where: str, names: Sequence[str], pairs: Sequence[str], numbers: Sequence[str], lists: Sequence[str]) -> dict[str, Any]:
    """Reads an object with exactly the listed fields.

    Args:
        raw: The JSON value.
        where: Path of the value in the file, for error messages.
        names: Fields that are non-empty strings.
        pairs: Fields that are two non-empty strings.
        numbers: Fields that are positive integers.
        lists: Fields that are non-empty lists of integers from zero up.

    Returns:
        The object.

    Raises:
        PackError: It is not an object, or a field is missing, extra or
            malformed.
    """
    if not isinstance(raw, dict) or sorted(raw) != sorted([*names, *pairs, *numbers, *lists]):
        raise PackError(f"{where} must be an object with exactly {sorted([*names, *pairs, *numbers, *lists])}")
    for key in names:
        if not isinstance(raw[key], str) or not raw[key]:
            raise PackError(f"{where}.{key} must be a name")
    for key in pairs:
        pair = raw[key]
        if not isinstance(pair, list) or len(pair) != 2 or not all(isinstance(name, str) and name for name in pair):
            raise PackError(f"{where}.{key} must be two names")
    for key in numbers:
        if not _is_positive(raw[key]):
            raise PackError(f"{where}.{key} must be a positive integer")
    for key in lists:
        items = raw[key]
        if not isinstance(items, list) or not items or not all(isinstance(item, int) and not isinstance(item, bool) and item >= 0 for item in items):
            raise PackError(f"{where}.{key} must be a list of integers from zero up")
    return dict(raw)


def _speech_spec(model_id: str, entry: dict[str, Any], where: str) -> SpeechSpec:
    """Reads one speech model's entry.

    The numbers are checked for shape here; the plugin's reader
    (`SpeechManifest`) holds them to their limits when `check` loads the
    pack.

    Args:
        model_id: The model's id.
        entry: Its JSON object, with `license`, `summary` and `pack` already checked.
        where: Path of the object in the file, for error messages.

    Raises:
        PackError: A field is missing or malformed.
    """
    for key in ("encoder", "decoder", "vocabulary", "features_graph"):
        if not isinstance(entry.get(key), dict):
            raise PackError(f"{where}.{key} must be an object")
    languages = entry.get("languages")
    if not isinstance(languages, list) or not languages or not all(isinstance(tag, str) and tag for tag in languages):
        raise PackError(f"{where}.languages must be a list of language tags")
    if languages != sorted(set(languages)):
        raise PackError(f"{where}.languages must be ascending without repeats")
    if not _is_positive(entry.get("max_audio_ms")):
        raise PackError(f"{where}.max_audio_ms must be a positive integer")
    if not isinstance(entry.get("word_times"), bool):
        raise PackError(f"{where}.word_times must be true or false")
    return SpeechSpec(
        model_id=model_id,
        license=entry["license"],
        summary=entry["summary"],
        encoder=_source(entry["encoder"], f"{where}.encoder"),
        decoder=_source(entry["decoder"], f"{where}.decoder"),
        vocabulary=_source(entry["vocabulary"], f"{where}.vocabulary"),
        features_graph=_source(entry["features_graph"], f"{where}.features_graph"),
        recordings=_recordings(entry, where),
        languages=tuple(languages),
        max_audio_ms=entry["max_audio_ms"],
        word_times=entry["word_times"],
        features=_shape(entry.get("features"), f"{where}.features", (), (), FEATURE_KEYS, ()),
        encoder_io=_shape(entry.get("encoder_io"), f"{where}.encoder_io", ENCODER_NAMES, (), ENCODER_NUMBERS, ()),
        decoder_io=_shape(entry.get("decoder_io"), f"{where}.decoder_io", DECODER_NAMES, DECODER_PAIRS, DECODER_NUMBERS, ("durations",)),
        model_json_sha256=entry["pack"]["model_json_sha256"],
        manifest_sha256=entry["pack"]["manifest_sha256"],
    )


#: Integer fields of a Whisper model's `shape` object.
WHISPER_SHAPE_KEYS = ("mel_bins", "width", "layers", "decoder_heads", "max_tokens")


def _recordings(entry: dict[str, Any], where: str) -> tuple[SourcePin, ...]:
    """Reads the recordings a speech model's check transcribes.

    Args:
        entry: The model's JSON object.
        where: Path of the object in the file, for error messages.

    Raises:
        PackError: The list is missing, empty or holds something else.
    """
    recordings = entry.get("recordings")
    if not isinstance(recordings, list) or not recordings or not all(isinstance(item, dict) for item in recordings):
        raise PackError(f"{where}.recordings must be a list of upstream files")
    return tuple(_source(item, f"{where}.recordings[{index}]") for index, item in enumerate(recordings))


def _whisper_spec(model_id: str, entry: dict[str, Any], where: str) -> WhisperSpec:
    """Reads one Whisper model's entry.

    Args:
        model_id: The model's id.
        entry: Its JSON object, with `license`, `summary` and `pack` already checked.
        where: Path of the object in the file, for error messages.

    Raises:
        PackError: A field is missing or malformed.
    """
    files = ("encoder", "encoder_data", "decoder", "decoder_with_past", "tokenizer", "generation_config")
    for key in files:
        if not isinstance(entry.get(key), dict):
            raise PackError(f"{where}.{key} must be an object")
    if not _is_positive(entry.get("max_audio_ms")):
        raise PackError(f"{where}.max_audio_ms must be a positive integer")
    if not isinstance(entry.get("word_times"), bool):
        raise PackError(f"{where}.word_times must be true or false")
    heads = entry.get("alignment_heads")
    is_head = lambda head: isinstance(head, list) and len(head) == 2 and all(isinstance(part, int) and not isinstance(part, bool) and part >= 0 for part in head)
    if not isinstance(heads, list) or not heads or not all(is_head(head) for head in heads) or heads != sorted(heads) or len({tuple(head) for head in heads}) != len(heads):
        raise PackError(f"{where}.alignment_heads must be ascending [layer, head] pairs without repeats")
    hints = entry.get("hints")
    if not isinstance(hints, list) or not all(isinstance(hint, str) and hint for hint in hints):
        raise PackError(f"{where}.hints must be a list of texts")
    pins = {key: _source(entry[key], f"{where}.{key}") for key in files}
    # The graph names its weights file; both must keep their names side by side.
    if pins["encoder_data"].local_name != pins["encoder"].local_name + "_data":
        raise PackError(f"{where}.encoder_data must be the encoder's `_data` file")
    return WhisperSpec(
        model_id=model_id,
        license=entry["license"],
        summary=entry["summary"],
        recordings=_recordings(entry, where),
        max_audio_ms=entry["max_audio_ms"],
        word_times=entry["word_times"],
        shape=_shape(entry.get("shape"), f"{where}.shape", (), (), WHISPER_SHAPE_KEYS, ()),
        alignment_heads=tuple((head[0], head[1]) for head in heads),
        hints=tuple(hints),
        model_json_sha256=entry["pack"]["model_json_sha256"],
        manifest_sha256=entry["pack"]["manifest_sha256"],
        **pins,
    )


def parse_pins(text: str) -> Pins:
    """Parses and validates `models.json`.

    Args:
        text: The file's contents.

    Returns:
        The pins.

    Raises:
        PackError: The document is not the shape this script reads.
    """
    try:
        raw = json.loads(text)
    except json.JSONDecodeError as error:
        raise PackError(f"models.json is not JSON: {error}") from error
    if not isinstance(raw, dict) or not isinstance(raw.get("models"), dict):
        raise PackError("models.json must be an object with `models`")
    source, registry = raw.get("source"), raw.get("registry")
    if not isinstance(source, str) or not source.startswith("https://"):
        raise PackError("`source` must be an https address")
    if not isinstance(registry, str) or "/" not in registry or "://" in registry:
        raise PackError("`registry` must be `host/path`")
    models: dict[str, AnySpec] = {}
    for model_id, entry in raw["models"].items():
        where = f"models.{model_id}"
        if not _is_file_name(model_id):
            raise PackError(f"{where}: a model id is lowercase letters, digits, `.`, `_` and `-`")
        if not isinstance(entry, dict):
            raise PackError(f"{where} must be an object")
        if not isinstance(entry.get("license"), str):
            raise PackError(f"{where}.license must be a string")
        summary = entry.get("summary")
        if not isinstance(summary, str) or not summary.strip() or not summary.isprintable():
            raise PackError(f"{where}.summary must be one line of text")
        pack = entry.get("pack")
        if not isinstance(pack, dict):
            raise PackError(f"{where}.pack must be an object")
        for key in ("model_json_sha256", "manifest_sha256"):
            if not _is_hex(pack.get(key), 64):
                raise PackError(f"{where}.pack.{key} must be 64 lowercase hexadecimal characters")
        kind = entry.get("kind", "embedding")
        if kind == "embedding":
            models[model_id] = _embedding_spec(model_id, entry, where)
        elif kind == "speech" and entry.get("architecture", "tdt") == "whisper":
            models[model_id] = _whisper_spec(model_id, entry, where)
        elif kind == "speech" and entry.get("architecture", "tdt") == "tdt":
            models[model_id] = _speech_spec(model_id, entry, where)
        elif kind == "speech":
            raise PackError(f"{where}.architecture must be `tdt` or `whisper`")
        else:
            raise PackError(f"{where}.kind must be `embedding` or `speech`")
        if len(pack_description(models[model_id])) > MAX_DESCRIPTION_CHARS:
            raise PackError(f"{where}.summary is too long for the package's description")
        names = [pin.local_name for pin in models[model_id].sources()]
        if len(set(names)) != len(names):
            raise PackError(f"{where}: two upstream files share a base name")
    if not models:
        raise PackError("models.json lists no model")
    return Pins(source=source, registry=registry, models=models)


def rewrite_pack_pins(text: str, model_id: str, model_json_sha256: str, manifest_sha256: str) -> str:
    """Returns `models.json` with one model's built digests replaced.

    Args:
        text: The file's current contents.
        model_id: The model whose `pack` object changes.
        model_json_sha256: The new `model.json` digest.
        manifest_sha256: The new OCI manifest digest.

    Returns:
        The new contents; everything but the two digests is left as it is,
        so a file Prettier has formatted stays formatted.

    Raises:
        PackError: The file does not list the model, or the model's `pack`
            object does not hold both digests.
    """
    raw = json.loads(text)
    if model_id not in raw.get("models", {}):
        raise PackError(f"models.json does not list `{model_id}`")
    # The model's entry starts at its key; no entry has a `pack` key but its
    # own, and that object holds no other object.
    entry = re.search(rf'"{re.escape(model_id)}"\s*:\s*\{{', text[text.index('"models"') :])
    pack = entry and re.compile(r'"pack"\s*:\s*\{[^{}]*\}').search(text, text.index('"models"') + entry.end())
    if not pack:
        raise PackError(f"models.json has no `pack` object for `{model_id}`")
    rewritten = pack.group()
    for key, digest in (("model_json_sha256", model_json_sha256), ("manifest_sha256", manifest_sha256)):
        rewritten, count = re.subn(rf'("{key}"\s*:\s*")[^"]*(")', rf"\g<1>{digest}\g<2>", rewritten)
        if count != 1:
            raise PackError(f"models.json has no `pack.{key}` for `{model_id}`")
    return text[: pack.start()] + rewritten + text[pack.end() :]


# ---------------------------------------------------------------------------
# Files and digests
# ---------------------------------------------------------------------------


def sha256_file(path: Path) -> FilePin:
    """Measures a file.

    Args:
        path: The file to read.

    Returns:
        Its length and SHA-256.
    """
    digest, size = hashlib.sha256(), 0
    with path.open("rb") as handle:
        while chunk := handle.read(CHUNK):
            digest.update(chunk)
            size += len(chunk)
    return FilePin(size, digest.hexdigest())


def sha256_bytes(data: bytes) -> FilePin:
    """Measures bytes in memory."""
    return FilePin(len(data), hashlib.sha256(data).hexdigest())


def is_transient(error: BaseException) -> bool:
    """Tells whether a failed download may succeed if it is tried again.

    Args:
        error: What the download raised.

    Returns:
        True for HTTP 408, 429 and any 5xx status, a connection that failed or broke
        off (a body cut short included), and a time-out; False for every other HTTP status and for
        anything that is not a transport error (a digest mismatch included).
    """
    if isinstance(error, urllib.error.HTTPError):
        return error.code in RETRY_STATUSES or 500 <= error.code <= 599
    return isinstance(error, (urllib.error.URLError, TimeoutError, ConnectionError, http.client.HTTPException))


def _download(pin: SourcePin, target: Path, open_url: Callable[[str], BinaryIO]) -> None:
    """Makes one attempt at downloading a pinned file into place.

    The file is written under a temporary name of this call's own and
    renamed only once its size and digest match the pin, so a partial or
    altered download is never left where the build would read it, and two
    attempts cannot write through each other.

    Args:
        pin: The file and what it must hash to.
        target: Where the file goes once it matches.
        open_url: Opens an address for reading.

    Raises:
        PackError: The download does not match the pin.
    """
    digest, size = hashlib.sha256(), 0
    descriptor, name = tempfile.mkstemp(prefix=target.name + ".", suffix=".part", dir=target.parent)
    partial = Path(name)
    try:
        with open_url(pin.url) as response, os.fdopen(descriptor, "wb") as handle:
            while chunk := response.read(CHUNK):
                size += len(chunk)
                if size > pin.pin.bytes:
                    break
                digest.update(chunk)
                handle.write(chunk)
            # A reply that ends before its declared length is a broken
            # connection, not a different file: `http.client` returns the
            # short body without raising, and leaves the bytes it still
            # expected in `length`.
            missing = getattr(response, "length", None)
            if isinstance(missing, int) and missing > 0 and size <= pin.pin.bytes:
                raise http.client.IncompleteRead(b"", missing)
        if FilePin(size, digest.hexdigest()) != pin.pin:
            raise PackError(f"{pin.url} does not match its pin")
        partial.replace(target)
    finally:
        partial.unlink(missing_ok=True)


def fetch(
    pin: SourcePin,
    directory: Path,
    opener: Callable[[str], BinaryIO] | None = None,
    backoff: Sequence[float] = FETCH_BACKOFF,
    sleep: Callable[[float], None] = time.sleep,
) -> Path:
    """Downloads one pinned upstream file, or keeps the copy already there.

    A copy already in the work directory (from an earlier fetch, or restored
    from a CI cache) is kept only when its size and digest match the pin;
    otherwise the file is downloaded again. A download that fails in a way
    that may pass (see `is_transient`) is tried again after each wait in
    `backoff`. A download that arrives but does not match the pin is never
    retried: the upstream file is not the reviewed one.

    Args:
        pin: The file and what it must hash to.
        directory: The work directory.
        opener: Opens an address for reading; `urllib` when omitted.
        backoff: Seconds to wait before each further attempt.
        sleep: Waits that many seconds; `time.sleep` when omitted.

    Returns:
        The file's path in the work directory.

    Raises:
        PackError: The download does not match the pin.
        OSError: Every attempt failed, or one failed in a way a retry would
            not change; that failure is raised.
        http.client.HTTPException: The same, for a reply cut short.
    """
    target = directory / pin.local_name
    if target.is_file() and sha256_file(target) == pin.pin:
        return target
    directory.mkdir(parents=True, exist_ok=True)
    if opener is not None:
        open_url = opener
    elif pin.registry:
        open_url = lambda _url: open_registry_blob(pin)  # noqa: E731
    else:
        open_url = lambda url: urllib.request.urlopen(url, timeout=120)  # noqa: E731, S310 - https only, pinned digest
    waits = list(backoff)
    while True:
        try:
            _download(pin, target, open_url)
            return target
        except (OSError, http.client.HTTPException) as error:
            if not waits or not is_transient(error):
                raise
            wait = waits.pop(0)
            print(f"{pin.url}: {error}; trying again in {wait:g} s", file=sys.stderr)
            sleep(wait)


# ---------------------------------------------------------------------------
# Pack layout (the writer's side of bookclerk-model-pack)
# ---------------------------------------------------------------------------


def rows_per_block(row_bytes: int) -> int:
    """Rows in every block of a row pack but the last."""
    return max(1, BLOCK_BYTES // row_bytes)


def encode_rows(ids: Sequence[int], rows: bytes, row_bytes: int) -> tuple[bytes, bytes]:
    """Encodes one row pack.

    Args:
        ids: Token ids, strictly ascending.
        rows: The rows in the order of `ids`, `row_bytes` each.
        row_bytes: Length of one row.

    Returns:
        The file's head and its rows; the file is one after the other. The
        head is the magic, the count, the row length, the ids and the SHA-256
        of each block of rows (little-endian).

    Raises:
        PackError: The ids are not ascending or the lengths disagree.
    """
    if any(b <= a for a, b in zip(ids, ids[1:])) or (ids and ids[0] < 0):
        raise PackError("row pack ids must be strictly ascending")
    if row_bytes <= 0 or len(rows) != row_bytes * len(ids):
        raise PackError("row pack rows do not match the id count")
    header = ROWS_MAGIC + struct.pack("<II", len(ids), row_bytes)
    block = rows_per_block(row_bytes) * row_bytes
    digests = b"".join(hashlib.sha256(rows[at : at + block]).digest() for at in range(0, len(rows), block))
    return header + struct.pack(f"<{len(ids)}I", *ids) + digests, rows


def file_entry(name: str, pin: FilePin) -> dict[str, Any]:
    """One file of the pack as `model.json` lists it (`PackFile`)."""
    if not _is_file_name(name):
        raise PackError(f"`{name}` is not a pack file name")
    return {"file": name, "bytes": pin.bytes, "sha256": pin.sha256}


@dataclasses.dataclass(frozen=True)
class TableInfo:
    """One vocabulary table the cut graph takes as an input.

    Attributes:
        name: The graph input's name.
        element: `i8`, `u8` or `f32`.
        width: Elements in one token's row of this table.
    """

    name: str
    element: str
    width: int


@dataclasses.dataclass(frozen=True)
class Framing:
    """What the tokenizer puts around and matches inside a text.

    Attributes:
        literal_pieces: Pieces matched before tokenizing.
        prefix_pieces: Pieces put before every text (`<bos>`).
        suffix_pieces: Pieces put after every text (`<eos>`).
    """

    literal_pieces: tuple[str, ...]
    prefix_pieces: tuple[str, ...]
    suffix_pieces: tuple[str, ...]


def pack_manifest(
    spec: ModelSpec,
    files: dict[str, FilePin],
    rows_head_sha256: str,
    tables: Sequence[TableInfo],
    framing: Framing,
) -> bytes:
    """Writes `model.json` (`PackManifest` in bookclerk-model-pack).

    Args:
        spec: The model.
        files: Size and digest of the graph, tokenizer and base rows, by
            file name.
        rows_head_sha256: SHA-256 of the base rows' head.
        tables: The tables, in the order a row concatenates them.
        framing: The tokenizer's framing.

    Returns:
        The document's bytes; the same inputs always give the same bytes.
    """
    document = {
        "format": PACK_FORMAT,
        "model_id": spec.model_id,
        "dimensions": spec.dimensions,
        "max_tokens": spec.max_tokens,
        "graph": {
            "model": file_entry(GRAPH_NAME, files[GRAPH_NAME]),
            "ids_input": "input_ids",
            "mask_input": "attention_mask",
            "output": spec.output,
            "pooling": spec.pooling,
        },
        "tokenizer": {
            "model": file_entry(TOKENIZER_NAME, files[TOKENIZER_NAME]),
            "literal_pieces": list(framing.literal_pieces),
            "prefix_pieces": list(framing.prefix_pieces),
            "suffix_pieces": list(framing.suffix_pieces),
            "document_prefix": spec.document_prefix,
            "query_prefix": spec.query_prefix,
        },
        "tables": [{"input": t.name, "element": t.element, "width": t.width} for t in tables],
        "base_rows": {"pack": file_entry(BASE_ROWS_NAME, files[BASE_ROWS_NAME]), "head_sha256": rows_head_sha256},
        "languages": {},
    }
    return (json.dumps(document, indent=2, ensure_ascii=False) + "\n").encode()


def oci_descriptor(media_type: str, pin: FilePin, title: str | None = None) -> dict[str, Any]:
    """One blob as an OCI manifest names it."""
    descriptor: dict[str, Any] = {"mediaType": media_type, "digest": f"sha256:{pin.sha256}", "size": pin.bytes}
    if title is not None:
        descriptor["annotations"] = {"org.opencontainers.image.title": title}
    return descriptor


def pack_description(spec: AnySpec) -> str:
    """The text a pack's package page shows: its summary, then its source.

    The page has no README of its own (GitHub shows the repository's), so
    this one line says what the package is.
    """
    return f"{spec.summary} Built from {spec.upstream.page}"


def oci_manifest(spec: AnySpec, source: str, files: Sequence[tuple[str, FilePin]]) -> bytes:
    """Writes the OCI manifest of a pack.

    The artifact has one layer per file, named by an
    `org.opencontainers.image.title` annotation, `model.json` first. It
    carries no time stamp, so the same pack always has the same digest.

    Args:
        spec: The model.
        source: Repository the pack is built from.
        files: Name, size and digest of each file, in layer order.

    Returns:
        The manifest's bytes.
    """
    document = {
        "schemaVersion": 2,
        "mediaType": OCI_MANIFEST_TYPE,
        "artifactType": OCI_ARTIFACT_TYPE,
        "config": oci_descriptor(OCI_EMPTY_TYPE, sha256_bytes(OCI_EMPTY_BLOB)),
        "layers": [oci_descriptor(OCI_FILE_TYPE, pin, name) for name, pin in files],
        "annotations": {
            "org.opencontainers.image.title": spec.model_id,
            "org.opencontainers.image.source": source,
            "org.opencontainers.image.licenses": spec.license,
            "org.opencontainers.image.description": pack_description(spec),
        },
    }
    return json.dumps(document, separators=(",", ":"), ensure_ascii=False).encode()


# ---------------------------------------------------------------------------
# Tokenizer: tokenizer.json to a SentencePiece model
# ---------------------------------------------------------------------------

#: SentencePiece piece types (`ModelProto.SentencePiece.Type`).
PIECE_NORMAL, PIECE_UNKNOWN, PIECE_CONTROL, PIECE_USER_DEFINED, PIECE_BYTE = 1, 2, 3, 4, 6


@dataclasses.dataclass(frozen=True)
class TokenizerPlan:
    """A `tokenizer.json` BPE vocabulary as SentencePiece describes it.

    Attributes:
        pieces: `(piece, type, score)` for every id in order.
        add_dummy_prefix: Whether a space is put before the text.
        split_by_whitespace: Whether a piece may not cross a space.
        byte_fallback: Whether unknown characters become byte pieces.
        unk_id: Id of the unknown piece.
        bos_id: Id of `<bos>`, or -1.
        eos_id: Id of `<eos>`, or -1.
        pad_id: Id of `<pad>`, or -1.
        framing: The framing the pack's `model.json` records.
    """

    pieces: tuple[tuple[str, int, float], ...]
    add_dummy_prefix: bool
    split_by_whitespace: bool
    byte_fallback: bool
    unk_id: int
    bos_id: int
    eos_id: int
    pad_id: int
    framing: Framing


def _is_byte_piece(piece: str) -> bool:
    """Whether `piece` is spelled `<0xNN>`."""
    return len(piece) == 6 and piece.startswith("<0x") and piece.endswith(">")


def _template_pieces(tokenizer: dict[str, Any]) -> tuple[tuple[str, ...], tuple[str, ...]]:
    """Reads the special tokens a tokenizer's template puts around one text.

    Args:
        tokenizer: The parsed `tokenizer.json`.

    Returns:
        The pieces before and after the text.

    Raises:
        PackError: The post-processor is not a single-sequence template.
    """
    processor = tokenizer.get("post_processor") or {}
    if processor.get("type") != "TemplateProcessing" or not isinstance(processor.get("single"), list):
        raise PackError("tokenizer.json: only a TemplateProcessing post-processor is supported")
    before: list[str] = []
    after: list[str] = []
    seen_text = False
    for item in processor["single"]:
        if "Sequence" in item:
            seen_text = True
        elif "SpecialToken" in item:
            (after if seen_text else before).append(item["SpecialToken"]["id"])
        else:
            raise PackError("tokenizer.json: unknown template item")
    if not seen_text:
        raise PackError("tokenizer.json: the template has no text")
    return tuple(before), tuple(after)


def tokenizer_plan(tokenizer: dict[str, Any], literal_pieces: str) -> TokenizerPlan:
    """Describes a byte-fallback BPE `tokenizer.json` as a SentencePiece model.

    A piece's score is minus the rank of the first merge that makes it, so
    SentencePiece applies merges in the published order. The published
    tokenizer matches its added tokens before anything else. With
    `literal_pieces` `added` the plugin does that itself (a Metaspace
    tokenizer also puts a space after each match, which SentencePiece
    cannot express), so they become control pieces; with `none` they become
    user-defined pieces, which SentencePiece matches first. Special tokens
    (`<bos>`, `<eos>`, `<pad>`) are always control pieces, so text cannot
    spell them.

    Args:
        tokenizer: The parsed `tokenizer.json`.
        literal_pieces: `added` or `none` (`ModelSpec.literal_pieces`).

    Returns:
        The plan.

    Raises:
        PackError: The tokenizer is not one this conversion understands.
    """
    model = tokenizer.get("model") or {}
    if model.get("type") != "BPE" or not isinstance(model.get("vocab"), dict):
        raise PackError("tokenizer.json: only a BPE model is supported")
    vocab: dict[str, int] = model["vocab"]
    by_id = sorted(vocab.items(), key=lambda item: item[1])
    if [index for _, index in by_id] != list(range(len(by_id))):
        raise PackError("tokenizer.json: vocabulary ids are not 0..n-1")
    rank: dict[str, int] = {}
    for position, merge in enumerate(model.get("merges") or []):
        left, right = merge.split(" ", 1) if isinstance(merge, str) else merge
        rank.setdefault(left + right, position)
    added = {entry["id"]: entry for entry in tokenizer.get("added_tokens") or []}
    unknown = model.get("unk_token") or "<unk>"
    if unknown not in vocab:
        raise PackError("tokenizer.json: the unknown token is not in the vocabulary")
    pieces: list[tuple[str, int, float]] = []
    for piece, index in by_id:
        if piece == "\t" and "<0x09>" not in vocab:
            # The Gemma 2 vocabulary lists the tab byte as a plain piece.
            pieces.append(("<0x09>", PIECE_BYTE, 0.0))
        elif piece == unknown:
            pieces.append((piece, PIECE_UNKNOWN, 0.0))
        elif index in added:
            literal = literal_pieces == "none" and not added[index].get("special")
            pieces.append((piece, PIECE_USER_DEFINED if literal else PIECE_CONTROL, 0.0))
        elif _is_byte_piece(piece):
            pieces.append((piece, PIECE_BYTE, 0.0))
        else:
            pieces.append((piece, PIECE_NORMAL, -float(rank[piece]) if piece in rank else 0.0))
    pre = tokenizer.get("pre_tokenizer") or {}
    metaspace = pre.get("type") == "Metaspace"
    before, after = _template_pieces(tokenizer)
    literals: tuple[str, ...] = ()
    if literal_pieces == "added":
        literals = tuple(
            entry["content"]
            for entry in tokenizer.get("added_tokens") or []
            if not entry.get("special") and not entry["content"].startswith("<unused")
        )
    return TokenizerPlan(
        pieces=tuple(pieces),
        add_dummy_prefix=metaspace and pre.get("prepend_scheme") in ("always", "first"),
        split_by_whitespace=metaspace and bool(pre.get("split", True)),
        byte_fallback=bool(model.get("byte_fallback")),
        unk_id=vocab[unknown],
        bos_id=vocab.get("<bos>", -1),
        eos_id=vocab.get("<eos>", -1),
        pad_id=vocab.get("<pad>", -1),
        framing=Framing(literals, before, after),
    )


def write_sentencepiece_model(plan: TokenizerPlan, path: Path) -> None:
    """Writes the plan as a SentencePiece `.model` file.

    Args:
        plan: The vocabulary and its options.
        path: Where to write the model.
    """
    from sentencepiece import sentencepiece_model_pb2 as pb  # type: ignore[import-untyped]

    proto = pb.ModelProto()
    for piece, kind, score in plan.pieces:
        entry = proto.pieces.add()
        entry.piece, entry.type, entry.score = piece, kind, score
    normalizer = proto.normalizer_spec
    normalizer.name = "identity"
    normalizer.add_dummy_prefix = plan.add_dummy_prefix
    normalizer.remove_extra_whitespaces = False
    normalizer.escape_whitespaces = True
    trainer = proto.trainer_spec
    trainer.model_type = 2  # BPE
    trainer.vocab_size = len(plan.pieces)
    trainer.byte_fallback = plan.byte_fallback
    trainer.split_by_whitespace = plan.split_by_whitespace
    trainer.unk_id, trainer.bos_id, trainer.eos_id, trainer.pad_id = plan.unk_id, plan.bos_id, plan.eos_id, plan.pad_id
    path.write_bytes(proto.SerializeToString(deterministic=True))


# ---------------------------------------------------------------------------
# Graph: vocabulary tables become graph inputs
# ---------------------------------------------------------------------------

#: `model.json` element names by NumPy type name.
ELEMENTS = {"int8": "i8", "uint8": "u8", "float32": "f32"}


def cut_graph(source: Path, target: Path) -> tuple[list[TableInfo], bytes, int]:
    """Turns every vocabulary table a graph reads by token id into an input.

    A table is an initializer with one row per vocabulary entry that a node
    reading `input_ids` also reads. It is removed from the graph and declared
    as a graph input with no shape, so the caller passes one row per token
    and numbers `input_ids` from 0.

    Args:
        source: The published ONNX graph.
        target: Where to write the cut graph, as one file.

    Returns:
        The tables in row order, every token's row concatenated in id order,
        and the vocabulary size.

    Raises:
        PackError: The graph has no such table, or one of a type the pack
            layout has no name for.
    """
    import numpy as np
    import onnx
    from onnx import helper, numpy_helper

    model = onnx.load(str(source))
    graph = model.graph
    initializers = {tensor.name: tensor for tensor in graph.initializer}
    vocabulary = max((tensor.dims[0] for tensor in graph.initializer if tensor.dims), default=0)
    found: list[tuple[TableInfo, Any]] = []
    for node in graph.node:
        if "input_ids" not in node.input or node.op_type == "Shape":
            continue
        for name in node.input:
            tensor = initializers.get(name)
            if tensor is None or not tensor.dims or tensor.dims[0] != vocabulary:
                continue
            if any(table.name == name for table, _ in found):
                continue
            array = numpy_helper.to_array(tensor)
            element = ELEMENTS.get(str(array.dtype))
            if element is None:
                raise PackError(f"table `{name}` has unsupported type {array.dtype}")
            rows = np.ascontiguousarray(array.reshape(vocabulary, -1))
            if rows.dtype.byteorder == ">":
                rows = rows.astype(rows.dtype.newbyteorder("<"))
            found.append((TableInfo(name, element, int(rows.shape[1])), rows))
            graph.initializer.remove(tensor)
            value = helper.make_tensor_value_info(name, tensor.data_type, None)
            value.type.tensor_type.ClearField("shape")
            graph.input.append(value)
    if not found:
        raise PackError("the graph reads no vocabulary table by `input_ids`")
    target.write_bytes(model.SerializeToString(deterministic=True))
    parts = [rows.view(np.uint8).reshape(vocabulary, -1) for _, rows in found]
    return [table for table, _ in found], np.concatenate(parts, axis=1).tobytes(), vocabulary


def quantize_graph(cut: Path, target: Path, full_precision: Sequence[str]) -> None:
    """Rounds the weights of a graph's layers from 32 bits to 8.

    Every matrix product with a constant weight then runs in 8-bit integers,
    which takes a quarter of the memory and less time. Weights use 7 of the 8
    bits, so that processors without a dedicated instruction cannot overflow
    the 16-bit sums they use.

    Args:
        cut: The cut graph.
        target: Where to write the rounded graph.
        full_precision: Names of the nodes to leave as they are.

    Raises:
        PackError: A name in `full_precision` is not a node of the graph.
    """
    import onnx
    from onnxruntime.quantization import QuantType, quantize_dynamic

    names = {node.name for node in onnx.load(str(cut)).graph.node}
    for name in full_precision:
        if name not in names:
            raise PackError(f"the graph has no node `{name}` to leave in full precision")
    quantize_dynamic(
        str(cut),
        str(target),
        op_types_to_quantize=["MatMul"],
        weight_type=QuantType.QInt8,
        per_channel=True,
        reduce_range=True,
        nodes_to_exclude=list(full_precision),
        extra_options={"MatMulConstBOnly": True},
    )
    target.write_bytes(onnx.load(str(target)).SerializeToString(deterministic=True))


# ---------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------


@dataclasses.dataclass(frozen=True)
class Built:
    """What a build produced.

    Attributes:
        directory: The model directory.
        model_json: Size and digest of `model.json`.
        manifest: Size and digest of the OCI manifest.
        files: Name, size and digest of every file, in layer order.
        manifest_bytes: The OCI manifest itself, the bytes `manifest`
            measures, so what is pushed is what was measured.
    """

    directory: Path
    model_json: FilePin
    manifest: FilePin
    files: tuple[tuple[str, FilePin], ...]
    manifest_bytes: bytes


def verify_sources(spec: AnySpec, work: Path) -> None:
    """Checks every fetched upstream file against its pin, before any is parsed.

    Args:
        spec: The model.
        work: Directory holding the fetched files.

    Raises:
        PackError: A file is missing or is not the pinned one.
    """
    for pin in spec.sources():
        path = work / pin.local_name
        if not path.is_file() or sha256_file(path) != pin.pin:
            raise PackError(f"{path} is missing or does not match its pin; run `fetch` first")


def build(spec: ModelSpec, source: str, work: Path, out: Path, spm_to_fb: Path) -> Built:
    """Builds one model's pack from the fetched upstream files.

    Args:
        spec: The model.
        source: Repository written into the OCI manifest.
        work: Directory holding the fetched files.
        out: Directory to write `<model_id>/` and its manifest under.
        spm_to_fb: The upstream SentencePiece Lite converter.

    Returns:
        The digests of what was written.

    Raises:
        PackError: An upstream file is missing or the graph or tokenizer is
            not one the build understands.
    """
    verify_sources(spec, work)
    directory = out / spec.model_id
    directory.mkdir(parents=True, exist_ok=True)

    cut = work / f"{spec.model_id}.cut.onnx"
    tables, rows, vocabulary = cut_graph(work / spec.graph.local_name, cut)
    quantize_graph(cut, directory / GRAPH_NAME, spec.full_precision)
    head, rows = encode_rows(range(vocabulary), rows, len(rows) // vocabulary)
    with (directory / BASE_ROWS_NAME).open("wb") as base_rows:
        base_rows.write(head)
        base_rows.write(rows)

    plan = tokenizer_plan(json.loads((work / spec.tokenizer.local_name).read_text(encoding="utf-8")), spec.literal_pieces)
    if len(plan.pieces) != vocabulary:
        raise PackError(f"the tokenizer has {len(plan.pieces)} pieces, the graph's tables {vocabulary} rows")
    sentencepiece_model = work / f"{spec.model_id}.spm.model"
    write_sentencepiece_model(plan, sentencepiece_model)
    subprocess.run(
        [str(spm_to_fb), f"--model={sentencepiece_model}", f"--output={directory / TOKENIZER_NAME}"],
        check=True,
    )

    measured = {name: sha256_file(directory / name) for name in (GRAPH_NAME, TOKENIZER_NAME, BASE_ROWS_NAME)}
    model_json = pack_manifest(spec, measured, sha256_bytes(head).sha256, tables, plan.framing)
    (directory / MANIFEST_NAME).write_bytes(model_json)
    files = ((MANIFEST_NAME, sha256_bytes(model_json)), *measured.items())
    manifest = oci_manifest(spec, source, files)
    (out / f"{spec.model_id}.{OCI_MANIFEST_NAME}").write_bytes(manifest)
    return Built(directory, sha256_bytes(model_json), sha256_bytes(manifest), tuple(files), manifest)


def read_built(spec: AnySpec, out: Path) -> Built:
    """Measures a pack an earlier `build` wrote.

    Args:
        spec: The model.
        out: The directory `build` wrote under.

    Returns:
        The digests of the files on disk.

    Raises:
        PackError: A file is missing, or the OCI manifest does not describe
            the files beside it.
    """
    directory = out / spec.model_id
    manifest_path = out / f"{spec.model_id}.{OCI_MANIFEST_NAME}"
    if not manifest_path.is_file():
        raise PackError(f"{manifest_path} is missing; run `build` first")
    manifest = manifest_path.read_bytes()
    files: list[tuple[str, FilePin]] = []
    for layer in json.loads(manifest)["layers"]:
        name = layer["annotations"]["org.opencontainers.image.title"]
        if not _is_file_name(name) or not (directory / name).is_file():
            raise PackError(f"{directory / name} is missing")
        pin = sha256_file(directory / name)
        if layer["digest"] != f"sha256:{pin.sha256}" or layer["size"] != pin.bytes:
            raise PackError(f"{directory / name} is not the file the manifest lists")
        files.append((name, pin))
    if not files or files[0][0] != MANIFEST_NAME:
        raise PackError("the manifest's first layer must be model.json")
    return Built(directory, files[0][1], sha256_bytes(manifest), tuple(files), manifest)


def pin_report(spec: AnySpec, built: Built) -> list[str]:
    """Compares a build with the model's pins.

    Args:
        spec: The model and its pinned digests.
        built: What the build produced.

    Returns:
        One line per digest that differs; empty when the build is the pinned
        one.
    """
    problems = []
    if built.model_json.sha256 != spec.model_json_sha256:
        problems.append(f"model.json is {built.model_json.sha256}, pinned {spec.model_json_sha256}")
    if built.manifest.sha256 != spec.manifest_sha256:
        problems.append(f"OCI manifest is {built.manifest.sha256}, pinned {spec.manifest_sha256}")
    return problems


# ---------------------------------------------------------------------------
# Checks against the published model
# ---------------------------------------------------------------------------


def load_check_texts(path: Path = CHECK_TEXTS_FILE) -> list[dict[str, Any]]:
    """Reads the check texts.

    Args:
        path: The JSON file: an array of `{"text", "query"}` objects.

    Returns:
        The texts.

    Raises:
        PackError: The file is not that shape.
    """
    texts = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(texts, list) or not texts:
        raise PackError("check-texts.json must be a non-empty array")
    for item in texts:
        if not isinstance(item, dict) or not isinstance(item.get("text"), str) or not isinstance(item.get("query"), bool):
            raise PackError("check-texts.json: every item needs `text` and `query`")
    return texts


def compare_ids(expected: Sequence[Sequence[int]], found: Sequence[Sequence[int]]) -> list[int]:
    """Lists the texts whose token ids differ.

    Args:
        expected: Ids from the published tokenizer, one list per text.
        found: Ids from the plugin's tokenizer.

    Returns:
        Indexes of the texts that differ.

    Raises:
        PackError: The two lists cover different numbers of texts.
    """
    if len(expected) != len(found):
        raise PackError(f"{len(expected)} texts were tokenized by one side and {len(found)} by the other")
    return [index for index, (a, b) in enumerate(zip(expected, found)) if list(a) != list(b)]


def largest_difference(expected: Sequence[Sequence[float]], found: Sequence[Sequence[float]]) -> float:
    """The largest absolute difference between two sets of vectors.

    Args:
        expected: Vectors from the published model, one per text.
        found: Vectors from the plugin.

    Returns:
        The largest difference in any number.

    Raises:
        PackError: The sets differ in shape, or a number is not finite.
    """
    if len(expected) != len(found) or any(len(a) != len(b) for a, b in zip(expected, found)):
        raise PackError("the plugin's vectors are not the shape of the published model's")
    differences = [abs(x - y) for a, b in zip(expected, found) for x, y in zip(a, b)]
    # `max` would pass over a NaN that follows a finite number.
    if not all(math.isfinite(difference) for difference in differences):
        raise PackError("a vector holds a number that is not finite")
    return max(differences, default=0.0)


def least_cosine(expected: Sequence[Sequence[float]], found: Sequence[Sequence[float]]) -> float:
    """The smallest cosine similarity between the pairs of two sets of vectors.

    Args:
        expected: Vectors from the published model, one per text, each of
            length one.
        found: Vectors from the plugin, each of length one.

    Returns:
        The smallest similarity; 1 for vectors that point the same way.

    Raises:
        PackError: The sets differ in shape, or a number is not finite.
    """
    largest_difference(expected, found)
    return min((sum(x * y for x, y in zip(a, b)) for a, b in zip(expected, found)), default=1.0)


def _run_example(command: Sequence[str], texts: Sequence[dict[str, Any]]) -> dict[str, Any]:
    """Runs one of the plugin's examples over the texts and parses its reply."""
    done = subprocess.run(list(command), input=json.dumps(texts).encode(), capture_output=True, check=False)
    if done.returncode != 0:
        raise PackError(f"{command[0]} failed: {done.stderr.decode(errors='replace')[-2000:]}")
    reply = json.loads(done.stdout)
    if not isinstance(reply, dict):
        raise PackError(f"{command[0]} printed no object")
    return reply


def table_inputs(model_json: dict[str, Any], base_rows: bytes, ids: Sequence[int]) -> dict[str, Any]:
    """Reads the table rows of some tokens from a pack that has every token.

    Args:
        model_json: The pack's `model.json`.
        base_rows: The pack's base rows, one row per token of the vocabulary.
        ids: The tokens.

    Returns:
        The graph's table inputs by name, one row per entry of `ids`.
    """
    import numpy as np

    count, row_bytes = struct.unpack_from("<II", base_rows, len(ROWS_MAGIC))
    rows = np.frombuffer(base_rows, np.uint8, count * row_bytes, len(base_rows) - count * row_bytes)
    chosen = rows.reshape(count, row_bytes)[list(ids)]
    types = {element: np.dtype(name).newbyteorder("<") for name, element in ELEMENTS.items()}
    inputs, at = {}, 0
    for table in model_json["tables"]:
        end = at + table["width"] * types[table["element"]].itemsize
        inputs[table["input"]] = np.ascontiguousarray(chosen[:, at:end]).view(types[table["element"]])
        at = end
    return inputs


def check(spec: ModelSpec, work: Path, out: Path, examples: Path) -> dict[str, Any]:
    """Checks a built pack against the published model.

    Every check text is tokenized by the published `tokenizer.json` and by
    the plugin's tokenizer from the pack; the ids must be equal. It is then
    embedded three times: by the plugin from the pack, by ONNX Runtime from
    the same pack, and by ONNX Runtime from the published graph. The first
    two must agree in every number, which checks the plugin's runtime. The
    first and the last must point the same way, which checks that rounding
    the layers to 8 bits kept the model's meaning.

    Args:
        spec: The model.
        work: Directory holding the fetched upstream files.
        out: Directory `build` wrote under.
        examples: Directory holding the plugin's `embed` and `tokens`
            example executables.

    Returns:
        A summary: text count, largest vector difference, smallest
        similarity, revision.

    Raises:
        PackError: An upstream file is not the pinned one, a token id
            differs, a text fell back to single characters, a vector differs
            from ONNX Runtime's by more than `VECTOR_TOLERANCE`, or one is
            less similar to the published model's than `LEAST_COSINE`.
    """
    import numpy as np
    import onnxruntime
    from tokenizers import Tokenizer

    verify_sources(spec, work)
    texts = load_check_texts()
    tokenizer = Tokenizer.from_file(str(work / spec.tokenizer.local_name))
    tokenizer.no_padding()
    tokenizer.enable_truncation(spec.max_tokens)
    prefixed = [(spec.query_prefix if item["query"] else spec.document_prefix) + item["text"] for item in texts]
    expected_ids = [tokenizer.encode(text).ids for text in prefixed]

    tokens = _run_example([str(examples / "tokens"), str(out), spec.model_id], texts)
    differing = compare_ids(expected_ids, tokens["ids"])
    if differing:
        raise PackError(f"token ids differ from the published tokenizer for texts {differing}")

    options = onnxruntime.SessionOptions()
    options.intra_op_num_threads = 1

    def session(graph: Path) -> Any:
        return onnxruntime.InferenceSession(str(graph), options, providers=["CPUExecutionProvider"])

    def vector(graph: Any, ids: Sequence[int], tables: dict[str, Any]) -> list[float]:
        feed = {"input_ids": np.array([ids], np.int64), "attention_mask": np.ones((1, len(ids)), np.int64), **tables}
        result = graph.run([spec.output], feed)[0][0]
        pooled = result.mean(axis=0) if spec.pooling == "mean" else result
        normalized: list[float] = (pooled / np.linalg.norm(pooled)).astype(np.float32).tolist()
        return normalized

    directory = out / spec.model_id
    model_json = json.loads((directory / MANIFEST_NAME).read_text(encoding="utf-8"))
    base_rows = (directory / BASE_ROWS_NAME).read_bytes()
    published, packed = session(work / spec.graph.local_name), session(directory / GRAPH_NAME)
    reference = [vector(published, ids, {}) for ids in expected_ids]
    expected = [vector(packed, range(len(ids)), table_inputs(model_json, base_rows, ids)) for ids in expected_ids]

    reply = _run_example([str(examples / "embed"), str(out), spec.model_id], texts)
    if reply["fallbacks"]:
        raise PackError(f"texts {reply['fallbacks']} fell back to single characters; the pack lacks rows")
    difference = largest_difference(expected, reply["vectors"])
    if not difference <= VECTOR_TOLERANCE:
        raise PackError(f"vectors differ from ONNX Runtime's by {difference:.3g} (allowed {VECTOR_TOLERANCE:g})")
    cosine = least_cosine(reference, reply["vectors"])
    if not cosine >= LEAST_COSINE:
        raise PackError(f"a vector has similarity {cosine:.4f} to the published model's (needed {LEAST_COSINE:g})")
    return {
        "model": spec.model_id,
        "texts": len(texts),
        "largest_difference": difference,
        "least_cosine": cosine,
        "revision": reply["revision"],
    }


# ---------------------------------------------------------------------------
# Speech packs
# ---------------------------------------------------------------------------


def parse_vocabulary(text: str) -> list[str]:
    """Reads a published piece list.

    Each line is `piece id`, ids count up from zero, and the last piece is
    the blank one (`<blk>`), which the pack leaves out: a pack's blank
    token is the id after its last piece.

    Args:
        text: The file's contents.

    Returns:
        The pieces by id, without the blank piece.

    Raises:
        PackError: A line is not `piece id`, an id is out of order, a piece
            is empty or repeated, or the last piece is not the blank one.
    """
    pieces: list[str] = []
    for line in text.split("\n"):
        if not line:
            continue
        piece, _, number = line.rpartition(" ")
        if not piece or not number.isascii() or not number.isdigit() or int(number) != len(pieces):
            raise PackError(f"vocabulary line {len(pieces) + 1} is not `piece {len(pieces)}`")
        pieces.append(piece)
    if len(pieces) < 2 or pieces[-1] != "<blk>":
        raise PackError("the vocabulary's last piece must be `<blk>`")
    pieces.pop()
    if len(set(pieces)) != len(pieces):
        raise PackError("the vocabulary repeats a piece")
    return pieces


def speech_manifest(spec: SpeechSpec, files: dict[str, FilePin], pieces: Sequence[str]) -> bytes:
    """Writes a speech pack's `model.json` (`SpeechManifest` in bookclerk-model-pack).

    Args:
        spec: The model.
        files: Size and digest of the encoder and decoder, by file name.
        pieces: The vocabulary, by token id.

    Returns:
        The document's bytes; the same inputs always give the same bytes.
    """
    document = {
        "format": SPEECH_FORMAT,
        "kind": "speech",
        "model_id": spec.model_id,
        "languages": list(spec.languages),
        "max_audio_ms": spec.max_audio_ms,
        "word_times": spec.word_times,
        "features": {key: spec.features[key] for key in FEATURE_KEYS},
        "architecture": {
            "type": "tdt",
            "encoder": {"model": file_entry(ENCODER_NAME, files[ENCODER_NAME]), **{key: spec.encoder_io[key] for key in ENCODER_ORDER}},
            "decoder": {"model": file_entry(DECODER_NAME, files[DECODER_NAME]), **{key: spec.decoder_io[key] for key in DECODER_ORDER}},
        },
        "vocabulary": list(pieces),
    }
    return (json.dumps(document, indent=2, ensure_ascii=False) + "\n").encode()


def build_speech(spec: SpeechSpec, source: str, work: Path, out: Path) -> Built:
    """Builds one speech model's pack from the fetched upstream files.

    Args:
        spec: The model.
        source: Repository written into the OCI manifest.
        work: Directory holding the fetched files.
        out: Directory to write `<model_id>/` and its manifest under.

    Returns:
        The digests of what was written.

    Raises:
        PackError: An upstream file is missing or not the pinned one, or
            the vocabulary is not a piece list.
    """
    verify_sources(spec, work)
    directory = out / spec.model_id
    directory.mkdir(parents=True, exist_ok=True)
    pieces = parse_vocabulary((work / spec.vocabulary.local_name).read_text(encoding="utf-8"))
    measured = {}
    for name, pin in ((ENCODER_NAME, spec.encoder), (DECODER_NAME, spec.decoder)):
        shutil.copyfile(work / pin.local_name, directory / name)
        measured[name] = pin.pin
    model_json = speech_manifest(spec, measured, pieces)
    (directory / MANIFEST_NAME).write_bytes(model_json)
    files = ((MANIFEST_NAME, sha256_bytes(model_json)), *measured.items())
    manifest = oci_manifest(spec, source, files)
    (out / f"{spec.model_id}.{OCI_MANIFEST_NAME}").write_bytes(manifest)
    return Built(directory, sha256_bytes(model_json), sha256_bytes(manifest), tuple(files), manifest)


def greedy_tokens(
    step: Callable[[int, int, Any], tuple[int, int, Any]],
    frames: int,
    blank: int,
    durations: Sequence[int],
    max_symbols: int,
    state: Any,
) -> list[int]:
    """Decodes a transducer that predicts a token and a duration, greedily.

    This is the published decoding rule, written apart from the plugin's
    (`tdt.rs`) so `check` compares two implementations.

    Args:
        step: Runs the decoder for a frame, the last token and the state;
            returns the most likely token, the index of the most likely
            duration and the state after it.
        frames: Encoder frames.
        blank: The blank token, also the first "last token".
        durations: Frames each duration index skips.
        max_symbols: Tokens one frame may emit before decoding moves on.
        state: The decoder's state before any token.

    Returns:
        The tokens, in order.
    """
    tokens: list[int] = []
    frame, last, emitted = 0, blank, 0
    while frame < frames:
        token, duration_index, after = step(frame, last, state)
        skip = durations[duration_index]
        if token != blank:
            tokens.append(token)
            last, state, emitted = token, after, emitted + 1
        if skip > 0:
            frame, emitted = frame + skip, 0
        elif token == blank or emitted >= max_symbols:
            frame, emitted = frame + 1, 0
    return tokens


def pieces_text(pieces: Sequence[str], tokens: Sequence[int]) -> str:
    """Joins pieces into text: `\u2581` starts a word, `<...>` markers are dropped."""
    joined = "".join(pieces[token] for token in tokens if not pieces[token].startswith("<"))
    return " ".join(joined.replace("\u2581", " ").split())


#: Words of reference text for each word the plugin may hear differently.
#: An 8-bit model's sums are not the same on every processor (a runtime
#: without the exact 8-bit multiply-add instruction saturates), so a word
#: the model is unsure of can come out differently in two runtimes.
SPEECH_WORDS_PER_SLIP = 25


def words_apart(found: str, expected: str) -> int:
    """Counts the words that differ between two texts.

    Args:
        found: One text.
        expected: The other text.

    Returns:
        The fewest words to insert, drop or replace to turn one text into
        the other (the edit distance over words split at white space).
    """
    left, right = found.split(), expected.split()
    row = list(range(len(right) + 1))
    for i, word in enumerate(left, 1):
        previous, row[0] = row[0], i
        for j, other in enumerate(right, 1):
            previous, row[j] = row[j], min(row[j] + 1, row[j - 1] + 1, previous + (word != other))
    return row[len(right)]


def speech_slips_allowed(words: int) -> int:
    """Says how many differing words a speech check accepts.

    Args:
        words: Words in the reference texts of all recordings.

    Returns:
        One for every `SPEECH_WORDS_PER_SLIP` whole words.
    """
    return words // SPEECH_WORDS_PER_SLIP


def check_speech(spec: SpeechSpec, work: Path, out: Path, examples: Path) -> dict[str, Any]:
    """Checks a built speech pack against the published model.

    Every pinned recording is resampled to 16 kHz and transcribed twice: by
    ONNX Runtime with the published feature graph and this script's own
    decoding loop, and by the plugin's `transcribe` example from the pack.
    The two texts must agree, which checks the plugin's features, its
    runtime and its decoding together: no recording may differ by more than
    one word, and all recordings together by no more than
    `speech_slips_allowed` words.

    Args:
        spec: The model.
        work: Directory holding the fetched upstream files.
        out: Directory `build_speech` wrote under.
        examples: Directory holding the plugin's `transcribe` example.

    Returns:
        A summary: recording count, the words transcribed and how many of
        them the plugin heard differently.

    Raises:
        PackError: An upstream file is not the pinned one, a recording is
            not 16-bit mono, or the texts differ by more than is allowed.
    """
    # Before the imports, so a missing file is reported even where the
    # check's packages are not installed.
    verify_sources(spec, work)
    import numpy as np
    import onnxruntime

    directory = out / spec.model_id
    model_json = json.loads((directory / MANIFEST_NAME).read_text(encoding="utf-8"))
    pieces = model_json["vocabulary"]
    decoder_io, encoder_io = spec.decoder_io, spec.encoder_io
    options = onnxruntime.SessionOptions()
    options.intra_op_num_threads = 2

    def session(graph: Path) -> Any:
        return onnxruntime.InferenceSession(str(graph), options, providers=["CPUExecutionProvider"])

    features, encoder, decoder = session(work / spec.features_graph.local_name), session(directory / ENCODER_NAME), session(directory / DECODER_NAME)
    words, slips = 0, 0
    with tempfile.TemporaryDirectory() as scratch:
        for recording in spec.recordings:
            with wave.open(str(work / recording.local_name), "rb") as audio:
                if audio.getnchannels() != 1 or audio.getsampwidth() != 2:
                    raise PackError(f"{recording.local_name} must be 16-bit mono")
                rate, heard = audio.getframerate(), np.frombuffer(audio.readframes(audio.getnframes()), "<i2").astype(np.float64)
            count = len(heard) * SPEECH_RATE // rate
            resampled = np.interp(np.arange(count) * (rate / SPEECH_RATE), np.arange(len(heard)), heard)
            samples = np.clip(np.rint(resampled), -32768, 32767).astype("<i2")
            pcm = Path(scratch) / f"{recording.local_name}.pcm"
            samples.tofile(pcm)

            waveform = (samples.astype(np.float32) / 32768)[None]
            mel, mel_frames = features.run(None, {"waveforms": waveform, "waveforms_lens": np.array([len(samples)], np.int64)})
            encoded, lengths = encoder.run(None, {encoder_io["features_input"]: mel, encoder_io["length_input"]: mel_frames})

            def step(frame: int, last: int, state: Any, encoded: Any = encoded) -> tuple[int, int, Any]:
                feed = {
                    decoder_io["frame_input"]: encoded[:, :, frame : frame + 1],
                    decoder_io["token_input"]: np.array([[last]], np.int32),
                    decoder_io["token_length_input"]: np.array([1], np.int32),
                    **dict(zip(decoder_io["state_inputs"], state)),
                }
                scores, *after = decoder.run([decoder_io["output"], *decoder_io["state_outputs"]], feed)
                scores = scores.reshape(-1)
                return int(scores[: len(pieces) + 1].argmax()), int(scores[len(pieces) + 1 :].argmax()), after

            zero = np.zeros((decoder_io["state_layers"], 1, decoder_io["state_width"]), np.float32)
            tokens = greedy_tokens(step, int(lengths[0]), len(pieces), decoder_io["durations"], decoder_io["max_symbols_per_frame"], [zero, zero])
            expected = pieces_text(pieces, tokens)

            command = [str(examples / "transcribe"), str(directory), str(pcm), str(spec.max_audio_ms // 1000), "2"]
            done = subprocess.run(command, capture_output=True, check=True)
            found = " ".join(json.loads(line)["text"] for line in done.stdout.decode().splitlines()[:-1])
            apart = words_apart(found, expected)
            if not expected or apart > 1:
                raise PackError(f"{recording.local_name}: the plugin heard {found!r}, the published model {expected!r}")
            if apart:
                print(f"note: {recording.local_name}: the plugin heard {found!r}, the published model {expected!r}", file=sys.stderr)
            words += len(expected.split())
            slips += apart
    if slips > speech_slips_allowed(words):
        raise PackError(f"the plugin heard {slips} of {words} words differently from the published model; {speech_slips_allowed(words)} are allowed")
    return {"model": spec.model_id, "recordings": len(spec.recordings), "words": words, "words_apart": slips}


# ---------------------------------------------------------------------------
# Whisper packs
# ---------------------------------------------------------------------------

#: Words of the context a run leaves unused (`CONTEXT_MARGIN` in the plugin).
WHISPER_CONTEXT_MARGIN = 8
#: Tokens of the context hints never take, on top of half of it
#: (`HINT_MARGIN` in the plugin).
WHISPER_HINT_MARGIN = 24


def byte_level_table() -> dict[str, int]:
    """Maps each character of a byte-level vocabulary to the byte it stands for.

    A byte-level tokenizer writes its pieces as text: printable bytes as
    themselves and every other byte as a character from U+0100 up, in byte
    order.

    Returns:
        The byte of each of the 256 characters.
    """
    printable = [*range(ord("!"), ord("~") + 1), *range(0xA1, 0xAC + 1), *range(0xAE, 0xFF + 1)]
    table = {chr(byte): byte for byte in printable}
    others = [byte for byte in range(256) if byte not in set(printable)]
    table.update({chr(256 + index): byte for index, byte in enumerate(others)})
    return table


def whisper_pieces(tokenizer: dict[str, Any]) -> list[bytes]:
    """Reads the text of every token from a published `tokenizer.json`.

    Args:
        tokenizer: The parsed file: a byte-level BPE model and the control
            tokens added to it.

    Returns:
        The bytes of each token, by token id. A control token's bytes are
        its name.

    Raises:
        PackError: The file is not a byte-level BPE tokenizer, the ids
            leave a gap, or a token is longer than the token table allows.
    """
    model = tokenizer.get("model") if isinstance(tokenizer, dict) else None
    if not isinstance(model, dict) or model.get("type") != "BPE" or not isinstance(model.get("vocab"), dict):
        raise PackError("the tokenizer is not a BPE model")
    if (tokenizer.get("pre_tokenizer") or {}).get("type") != "ByteLevel":
        raise PackError("the tokenizer does not split text by bytes")
    table = byte_level_table()
    pieces: dict[int, bytes] = {}
    for piece, token in model["vocab"].items():
        if not isinstance(token, int) or isinstance(token, bool) or token in pieces or not all(char in table for char in piece):
            raise PackError(f"the tokenizer's piece {piece!r} is not bytes with one id")
        pieces[token] = bytes(table[char] for char in piece)
    for added in tokenizer.get("added_tokens") or []:
        token, content = added.get("id"), added.get("content")
        if not isinstance(token, int) or isinstance(token, bool) or not isinstance(content, str):
            raise PackError("an added token has no id or no text")
        pieces.setdefault(token, content.encode())
    if sorted(pieces) != list(range(len(pieces))):
        raise PackError("the tokenizer's ids leave a gap")
    if any(len(piece) > MAX_TOKEN_BYTES for piece in pieces.values()):
        raise PackError(f"a token is longer than {MAX_TOKEN_BYTES} bytes")
    return [pieces[token] for token in range(len(pieces))]


def encode_tokens(pieces: Sequence[bytes]) -> bytes:
    """Writes a token table (`TokenTable` in bookclerk-model-pack).

    Args:
        pieces: The bytes of each token, by token id, each at most
            `MAX_TOKEN_BYTES` long.

    Returns:
        The signature, the token count, then each token as one length byte
        and its bytes.
    """
    return TOKENS_MAGIC + struct.pack("<I", len(pieces)) + b"".join(bytes([len(piece)]) + piece for piece in pieces)


def whisper_manifest(spec: WhisperSpec, files: dict[str, FilePin], generation: dict[str, Any], vocabulary: int) -> bytes:
    """Writes a Whisper pack's `model.json` (`SpeechManifest` in bookclerk-model-pack).

    Args:
        spec: The model.
        files: Size and digest of the three graphs and the token table, by
            file name.
        generation: The published `generation_config.json`.
        vocabulary: Tokens in the token table.

    Returns:
        The document's bytes; the same inputs always give the same bytes.

    Raises:
        PackError: The decoding settings lack a token or list this needs.
    """
    try:
        languages = sorted((name.strip("<|>"), token) for name, token in generation["lang_to_id"].items())
        controls = {
            "end_of_text": generation["eos_token_id"],
            "start_of_transcript": generation["decoder_start_token_id"],
            "transcribe": generation["task_to_id"]["transcribe"],
            "start_of_previous": generation["prev_sot_token_id"],
            "no_timestamps": generation["no_timestamps_token_id"],
            "first_timestamp": generation["no_timestamps_token_id"] + 1,
        }
        suppress, begin_suppress = list(generation["suppress_tokens"]), list(generation["begin_suppress_tokens"])
        whole = [*controls.values(), *suppress, *begin_suppress, *(token for _, token in languages)]
        if not languages or not all(isinstance(token, int) and not isinstance(token, bool) for token in whole):
            raise PackError("the decoding settings list no language or a token that is not a number")
        suppress, begin_suppress = sorted(set(suppress)), sorted(set(begin_suppress))
    except (KeyError, TypeError, AttributeError) as error:
        raise PackError(f"the decoding settings lack {error}") from error
    document = {
        "format": SPEECH_FORMAT,
        "kind": "speech",
        "model_id": spec.model_id,
        "languages": [name for name, _ in languages],
        "max_audio_ms": spec.max_audio_ms,
        "word_times": spec.word_times,
        "architecture": {
            "type": "whisper",
            "encoder": file_entry(ENCODER_NAME, files[ENCODER_NAME]),
            "decoder": file_entry(DECODER_NAME, files[DECODER_NAME]),
            "decoder_with_past": file_entry(DECODER_WITH_PAST_NAME, files[DECODER_WITH_PAST_NAME]),
            "tokens": file_entry(TOKENS_NAME, files[TOKENS_NAME]),
            "mel_bins": spec.shape["mel_bins"],
            "width": spec.shape["width"],
            "layers": spec.shape["layers"],
            "vocabulary": vocabulary,
            "max_tokens": spec.shape["max_tokens"],
            "alignment_heads": len(spec.alignment_heads),
            **controls,
            "language_tokens": [token for _, token in languages],
            "suppress": suppress,
            "begin_suppress": begin_suppress,
        },
    }
    return (json.dumps(document, indent=2, ensure_ascii=False) + "\n").encode()


def attention_name(layer: int) -> str:
    """Names the value of a decoder graph that holds a layer's attention to the audio."""
    return f"/model/decoder/layers.{layer}/encoder_attn/Softmax_output_0"


def add_alignment_output(model: Any, heads: Sequence[tuple[int, int]], decoder_heads: int) -> None:
    """Gives a Whisper decoder graph the output `alignment_attention`.

    The graph computes, in each layer, how much every head listened to
    each encoder frame while it wrote each token, as one value of
    `[batch * heads, tokens, frames]`. The new output gathers the listed
    heads of the listed layers into `[batch, len(heads), tokens, frames]`,
    in the order of `heads`. A program that does not ask for the output
    pays nothing for it.

    Args:
        model: The ONNX model, changed in place.
        heads: `(layer, head)` pairs, ascending.
        decoder_heads: Attention heads per decoder layer.

    Raises:
        PackError: The graph lacks a listed layer's attention, or a head is
            not one of the layer's.
    """
    from onnx import TensorProto, helper

    graph = model.graph
    produced = {name for node in graph.node for name in node.output}
    constants = {"align_from": [1], "align_to": [2], "align_batch_heads": [-1, decoder_heads], "align_frames": [WHISPER_ENCODED_FRAMES]}
    for name, values in constants.items():
        graph.initializer.append(helper.make_tensor(name, TensorProto.INT64, [len(values)], values))
    parts = []
    for layer in sorted({layer for layer, _ in heads}):
        of_layer = [head for at, head in heads if at == layer]
        if attention_name(layer) not in produced or any(head >= decoder_heads for head in of_layer):
            raise PackError(f"the decoder has no attention head {of_layer} in layer {layer}")
        graph.initializer.append(helper.make_tensor(f"align_heads_{layer}", TensorProto.INT64, [len(of_layer)], of_layer))
        # [batch * heads, tokens, frames] to [batch, heads, tokens, frames], then the listed heads.
        graph.node.extend(
            [
                helper.make_node("Shape", [attention_name(layer)], [f"align_shape_{layer}"], f"align_shape_{layer}"),
                helper.make_node("Slice", [f"align_shape_{layer}", "align_from", "align_to"], [f"align_rows_{layer}"], f"align_rows_{layer}"),
                helper.make_node("Concat", ["align_batch_heads", f"align_rows_{layer}", "align_frames"], [f"align_split_{layer}"], f"align_split_{layer}", axis=0),
                helper.make_node("Reshape", [attention_name(layer), f"align_split_{layer}"], [f"align_all_{layer}"], f"align_all_{layer}"),
                helper.make_node("Gather", [f"align_all_{layer}", f"align_heads_{layer}"], [f"align_{layer}"], f"align_{layer}", axis=1),
            ]
        )
        parts.append(f"align_{layer}")
    graph.node.append(helper.make_node("Concat", parts, ["alignment_attention"], "align_concat", axis=1))
    shape = ["batch_size", len(heads), "decoder_sequence_length", WHISPER_ENCODED_FRAMES]
    graph.output.append(helper.make_tensor_value_info("alignment_attention", TensorProto.FLOAT, shape))


def quantize_whisper_graph(source: Path, target: Path) -> None:
    """Rounds the weights of a Whisper graph's matrix products to 8 bits.

    The weights keep to 7 bits of range (`reduce_range`), as the embedding
    packs' do: a processor without the exact 8-bit multiply-add instruction
    saturates on full-range weights, and the published 8-bit files give
    repeated dots there.

    Args:
        source: The full-precision graph; a weights file it names must be
            beside it.
        target: Where to write the 8-bit graph, as one file.
    """
    from onnxruntime.quantization import QuantType, quantize_dynamic

    quantize_dynamic(
        str(source),
        str(target),
        per_channel=True,
        reduce_range=True,
        weight_type=QuantType.QInt8,
        op_types_to_quantize=["MatMul"],
        use_external_data_format=False,
        extra_options={"MatMulConstBOnly": True},
    )


def build_whisper(spec: WhisperSpec, source: str, work: Path, out: Path) -> Built:
    """Builds one Whisper model's pack from the fetched upstream files.

    Args:
        spec: The model.
        source: Repository written into the OCI manifest.
        work: Directory holding the fetched files.
        out: Directory to write `<model_id>/` and its manifest under.

    Returns:
        The digests of what was written.

    Raises:
        PackError: An upstream file is missing or not the pinned one, or
            the tokenizer, the decoding settings or a graph is not what
            the build reads.
    """
    verify_sources(spec, work)
    import onnx

    directory = out / spec.model_id
    directory.mkdir(parents=True, exist_ok=True)
    pieces = whisper_pieces(json.loads((work / spec.tokenizer.local_name).read_text(encoding="utf-8")))
    generation = json.loads((work / spec.generation_config.local_name).read_text(encoding="utf-8"))
    (directory / TOKENS_NAME).write_bytes(encode_tokens(pieces))
    with tempfile.TemporaryDirectory(dir=work) as scratch:
        for name, pin in ((DECODER_NAME, spec.decoder), (DECODER_WITH_PAST_NAME, spec.decoder_with_past)):
            model = onnx.load(str(work / pin.local_name))
            add_alignment_output(model, spec.alignment_heads, spec.shape["decoder_heads"])
            listening = Path(scratch) / name
            onnx.save(model, str(listening))
            del model
            quantize_whisper_graph(listening, directory / name)
            listening.unlink()
    quantize_whisper_graph(work / spec.encoder.local_name, directory / ENCODER_NAME)
    names = (ENCODER_NAME, DECODER_NAME, DECODER_WITH_PAST_NAME, TOKENS_NAME)
    measured = {name: sha256_file(directory / name) for name in names}
    model_json = whisper_manifest(spec, measured, generation, len(pieces))
    (directory / MANIFEST_NAME).write_bytes(model_json)
    files = ((MANIFEST_NAME, sha256_bytes(model_json)), *measured.items())
    manifest = oci_manifest(spec, source, files)
    (out / f"{spec.model_id}.{OCI_MANIFEST_NAME}").write_bytes(manifest)
    return Built(directory, sha256_bytes(model_json), sha256_bytes(manifest), tuple(files), manifest)


def whisper_features(samples: Any, mel_bins: int) -> Any:
    """Computes a Whisper encoder's input, as OpenAI's program does.

    Written apart from the plugin's (`whisper/mel.rs`) so `check` compares
    two implementations.

    Args:
        samples: 16-bit samples at 16 kHz, at most 30 seconds.
        mel_bins: Mel bands the model takes.

    Returns:
        32-bit floats `[1, mel_bins, 3000]`.
    """
    import numpy as np

    window, hop = 400, 160
    audio = np.zeros(WHISPER_FRAMES * hop, np.float32)
    audio[: len(samples)] = np.asarray(samples, np.float32) / 32768
    padded = np.pad(audio, window // 2, mode="reflect")
    hann = (0.5 - 0.5 * np.cos(2 * np.pi * np.arange(window) / window)).astype(np.float32)
    frames = np.lib.stride_tricks.sliding_window_view(padded, window)[::hop][:WHISPER_FRAMES]
    power = np.abs(np.fft.rfft(frames * hann, axis=1)) ** 2

    # Mel bands on the Slaney scale: linear to 1 kHz, logarithmic above.
    def to_hz(mel: Any) -> Any:
        return np.where(mel < 15, mel * 200 / 3, 1000 * np.exp((mel - 15) * (np.log(6.4) / 27)))

    top = 15 + np.log(8000 / 1000) / (np.log(6.4) / 27)
    edges = to_hz(np.linspace(0, top, mel_bins + 2))
    bins = np.fft.rfftfreq(window, 1 / SPEECH_RATE)
    rising = (bins[None, :] - edges[:-2, None]) / (edges[1:-1, None] - edges[:-2, None])
    falling = (edges[2:, None] - bins[None, :]) / (edges[2:, None] - edges[1:-1, None])
    bank = np.maximum(0, np.minimum(rising, falling)) * (2 / (edges[2:] - edges[:-2]))[:, None]

    logs = np.log10(np.maximum(bank @ power.T, 1e-10))
    logs = np.maximum(logs, logs.max() - 8)
    return ((logs + 4) / 4).astype(np.float32)[None]


def whisper_greedy(step: Callable[[Sequence[int]], Any], prompt: Sequence[int], writable: Sequence[bool], writable_first: Sequence[bool], end: int, limit: int) -> list[int]:
    """Writes a transcript token by token, always the most likely one.

    This is the published decoding rule, written apart from the plugin's
    (`whisper/mod.rs`) so `check` compares two implementations.

    Args:
        step: Gives the logits after the tokens passed; called with the
            prompt first and then with each token written.
        prompt: The tokens before the transcript.
        writable: For each token, whether it may be written.
        writable_first: The same for the first token written.
        end: The token that ends the transcript.
        limit: Most tokens to write.

    Returns:
        The tokens written, without the end token.
    """
    tokens: list[int] = []
    logits = step(prompt)
    while len(tokens) < limit:
        allowed = writable if tokens else writable_first
        best = max((index for index, ok in enumerate(allowed) if ok), key=lambda index: logits[index], default=end)
        if best == end:
            break
        tokens.append(best)
        if len(tokens) < limit:
            logits = step([best])
    return tokens


def check_whisper(spec: WhisperSpec, work: Path, out: Path, examples: Path) -> dict[str, Any]:
    """Checks a built Whisper pack against the published model.

    Two comparisons, both through the plugin's own code:

    - Every check text and hint is turned into tokens by the plugin's
      `hint_tokens` example and by the published tokenizer; the ids must
      be the same.
    - Every pinned recording is resampled to 16 kHz and transcribed twice:
      by ONNX Runtime with this script's own features and decoding loop,
      and by the plugin's `transcribe` example, both from the pack's
      graphs, with the model's hints and without being told the language.
      The language heard must be the same and the texts must agree as
      `check_speech` asks. A pack with word times must give every word a
      time inside the recording, in order.

    Args:
        spec: The model.
        work: Directory holding the fetched upstream files.
        out: Directory `build_whisper` wrote under.
        examples: Directory holding the plugin's examples.

    Returns:
        A summary: texts tokenized, recording count, the words transcribed
        and how many of them the plugin heard differently.

    Raises:
        PackError: An upstream file is not the pinned one, a recording is
            not 16-bit mono, or an answer differs by more than is allowed.
    """
    verify_sources(spec, work)
    import numpy as np
    import onnxruntime
    import tokenizers

    directory = out / spec.model_id
    whisper = json.loads((directory / MANIFEST_NAME).read_text(encoding="utf-8"))
    languages, whisper = whisper["languages"], whisper["architecture"]
    tokenizer = tokenizers.Tokenizer.from_file(str(work / spec.tokenizer.local_name))

    texts = [*(entry["text"] for entry in load_check_texts()), *spec.hints, " " + ", ".join(spec.hints)]
    done = subprocess.run([str(examples / "hint_tokens"), str(directory)], input=json.dumps(texts).encode(), capture_output=True, check=True)
    expected_ids = [tokenizer.encode(text, add_special_tokens=False).ids for text in texts]
    wrong = compare_ids(expected_ids, json.loads(done.stdout))
    if wrong:
        raise PackError(f"the plugin's tokens differ from the published tokenizer's for {texts[wrong[0]]!r}")

    options = onnxruntime.SessionOptions()
    options.intra_op_num_threads = 2

    def session(name: str) -> Any:
        return onnxruntime.InferenceSession(str(directory / name), options, providers=["CPUExecutionProvider"])

    encoder, first, later = session(ENCODER_NAME), session(DECODER_NAME), session(DECODER_WITH_PAST_NAME)
    layers = range(whisper["layers"])
    kept = [f"{layer}.{side}.{part}" for side in ("decoder", "encoder") for layer in layers for part in ("key", "value")]
    own = [name for name in kept if ".decoder." in name]
    writable = [token <= whisper["end_of_text"] and token not in whisper["suppress"] for token in range(whisper["vocabulary"])]
    writable_first = [ok and token not in whisper["begin_suppress"] for token, ok in enumerate(writable)]
    hints = expected_ids[-1]
    if len(hints) > whisper["max_tokens"] // 2 - WHISPER_HINT_MARGIN:
        raise PackError("the check's hints are longer than a prompt holds")

    words, slips = 0, 0
    with tempfile.TemporaryDirectory() as scratch:
        for recording in spec.recordings:
            with wave.open(str(work / recording.local_name), "rb") as audio:
                if audio.getnchannels() != 1 or audio.getsampwidth() != 2:
                    raise PackError(f"{recording.local_name} must be 16-bit mono")
                rate, heard = audio.getframerate(), np.frombuffer(audio.readframes(audio.getnframes()), "<i2").astype(np.float64)
            count = len(heard) * SPEECH_RATE // rate
            resampled = np.interp(np.arange(count) * (rate / SPEECH_RATE), np.arange(len(heard)), heard)
            samples = np.clip(np.rint(resampled), -32768, 32767).astype("<i2")
            audio_ms = count * 1000 // SPEECH_RATE
            pcm = Path(scratch) / f"{recording.local_name}.pcm"
            samples.tofile(pcm)

            (frames,) = encoder.run(["last_hidden_state"], {"input_features": whisper_features(samples, whisper["mel_bins"])})
            past: dict[str, Any] = {}

            def step(tokens: Sequence[int], frames: Any = frames, past: dict[str, Any] = past) -> Any:
                ids = np.array([tokens], np.int64)
                if not past:
                    logits, *values = first.run(["logits", *(f"present.{name}" for name in kept)], {"input_ids": ids, "encoder_hidden_states": frames})
                    past.update(zip(kept, values))
                else:
                    feed = {"input_ids": ids, **{f"past_key_values.{name}": past[name] for name in kept}}
                    logits, *values = later.run(["logits", *(f"present.{name}" for name in own)], feed)
                    past.update(zip(own, values))
                return logits[0, -1]

            start = whisper["start_of_transcript"]
            # One step, read for every language: a second step would
            # read the first one's values.
            heard_logits = step([start])
            spoken = max(range(len(languages)), key=lambda index: heard_logits[whisper["language_tokens"][index]])
            past.clear()
            prompt = [whisper["start_of_previous"], *hints, start, whisper["language_tokens"][spoken], whisper["transcribe"], whisper["no_timestamps"]]
            limit = whisper["max_tokens"] - len(prompt) - WHISPER_CONTEXT_MARGIN
            tokens = whisper_greedy(step, prompt, writable, writable_first, whisper["end_of_text"], limit)
            expected = " ".join(tokenizer.decode(tokens).split())

            command = [str(examples / "transcribe"), str(directory), str(pcm), str(spec.max_audio_ms // 1000), "2", "-", *spec.hints]
            done = subprocess.run(command, capture_output=True, check=True)
            runs = [json.loads(line) for line in done.stdout.decode().splitlines()[:-1]]
            found = " ".join(run["text"] for run in runs)
            if [run["language"] for run in runs] != [languages[spoken]]:
                raise PackError(f"{recording.local_name}: the plugin heard {runs[0]['language'] if runs else None}, the published model {languages[spoken]}")
            apart = words_apart(found, expected)
            if not expected or apart > 1:
                raise PackError(f"{recording.local_name}: the plugin heard {found!r}, the published model {expected!r}")
            if apart:
                print(f"note: {recording.local_name}: the plugin heard {found!r}, the published model {expected!r}", file=sys.stderr)
            timed = [word for run in runs for word in run["words"]]
            in_order = all(0 <= start <= end <= audio_ms for _, start, end in timed) and all(a[1] <= b[1] for a, b in zip(timed, timed[1:]))
            if spec.word_times and (len(timed) != len(found.split()) or not in_order):
                raise PackError(f"{recording.local_name}: the plugin's word times are not one for each word, in order and inside the recording")
            words += len(expected.split())
            slips += apart
    if slips > speech_slips_allowed(words):
        raise PackError(f"the plugin heard {slips} of {words} words differently from the published model; {speech_slips_allowed(words)} are allowed")
    return {"model": spec.model_id, "texts": len(texts), "recordings": len(spec.recordings), "words": words, "words_apart": slips}


# ---------------------------------------------------------------------------
# Registry (OCI distribution API)
# ---------------------------------------------------------------------------

#: Longest registry reply body the client reads as JSON.
MAX_REPLY_BYTES = 64 * 1024
#: A bearer token: the characters RFC 6750 allows, at most 8192 of them.
_TOKEN = re.compile(r"[A-Za-z0-9._~+/=-]{1,8192}\Z")
#: An upload path and query: URL characters only, so no space, control
#: character, quote, backslash or fragment reaches a request line.
_UPLOAD_PATH = re.compile(r"/[A-Za-z0-9._~!$&'()*+,;=:@%/?-]{0,4095}\Z")


def parse_token_reply(body: bytes) -> str:
    """Reads the bearer token from a registry's token reply.

    The reply comes from the network and the token goes into a request
    header, so only a token made of header-safe characters is accepted.

    Args:
        body: The reply body.

    Returns:
        The token.

    Raises:
        PackError: The body is not a JSON object with a usable `token`.
    """
    if len(body) > MAX_REPLY_BYTES:
        raise PackError("the registry's token reply is too large")
    try:
        reply = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, ValueError, RecursionError) as error:
        raise PackError("the registry's token reply is not JSON") from error
    token = reply.get("token") if isinstance(reply, dict) else None
    if not isinstance(token, str) or not _TOKEN.match(token):
        raise PackError("the registry's token reply holds no usable token")
    return token


def upload_target(host: str, location: str, digest_hex: str) -> str:
    """Builds the address a blob is sent to from a registry's `Location`.

    The registry answers an upload request with where to send the bytes.
    The bearer token goes with them, so the address must stay on the same
    host and use https.

    Args:
        host: The registry host the upload was started on.
        location: The `Location` header: a path, or an https address on
            `host`.
        digest_hex: The blob's SHA-256 in hexadecimal.

    Returns:
        The address, with the blob's digest added to its query.

    Raises:
        PackError: The location is on another host, not https, or holds a
            character that does not belong in an address.
    """
    origin = f"https://{host}"
    path = location[len(origin) :] if location.startswith(origin + "/") else location
    if not _UPLOAD_PATH.match(path) or path.startswith("//"):
        raise PackError("the registry sent an upload address this client will not use")
    separator = "&" if "?" in path else "?"
    return f"{origin}{path}{separator}digest=sha256:{digest_hex}"


#: Sends one request and returns status, headers and body. Injected in tests.
Transport = Callable[[urllib.request.Request], tuple[int, dict[str, str], bytes]]


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Refuses every redirect, so a bearer token is never sent on to
    whatever address a reply names."""

    def redirect_request(self, *_args: Any, **_kwargs: Any) -> None:
        """Returns no follow-up request; the 3xx reply is the answer."""
        return None


def _urllib_transport(request: urllib.request.Request) -> tuple[int, dict[str, str], bytes]:
    """Sends a request with `urllib`, returning error statuses as values.

    Redirects are not followed: the reply's own status comes back. No more
    of a body is read than one byte past `MAX_REPLY_BYTES`, enough for the
    token parser to refuse an oversized reply.
    """
    opener = urllib.request.build_opener(_NoRedirect)
    try:
        with opener.open(request, timeout=600) as response:
            return response.status, {k.lower(): v for k, v in response.headers.items()}, response.read(MAX_REPLY_BYTES + 1)
    except urllib.error.HTTPError as error:
        return error.code, {k.lower(): v for k, v in error.headers.items()}, error.read(MAX_REPLY_BYTES + 1)


#: An address a registry may send a blob request on to: https, a lowercase
#: host with an optional port, and URL characters only.
_BLOB_REDIRECT = re.compile(r"https://[a-z0-9][a-z0-9.-]{0,252}(:[0-9]{1,5})?/[A-Za-z0-9._~!$&'()*+,;=:@%/?-]{0,4095}\Z")
#: The statuses a registry answers a blob request with to send it on.
_REDIRECT_STATUSES = frozenset({301, 302, 303, 307, 308})


def blob_redirect(location: str) -> str:
    """Checks the address a registry sends a blob request on to.

    A registry answers a blob request with where the bytes are stored. The
    address comes from the network and is opened next, without the bearer
    token, so it must be an https address made of URL characters.

    Args:
        location: The `Location` header of the registry's reply.

    Returns:
        The address, unchanged.

    Raises:
        PackError: The location is not https, names no lowercase host, or
            holds a character that does not belong in an address.
    """
    if not _BLOB_REDIRECT.match(location):
        raise PackError("the registry sent a blob address this client will not use")
    return location


def _open_unredirected(request: urllib.request.Request) -> BinaryIO:
    """Opens a request with `urllib`, raising a redirect as its `HTTPError`."""
    reply: BinaryIO = urllib.request.build_opener(_NoRedirect).open(request, timeout=120)
    return reply


def open_registry_blob(
    pin: SourcePin,
    transport: Transport | None = None,
    send: Callable[[urllib.request.Request], BinaryIO] | None = None,
    open_url: Callable[[str], BinaryIO] | None = None,
) -> BinaryIO:
    """Opens a pinned blob of a public OCI repository for reading.

    The registry is asked for an anonymous pull token, then for the blob
    named by the pin's digest. When it answers with a redirect, the address
    it names is opened without the token, which is never sent to another
    host. Nothing here trusts the bytes: `fetch` measures them against the
    pin.

    Args:
        pin: A source pin with a `registry`.
        transport: Sends the token request; `urllib` when omitted.
        send: Opens the blob request without following a redirect, raising
            it as `urllib.error.HTTPError`; `urllib` when omitted.
        open_url: Opens the address a redirect names; `urllib` when omitted.

    Returns:
        The blob, open for reading.

    Raises:
        PackError: The token reply or the redirect is not usable.
        urllib.error.HTTPError: The registry refused the token or the blob.
        OSError: The connection failed.
    """
    host, _, repository = pin.registry.partition("/")
    scope = urllib.parse.quote(f"repository:{repository}:pull", safe=":,/")
    token_url = f"https://{host}/token?service={host}&scope={scope}"
    status, _, body = (transport or _urllib_transport)(urllib.request.Request(token_url))  # noqa: S310 - https only
    if status != 200:
        raise urllib.error.HTTPError(token_url, status, "the registry refused a pull token", email.message.Message(), None)
    request = urllib.request.Request(pin.url, headers={"Authorization": f"Bearer {parse_token_reply(body)}"})  # noqa: S310 - https only
    try:
        return (send or _open_unredirected)(request)
    except urllib.error.HTTPError as error:
        if error.code not in _REDIRECT_STATUSES:
            raise
        location = error.headers.get("Location") or ""
        error.close()
    follow = open_url or (lambda url: urllib.request.urlopen(url, timeout=120))  # noqa: S310 - https only, checked above
    return follow(blob_redirect(location))


class Registry:
    """A client for the few OCI distribution calls a publish needs.

    Attributes:
        host: Registry host name.
        repository: Repository path on that host.
    """

    def __init__(self, reference: str, username: str, password: str, transport: Transport | None = None) -> None:
        """Creates a client.

        Args:
            reference: `host/path` of the repository to push to.
            username: Account the token is requested for.
            password: That account's token. Never logged or put on a
                command line.
            transport: Sends requests; `urllib` when omitted.

        Raises:
            PackError: The reference is not `host/path` in lowercase.
        """
        host, _, repository = reference.partition("/")
        if not _REGISTRY_REFERENCE.fullmatch(reference):
            raise PackError("a registry reference is `host/path` in lowercase")
        self.host = host
        self.repository = repository
        self._basic = base64.b64encode(f"{username}:{password}".encode()).decode()
        self._transport = transport or _urllib_transport
        self._token: str | None = None

    def _request(self, method: str, url: str, headers: dict[str, str] | None = None, data: bytes | BinaryIO | None = None) -> tuple[int, dict[str, str], bytes]:
        """Sends one authorized request to the registry."""
        if self._token is None:
            scope = urllib.parse.quote(f"repository:{self.repository}:pull,push", safe=":,/")
            token_request = urllib.request.Request(
                f"https://{self.host}/token?service={self.host}&scope={scope}",
                headers={"Authorization": f"Basic {self._basic}"},
            )
            status, _, body = self._transport(token_request)
            if status != 200:
                raise PackError(f"the registry refused a token (HTTP {status})")
            self._token = parse_token_reply(body)
        request = urllib.request.Request(url, method=method, data=data)  # noqa: S310 - https only
        request.add_header("Authorization", f"Bearer {self._token}")
        for key, value in (headers or {}).items():
            request.add_header(key, value)
        return self._transport(request)

    def _url(self, path: str) -> str:
        """Address of a path under this repository."""
        return f"https://{self.host}/v2/{self.repository}/{path}"

    def has_blob(self, pin: FilePin) -> bool:
        """Whether the repository already holds a blob."""
        status, _, _ = self._request("HEAD", self._url(f"blobs/sha256:{pin.sha256}"))
        return status == 200

    def push_blob(self, pin: FilePin, data: bytes | Path) -> bool:
        """Uploads one blob unless the repository already holds it.

        Args:
            pin: The blob's size and digest.
            data: The blob, in memory or as a file.

        Returns:
            True when it was uploaded, false when it was already there.

        Raises:
            PackError: The registry refused the upload.
        """
        if self.has_blob(pin):
            return False
        status, headers, _ = self._request("POST", self._url("blobs/uploads/"), {"Content-Length": "0"})
        location = headers.get("location")
        if status != 202 or not location:
            raise PackError(f"the registry refused to start an upload (HTTP {status})")
        target = upload_target(self.host, location, pin.sha256)
        upload_headers = {"Content-Type": "application/octet-stream", "Content-Length": str(pin.bytes)}
        if isinstance(data, Path):
            with data.open("rb") as handle:
                status, _, _ = self._request("PUT", target, upload_headers, handle)
        else:
            status, _, _ = self._request("PUT", target, upload_headers, data)
        if status != 201:
            raise PackError(f"the registry refused blob sha256:{pin.sha256} (HTTP {status})")
        return True

    def push_manifest(self, manifest: bytes, tag: str) -> str:
        """Stores a manifest under a tag.

        Args:
            manifest: The manifest's bytes.
            tag: The tag to point at it.

        Returns:
            The manifest's digest, `sha256:<hex>`.

        Raises:
            PackError: The registry refused it or stored other bytes.
        """
        digest = f"sha256:{sha256_bytes(manifest).sha256}"
        status, headers, _ = self._request("PUT", self._url(f"manifests/{tag}"), {"Content-Type": OCI_MANIFEST_TYPE}, manifest)
        if status != 201:
            raise PackError(f"the registry refused the manifest (HTTP {status})")
        stored = headers.get("docker-content-digest")
        if stored is not None and stored != digest:
            raise PackError(f"the registry stored {stored}, expected {digest}")
        return digest


def publish(spec: AnySpec, built: Built, registry: Registry) -> dict[str, Any]:
    """Pushes a built pack to a registry.

    Blobs the repository already holds are not sent again, and the tag is
    derived from the manifest's digest, so publishing the same pack twice
    changes nothing.

    Args:
        spec: The model.
        built: The pack on disk.
        registry: The repository to push to.

    Returns:
        The artifact's name, digest and tag, and how many blobs were sent.
    """
    uploaded = int(registry.push_blob(sha256_bytes(OCI_EMPTY_BLOB), OCI_EMPTY_BLOB))
    for name, pin in built.files:
        uploaded += int(registry.push_blob(pin, built.directory / name))
    tag = f"sha256-{built.manifest.sha256[:12]}"
    digest = registry.push_manifest(built.manifest_bytes, tag)
    return {"name": f"{registry.host}/{registry.repository}", "digest": digest, "tag": tag, "uploaded": uploaded}


def source_manifest(spec: AnySpec, source: str, pins: Sequence[SourcePin]) -> bytes:
    """Writes the OCI manifest of the source files one registry repository holds.

    A registry keeps a blob only while a manifest names it, so the files a
    pack is built from are stored as an artifact of their own: one layer per
    file, named by its `org.opencontainers.image.title` annotation. It
    carries no time stamp, so the same files always have the same digest.

    Args:
        spec: The model the files belong to.
        source: Repository the model's packs are built in.
        pins: The files, in layer order.

    Returns:
        The manifest's bytes.
    """
    document = {
        "schemaVersion": 2,
        "mediaType": OCI_MANIFEST_TYPE,
        "artifactType": OCI_SOURCE_ARTIFACT_TYPE,
        "config": oci_descriptor(OCI_EMPTY_TYPE, sha256_bytes(OCI_EMPTY_BLOB)),
        "layers": [oci_descriptor(OCI_SOURCE_FILE_TYPE, pin.pin, pin.local_name) for pin in pins],
        "annotations": {
            "org.opencontainers.image.title": f"{spec.model_id} source",
            "org.opencontainers.image.source": source,
            "org.opencontainers.image.licenses": spec.license,
            "org.opencontainers.image.description": f"Files the Bookclerk model pack {spec.model_id} is built from",
        },
    }
    return json.dumps(document, separators=(",", ":"), ensure_ascii=False).encode()


def publish_sources(spec: AnySpec, source: str, work: Path, connect: Callable[[str], Registry]) -> list[dict[str, Any]]:
    """Pushes a model's registry-pinned source files to their repositories.

    Each file is measured against its pin first, so what `fetch` later
    downloads by digest is what was pushed. Files pinned to a Hugging Face
    revision are not sent anywhere.

    Args:
        spec: The model.
        source: Repository the model's packs are built in.
        work: Directory holding the files under their pinned names.
        connect: Opens the client for a `host/path` repository.

    Returns:
        For each repository, its name, the artifact's digest and tag, and
        how many blobs were sent.

    Raises:
        PackError: The model has no registry-pinned file, a file is missing
            or is not the pinned one, or a registry refused an upload.
    """
    by_repository: dict[str, list[SourcePin]] = {}
    for pin in spec.sources():
        if pin.registry:
            by_repository.setdefault(pin.registry, []).append(pin)
    if not by_repository:
        raise PackError(f"{spec.model_id} has no source file pinned to a registry")
    for pins in by_repository.values():
        for pin in pins:
            path = work / pin.local_name
            if not path.is_file() or sha256_file(path) != pin.pin:
                raise PackError(f"{path} is missing or does not match its pin")
    results = []
    for reference, pins in by_repository.items():
        registry = connect(reference)
        uploaded = int(registry.push_blob(sha256_bytes(OCI_EMPTY_BLOB), OCI_EMPTY_BLOB))
        for pin in pins:
            uploaded += int(registry.push_blob(pin.pin, work / pin.local_name))
        manifest = source_manifest(spec, source, pins)
        tag = f"sha256-{sha256_bytes(manifest).sha256[:12]}"
        digest = registry.push_manifest(manifest, tag)
        results.append({"name": reference, "digest": digest, "tag": tag, "uploaded": uploaded})
    return results


# ---------------------------------------------------------------------------
# Command line
# ---------------------------------------------------------------------------


def _write_output(values: dict[str, Any]) -> None:
    """Prints `key=value` lines, the form a workflow appends to its outputs."""
    for key, value in values.items():
        print(f"{key}={value}")


def _registry_account() -> tuple[str, str]:
    """Reads the account a push signs in with from the environment.

    Returns:
        The user name and its token. The token is never printed.

    Raises:
        PackError: Either variable is unset or empty.
    """
    password = os.environ.get("REGISTRY_PASSWORD", "")
    username = os.environ.get("REGISTRY_USERNAME", "")
    if not password or not username:
        raise PackError("publish reads REGISTRY_USERNAME and REGISTRY_PASSWORD from the environment")
    return username, password


def main(argv: Sequence[str] | None = None) -> int:
    """Runs one command.

    Args:
        argv: Arguments; `sys.argv` when omitted.

    Returns:
        The process exit status.
    """
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("command", choices=["fetch", "sources-digest", "kind", "build", "check", "pin", "publish", "publish-sources", "list"])
    parser.add_argument("--model", help="model id from models.json")
    parser.add_argument("--work", type=Path, default=Path("target/model-packs/work"), help="directory for upstream files")
    parser.add_argument("--out", type=Path, default=Path("target/model-packs/out"), help="directory for built packs")
    parser.add_argument("--spm-to-fb", type=Path, help="upstream SentencePiece Lite converter (build)")
    parser.add_argument("--examples", type=Path, help="directory of the plugin's example executables (check)")
    parser.add_argument("--write", action="store_true", help="pin: rewrite models.json with the built digests")
    parser.add_argument("--registry", help="publish: registry path to push under (default: models.json)")
    args = parser.parse_args(argv)
    try:
        pins = parse_pins(MODELS_FILE.read_text(encoding="utf-8"))
        if args.command == "list":
            print(json.dumps(sorted(pins.models)))
            return 0
        if args.model not in pins.models:
            raise PackError(f"--model must be one of {sorted(pins.models)}")
        spec = pins.models[args.model]
        work = args.work / spec.model_id
        if args.command == "fetch":
            for pin in spec.sources():
                print(f"fetched {fetch(pin, work)}")
        elif args.command == "sources-digest":
            # The size lets the workflow leave very large downloads out of its cache.
            _write_output({"sources_digest": spec.sources_digest(), "sources_bytes": str(sum(pin.pin.bytes for pin in spec.sources()))})
        elif args.command == "kind":
            _write_output({"kind": spec.kind})
        elif args.command == "build":
            if isinstance(spec, SpeechSpec):
                built = build_speech(spec, pins.source, work, args.out)
            elif isinstance(spec, WhisperSpec):
                built = build_whisper(spec, pins.source, work, args.out)
            elif args.spm_to_fb is None:
                raise PackError("build needs --spm-to-fb")
            else:
                built = build(spec, pins.source, work, args.out, args.spm_to_fb)
            for name, pin in built.files:
                print(f"{name}\t{pin.bytes}\t{pin.sha256}")
            _write_output({"model_json_sha256": built.model_json.sha256, "manifest_sha256": built.manifest.sha256})
        elif args.command == "check":
            if args.examples is None:
                raise PackError("check needs --examples")
            if isinstance(spec, SpeechSpec):
                print(json.dumps(check_speech(spec, work, args.out, args.examples)))
            elif isinstance(spec, WhisperSpec):
                print(json.dumps(check_whisper(spec, work, args.out, args.examples)))
            else:
                print(json.dumps(check(spec, work, args.out, args.examples)))
        elif args.command == "pin":
            built = read_built(spec, args.out)
            problems = pin_report(spec, built)
            if problems and args.write:
                text = MODELS_FILE.read_text(encoding="utf-8")
                MODELS_FILE.write_text(rewrite_pack_pins(text, spec.model_id, built.model_json.sha256, built.manifest.sha256), encoding="utf-8")
                print(f"rewrote the pins of {spec.model_id}")
            elif problems:
                raise PackError("the build is not the pinned one: " + "; ".join(problems))
            else:
                print(f"{spec.model_id} matches its pins")
        elif args.command == "publish-sources":
            username, password = _registry_account()
            for result in publish_sources(spec, pins.source, work, lambda reference: Registry(reference, username, password)):
                _write_output(result)
        else:
            built = read_built(spec, args.out)
            problems = pin_report(spec, built)
            if problems:
                raise PackError("refusing to publish a build that is not the pinned one: " + "; ".join(problems))
            username, password = _registry_account()
            reference = f"{args.registry or pins.registry}/{spec.model_id}"
            _write_output(publish(spec, built, Registry(reference, username, password)))
    except PackError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
