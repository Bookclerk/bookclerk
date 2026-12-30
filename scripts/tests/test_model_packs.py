#!/usr/bin/env python3
"""Model pack builder: pins, pack layout, tokenizer conversion and publishing.

Covers the parts of ``scripts/model_packs.py`` that need only the standard
library. The parts that need ONNX, the tokenizer converter and the plugin
(`build` and `check`) run in the ``Model packs`` workflow against the real
models.

The registry's token reply, upload address and blob redirect are an
untrusted-input boundary: the token goes into a request header, the upload
address is where the token is sent next and the redirect is opened next. Every input in ``model_packs_corpus`` and every mutation
of one must give the answer of an oracle that checks characters one by one
instead of using the readers' expressions.

The layout fixtures under ``crates/bookclerk-model-pack/tests/fixtures`` are
shared with that crate's ``builder_fixture`` test: this test checks the
builder writes exactly those bytes, the Rust test that the plugin's readers
accept them. ``UPDATE_MODEL_PACK_FIXTURES=1`` rewrites them.
"""

from __future__ import annotations

import email.message
import hashlib
import http.client
import importlib.util
import io
import json
import os
import random
import struct
import sys
import tempfile
import unittest
import unittest.mock as mock
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "model_packs_corpus"
FIXTURES = ROOT / "crates" / "bookclerk-model-pack" / "tests" / "fixtures"


def _load(name: str, path: Path) -> Any:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


mp = _load("model_packs", ROOT / "scripts" / "model_packs.py")

HEX_A = "a" * 64
HEX_B = "b" * 64
REVISION = "c" * 40


def source(path: str = "onnx/model.onnx", size: int = 5, digest: str = HEX_A) -> dict[str, Any]:
    """One upstream file entry of a pins document."""
    return {"repository": "owner/name", "revision": REVISION, "path": path, "bytes": size, "sha256": digest}


def registry_source(registry: str = "registry.example/owner/models/tiny-weights") -> dict[str, Any]:
    """One upstream file entry that names a registry blob."""
    return {"registry": registry, "path": "model.onnx", "bytes": 5, "sha256": HEX_A}


def pins_document() -> dict[str, Any]:
    """A small valid pins document."""
    return {
        "source": "https://github.com/example/repo",
        "registry": "registry.example/owner/models",
        "models": {
            "tiny": {
                "license": "MIT",
                "summary": "A model for tests.",
                "graph": source(),
                "tokenizer": source("tokenizer.json"),
                "dimensions": 4,
                "max_tokens": 16,
                "pooling": "mean",
                "output": "last_hidden_state",
                "query_prefix": "Query: ",
                "document_prefix": "",
                "literal_pieces": "added",
                "full_precision": ["/layers.0/MatMul"],
                "pack": {"model_json_sha256": HEX_A, "manifest_sha256": HEX_B},
            }
        },
    }


def speech_entry() -> dict[str, Any]:
    """A small valid speech model entry of a pins document."""
    return {
        "kind": "speech",
        "license": "CC-BY-4.0",
        "summary": "A model for tests.",
        "encoder": source("encoder-model.onnx", 7),
        "decoder": source("decoder-model.onnx", 7),
        "vocabulary": source("vocab.txt", 30),
        "features_graph": source("features.onnx"),
        "recordings": [source("wavs/en.wav"), source("wavs/de.wav")],
        "languages": ["de", "en"],
        "max_audio_ms": 60000,
        "word_times": True,
        "features": {"mel_bins": 4, "fft_samples": 256, "window_samples": 200, "hop_samples": 160, "preemphasis_milli": 970},
        "encoder_io": {"features_input": "audio_signal", "length_input": "length", "output": "outputs", "width": 3, "stride": 2},
        "decoder_io": {
            "frame_input": "encoder_outputs",
            "token_input": "targets",
            "token_length_input": "target_length",
            "state_inputs": ["input_states_1", "input_states_2"],
            "output": "outputs",
            "state_outputs": ["output_states_1", "output_states_2"],
            "state_layers": 1,
            "state_width": 2,
            "durations": [0, 1, 2],
            "max_symbols_per_frame": 4,
        },
        "pack": {"model_json_sha256": HEX_A, "manifest_sha256": HEX_B},
    }


def speech_document() -> dict[str, Any]:
    """`pins_document` with a speech model, `heard`, beside `tiny`."""
    document = pins_document()
    document["models"]["heard"] = speech_entry()
    return document


def speech_spec() -> Any:
    """The speech model of `speech_document`."""
    return mp.parse_pins(json.dumps(speech_document())).models["heard"]


def whisper_entry() -> dict[str, Any]:
    """A small valid Whisper model entry of a pins document."""
    return {
        "kind": "speech",
        "architecture": "whisper",
        "license": "MIT",
        "summary": "A model for tests.",
        "encoder": source("onnx/encoder_model.onnx", 7),
        "encoder_data": source("onnx/encoder_model.onnx_data", 7),
        "decoder": source("onnx/decoder_model.onnx", 7),
        "decoder_with_past": source("onnx/decoder_with_past_model.onnx", 7),
        "tokenizer": source("tokenizer.json", 30),
        "generation_config": source("generation_config.json", 30),
        "recordings": [source("wavs/en.wav"), source("wavs/de.wav")],
        "max_audio_ms": 30000,
        "word_times": True,
        "shape": {"mel_bins": 4, "width": 8, "layers": 2, "decoder_heads": 2, "max_tokens": 32},
        "alignment_heads": [[0, 1], [1, 0]],
        "hints": ["Ada Lovelace"],
        "pack": {"model_json_sha256": HEX_A, "manifest_sha256": HEX_B},
    }


def whisper_document() -> dict[str, Any]:
    """`pins_document` with a Whisper model, `whisp`, beside `tiny`."""
    document = pins_document()
    document["models"]["whisp"] = whisper_entry()
    return document


def whisper_spec() -> Any:
    """The Whisper model of `whisper_document`."""
    return mp.parse_pins(json.dumps(whisper_document())).models["whisp"]


def whisper_tokenizer() -> dict[str, Any]:
    """A byte-level tokenizer as a Whisper model publishes it: six pieces and five control tokens."""
    return {
        "model": {"type": "BPE", "vocab": {"a": 0, "b": 1, "ab": 2, "\u0120a": 3, "\u00c3": 4, "\u0142": 5}},
        "pre_tokenizer": {"type": "ByteLevel"},
        "added_tokens": [{"id": 6 + index, "content": name} for index, name in enumerate(("<|endoftext|>", "<|startoftranscript|>", "<|de|>", "<|en|>", "<|transcribe|>", "<|startofprev|>", "<|notimestamps|>", "<|0.00|>"))],
    }


def whisper_generation() -> dict[str, Any]:
    """Decoding settings that fit `whisper_tokenizer`."""
    return {
        "eos_token_id": 6,
        "decoder_start_token_id": 7,
        "lang_to_id": {"<|en|>": 9, "<|de|>": 8},
        "task_to_id": {"transcribe": 10, "translate": 99},
        "prev_sot_token_id": 11,
        "no_timestamps_token_id": 12,
        "suppress_tokens": [5, 1, 11],
        "begin_suppress_tokens": [6, 3],
    }


#: A piece list as a speech model publishes it, the blank piece last.
VOCABULARY = "<unk> 0\n\u2581a 1\nb 2\n\u2581c 3\n. 4\n<blk> 5\n"


def tiny_spec() -> Any:
    """The model of `pins_document`."""
    return mp.parse_pins(json.dumps(pins_document())).models["tiny"]


def tokenizer_json(pre_tokenizer: dict[str, Any] | None = None) -> dict[str, Any]:
    """A small byte-fallback BPE `tokenizer.json`."""
    vocab = ["<pad>", "<eos>", "<bos>", "<unk>", "\n", "<unused0>", "<0x41>", "\t", "▁", "a", "b", "ab", "▁ab", "abab"]
    return {
        "added_tokens": [
            {"id": 0, "content": "<pad>", "special": True},
            {"id": 1, "content": "<eos>", "special": True},
            {"id": 2, "content": "<bos>", "special": True},
            {"id": 3, "content": "<unk>", "special": True},
            {"id": 4, "content": "\n", "special": False},
            {"id": 5, "content": "<unused0>", "special": False},
        ],
        "pre_tokenizer": pre_tokenizer or {"type": "Metaspace", "replacement": "▁", "prepend_scheme": "always", "split": False},
        "post_processor": {
            "type": "TemplateProcessing",
            "single": [
                {"SpecialToken": {"id": "<bos>", "type_id": 0}},
                {"Sequence": {"id": "A", "type_id": 0}},
                {"SpecialToken": {"id": "<eos>", "type_id": 0}},
            ],
        },
        "model": {
            "type": "BPE",
            "unk_token": "<unk>",
            "byte_fallback": True,
            "vocab": {piece: index for index, piece in enumerate(vocab)},
            "merges": ["a b", ["▁", "ab"], "ab ab", "a b"],
        },
    }


class PinsTest(unittest.TestCase):
    def test_the_committed_pins_parse(self) -> None:
        pins = mp.parse_pins(mp.MODELS_FILE.read_text(encoding="utf-8"))
        self.assertEqual(sorted(pins.models), ["bookclerk-a8m-1", "parakeet-tdt-v3", "whisper-large-v3-turbo"])
        self.assertEqual(pins.registry, pins.registry.lower())
        self.assertEqual({spec.model_id: (spec.kind, spec.license) for spec in pins.models.values()}, {"bookclerk-a8m-1": ("embedding", "MIT"), "parakeet-tdt-v3": ("speech", "CC-BY-4.0"), "whisper-large-v3-turbo": ("speech", "MIT")})
        for spec in pins.models.values():
            for pin in spec.sources():
                if pin.registry:
                    self.assertTrue(pin.registry.startswith(f"{pins.registry}/"))
                    self.assertEqual(pin.url, f"https://ghcr.io/v2/bookclerk/models/bookclerk-a8m-1-weights/blobs/sha256:{pin.pin.sha256}")
                else:
                    self.assertTrue(pin.url.startswith(f"https://huggingface.co/{pin.repository}/resolve/{pin.revision}/"))
        self.assertEqual(len(pins.models["bookclerk-a8m-1"].sources()), 2)

    def test_rewriting_the_committed_pins_with_their_own_digests_changes_nothing(self) -> None:
        text = mp.MODELS_FILE.read_text(encoding="utf-8")
        for model_id, spec in mp.parse_pins(text).models.items():
            with self.subTest(model=model_id):
                self.assertEqual(mp.rewrite_pack_pins(text, model_id, spec.model_json_sha256, spec.manifest_sha256), text)

    def test_rewriting_changes_one_models_digests(self) -> None:
        for text in (json.dumps(speech_document()), json.dumps(speech_document(), indent=2)):
            for model_id, other in (("tiny", "heard"), ("heard", "tiny")):
                with self.subTest(model=model_id, length=len(text)):
                    rewritten = mp.rewrite_pack_pins(text, model_id, "c" * 64, "d" * 64)
                    models = mp.parse_pins(rewritten).models
                    self.assertEqual((models[model_id].model_json_sha256, models[model_id].manifest_sha256), ("c" * 64, "d" * 64))
                    self.assertEqual((models[other].model_json_sha256, models[other].manifest_sha256), (HEX_A, HEX_B))
                    # Nothing but the two digests moved.
                    self.assertEqual(len(rewritten), len(text))
                    self.assertEqual(sum(a != b for a, b in zip(rewritten, text)), 128)
        text = json.dumps(pins_document())
        with self.assertRaises(mp.PackError):
            mp.rewrite_pack_pins(text, "other", HEX_B, HEX_A)
        for broken in (text.replace('"pack"', '"pick"'), text.replace("manifest_sha256", "manifest")):
            with self.subTest(broken=broken[-80:]), self.assertRaises(mp.PackError):
                mp.rewrite_pack_pins(broken, "tiny", HEX_B, HEX_A)

    def test_a_summary_is_one_line_that_fits_the_package_page(self) -> None:
        def parsed(summary: Any) -> Any:
            document = pins_document()
            document["models"]["tiny"]["summary"] = summary
            return mp.parse_pins(json.dumps(document)).models["tiny"]

        room = mp.MAX_DESCRIPTION_CHARS - len(mp.pack_description(parsed("x"))) + 1
        self.assertEqual(len(mp.pack_description(parsed("x" * room))), 512)
        for summary in (None, "", " ", 7, "two\nlines", "bell\a", "x" * (room + 1)):
            with self.subTest(summary=summary), self.assertRaisesRegex(mp.PackError, "summary"):
                parsed(summary)

    def test_a_speech_model_lists_what_it_fetches(self) -> None:
        spec = speech_spec()
        self.assertEqual((spec.kind, tiny_spec().kind), ("speech", "embedding"))
        self.assertEqual([pin.local_name for pin in spec.sources()], ["encoder-model.onnx", "decoder-model.onnx", "vocab.txt", "features.onnx", "en.wav", "de.wav"])
        self.assertEqual((spec.upstream, tiny_spec().upstream), (spec.encoder, tiny_spec().graph))
        digest = spec.sources_digest()
        document = speech_document()
        document["models"]["heard"]["recordings"][1]["sha256"] = HEX_B
        self.assertNotEqual(mp.parse_pins(json.dumps(document)).models["heard"].sources_digest(), digest)
        document = speech_document()
        document["models"]["heard"]["max_audio_ms"] = 30000
        self.assertEqual(mp.parse_pins(json.dumps(document)).models["heard"].sources_digest(), digest)

    def test_malformed_speech_pins_are_refused(self) -> None:
        def broken(change: Any) -> str:
            document = speech_document()
            change(document["models"]["heard"])
            return json.dumps(document)

        cases = [
            broken(lambda m: m.update(kind="vision")),
            broken(lambda m: m.update(license=None)),
            broken(lambda m: m.update(pack=[])),
            broken(lambda m: m.update(encoder="x")),
            broken(lambda m: m.update(features_graph=None)),
            broken(lambda m: m.update(recordings=[])),
            broken(lambda m: m.update(recordings=["x"])),
            broken(lambda m: m.update(recordings=[source("a/en.wav"), source("b/en.wav")])),
            broken(lambda m: m.update(languages=[])),
            broken(lambda m: m.update(languages=["en", "de"])),
            broken(lambda m: m.update(languages=["en", "en"])),
            broken(lambda m: m.update(languages=["en", 1])),
            broken(lambda m: m.update(max_audio_ms=0)),
            broken(lambda m: m.update(word_times=1)),
            broken(lambda m: m.update(features=[])),
            broken(lambda m: m["features"].update(extra=1)),
            broken(lambda m: m["features"].update(mel_bins=True)),
            broken(lambda m: m["encoder_io"].pop("stride")),
            broken(lambda m: m["encoder_io"].update(output="")),
            broken(lambda m: m["encoder_io"].update(width=0)),
            broken(lambda m: m["decoder_io"].update(state_inputs=["a"])),
            broken(lambda m: m["decoder_io"].update(state_outputs=["a", 1])),
            broken(lambda m: m["decoder_io"].update(durations=[])),
            broken(lambda m: m["decoder_io"].update(durations=[0, -1])),
            broken(lambda m: m["decoder_io"].update(durations=[0, True])),
            broken(lambda m: m["decoder_io"].update(durations="01")),
        ]
        for text in cases:
            with self.subTest(text=text[-200:]), self.assertRaises(mp.PackError):
                mp.parse_pins(text)

    def test_a_source_may_be_a_registry_blob(self) -> None:
        document = pins_document()
        document["models"]["tiny"]["graph"] = registry_source()
        spec = mp.parse_pins(json.dumps(document)).models["tiny"]
        self.assertEqual(spec.graph, mp.SourcePin("", "", "model.onnx", mp.FilePin(5, HEX_A), "registry.example/owner/models/tiny-weights"))
        self.assertEqual(spec.graph.url, f"https://registry.example/v2/owner/models/tiny-weights/blobs/sha256:{HEX_A}")
        self.assertEqual(spec.graph.page, f"registry.example/owner/models/tiny-weights@sha256:{HEX_A}")
        self.assertEqual(spec.graph.local_name, "model.onnx")
        # The tokenizer still comes from the published repository.
        self.assertEqual(spec.tokenizer.page, f"https://huggingface.co/owner/name/tree/{REVISION}")
        # Where a file comes from is part of what `fetch` downloads.
        self.assertNotEqual(spec.sources_digest(), tiny_spec().sources_digest())
        other = pins_document()
        other["models"]["tiny"]["graph"] = registry_source(registry="registry.example/owner/models/other")
        self.assertNotEqual(mp.parse_pins(json.dumps(other)).models["tiny"].sources_digest(), spec.sources_digest())
        manifest = json.loads(mp.oci_manifest(spec, "https://github.com/example/repo", [("model.json", mp.sha256_bytes(b"{}"))]))
        self.assertEqual(
            manifest["annotations"]["org.opencontainers.image.description"],
            f"A model for tests. Built from registry.example/owner/models/tiny-weights@sha256:{HEX_A}",
        )

    def test_malformed_registry_sources_are_refused(self) -> None:
        def broken(change: Any) -> str:
            document = pins_document()
            entry = registry_source()
            change(entry)
            document["models"]["tiny"]["graph"] = entry
            return json.dumps(document)

        cases = [
            broken(lambda e: e.update(registry="registry.example")),
            broken(lambda e: e.update(registry="https://registry.example/a")),
            broken(lambda e: e.update(registry="registry.example/Owner/x")),
            broken(lambda e: e.update(registry="registry.example/a/../b")),
            broken(lambda e: e.update(registry="registry.example/a b")),
            broken(lambda e: e.update(registry=7)),
            broken(lambda e: e.update(registry="")),
            broken(lambda e: e.update(repository="owner/name")),
            broken(lambda e: e.update(revision=REVISION)),
            broken(lambda e: e.update(path="/model.onnx")),
            broken(lambda e: e.update(path="a/../model.onnx")),
            broken(lambda e: e.update(bytes=0)),
            broken(lambda e: e.update(sha256="xyz")),
        ]
        for text in cases:
            with self.subTest(text=text[:120]), self.assertRaises(mp.PackError):
                mp.parse_pins(text)

    def test_the_sources_digest_follows_the_upstream_pins_only(self) -> None:
        base = pins_document()
        digest = mp.parse_pins(json.dumps(base)).models["tiny"].sources_digest()
        self.assertRegex(digest, r"\A[0-9a-f]{64}\Z")

        def changed(change: Any) -> str:
            document = pins_document()
            change(document["models"]["tiny"])
            return mp.parse_pins(json.dumps(document)).models["tiny"].sources_digest()

        # The pack's own digests and the model's settings leave it alone...
        self.assertEqual(changed(lambda m: m["pack"].update(manifest_sha256=HEX_B)), digest)
        self.assertEqual(changed(lambda m: m.update(dimensions=m["dimensions"] + 1)), digest)
        # ...while anything fetch downloads moves it.
        for field, value in (("revision", "b" * 40), ("path", "onnx/other.onnx"), ("bytes", 7), ("sha256", HEX_B)):
            with self.subTest(field=field):
                self.assertNotEqual(changed(lambda m, field=field, value=value: m["graph"].update({field: value})), digest)
        self.assertNotEqual(changed(lambda m: m["tokenizer"].update(sha256=HEX_B)), digest)

    def test_malformed_pins_are_refused(self) -> None:
        def broken(change: Any) -> str:
            document = pins_document()
            change(document)
            return json.dumps(document)

        model = lambda d: d["models"]["tiny"]  # noqa: E731
        cases = [
            "not json",
            "[]",
            json.dumps({"models": []}),
            broken(lambda d: d.update(source="http://example")),
            broken(lambda d: d.update(registry="https://registry.example/x")),
            broken(lambda d: d.update(registry="nohost")),
            broken(lambda d: d.update(models={})),
            broken(lambda d: d["models"].update({"Bad Id": model(d)})),
            broken(lambda d: d["models"].update(tiny=[])),
            broken(lambda d: model(d).update(graph="x")),
            broken(lambda d: model(d).update(license=1)),
            broken(lambda d: model(d).update(dimensions=0)),
            broken(lambda d: model(d).update(max_tokens=True)),
            broken(lambda d: model(d).update(pooling="max")),
            broken(lambda d: model(d).update(literal_pieces="some")),
            broken(lambda d: model(d).update(pack=None)),
            broken(lambda d: model(d)["pack"].update(manifest_sha256="A" * 64)),
            broken(lambda d: model(d).update(full_precision="/layers.0/MatMul")),
            broken(lambda d: model(d).update(full_precision=[""])),
            broken(lambda d: model(d).update(graph=source("other/tokenizer.json"))),
            broken(lambda d: model(d)["graph"].update(repository="a/b/c")),
            broken(lambda d: model(d)["graph"].update(repository="../b")),
            broken(lambda d: model(d)["graph"].update(revision="main")),
            broken(lambda d: model(d)["graph"].update(path="/etc/passwd")),
            broken(lambda d: model(d)["graph"].update(path="a/../b")),
            broken(lambda d: model(d)["graph"].update(bytes=0)),
            broken(lambda d: model(d)["graph"].update(bytes=True)),
            broken(lambda d: model(d)["graph"].update(sha256="xyz")),
        ]
        for text in cases:
            with self.subTest(text=text[:60]), self.assertRaises(mp.PackError):
                mp.parse_pins(text)


class FetchTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)
        self.body = b"hello"
        digest = hashlib.sha256(self.body).hexdigest()
        self.pin = mp.SourcePin("owner/name", REVISION, "onnx/a file.onnx", mp.FilePin(len(self.body), digest))

    def test_a_matching_download_is_kept_and_reused(self) -> None:
        opened: list[str] = []

        def opener(url: str) -> io.BytesIO:
            opened.append(url)
            return io.BytesIO(self.body)

        path = mp.fetch(self.pin, self.dir / "work", opener)
        self.assertEqual(path.read_bytes(), self.body)
        self.assertEqual(path.name, "a file.onnx")
        self.assertEqual(opened, [f"https://huggingface.co/owner/name/resolve/{REVISION}/onnx/a%20file.onnx"])
        self.assertEqual(mp.fetch(self.pin, self.dir / "work", opener), path)
        self.assertEqual(len(opened), 1)

    def test_a_download_that_differs_is_removed(self) -> None:
        for body in (b"hellp", b"hell", b"hello and more"):
            with self.subTest(body=body), self.assertRaises(mp.PackError):
                mp.fetch(self.pin, self.dir, lambda _url, body=body: io.BytesIO(body))
            self.assertEqual(list(self.dir.iterdir()), [])

    def test_a_download_that_breaks_off_leaves_nothing(self) -> None:
        class Broken(io.BytesIO):
            def read(self, *_args: object) -> bytes:
                raise OSError("connection reset")

        with self.assertRaises(OSError):
            mp.fetch(self.pin, self.dir, lambda _url: Broken())
        self.assertEqual(list(self.dir.iterdir()), [])

    def test_a_failed_fetch_leaves_another_fetch_alone(self) -> None:
        # Two fetches of one file never share a temporary name: one failing
        # must not touch what another is writing.
        other = self.dir / "a file.onnx.part"
        other.write_bytes(b"someone else's")
        with self.assertRaises(mp.PackError):
            mp.fetch(self.pin, self.dir, lambda _url: io.BytesIO(b"hellp"))
        self.assertEqual({path.name: path.read_bytes() for path in self.dir.iterdir()}, {other.name: b"someone else's"})

    def test_a_stale_copy_is_downloaded_again(self) -> None:
        (self.dir / "a file.onnx").write_bytes(b"old")
        self.assertEqual(mp.fetch(self.pin, self.dir, lambda _url: io.BytesIO(self.body)).read_bytes(), self.body)


    def test_a_transient_failure_is_tried_again_after_a_wait(self) -> None:
        failures: list[BaseException] = [
            urllib.error.HTTPError("https://x", 502, "Bad Gateway", email.message.Message(), None),
            ConnectionResetError("reset"),
            http.client.IncompleteRead(b"he"),
        ]
        waits: list[float] = []

        def opener(_url: str) -> io.BytesIO:
            if failures:
                raise failures.pop(0)
            return io.BytesIO(self.body)

        path = mp.fetch(self.pin, self.dir, opener, backoff=(1, 2, 3), sleep=waits.append)
        self.assertEqual(path.read_bytes(), self.body)
        self.assertEqual(waits, [1, 2, 3])
        self.assertEqual([p.name for p in self.dir.iterdir()], ["a file.onnx"])

    def test_the_last_transient_failure_is_raised_once_the_waits_run_out(self) -> None:
        waits: list[float] = []

        def opener(_url: str) -> io.BytesIO:
            raise urllib.error.HTTPError("https://x", 503, "Unavailable", email.message.Message(), None)

        with self.assertRaises(urllib.error.HTTPError):
            mp.fetch(self.pin, self.dir, opener, backoff=(1, 2), sleep=waits.append)
        self.assertEqual(waits, [1, 2])
        self.assertEqual(list(self.dir.iterdir()), [])

    def test_an_answer_a_retry_would_not_change_is_not_retried(self) -> None:
        for error in (
            urllib.error.HTTPError("https://x", 404, "Not Found", email.message.Message(), None),
            OSError("disk full"),
        ):
            waits: list[float] = []
            with self.subTest(error=error), self.assertRaises(OSError):
                mp.fetch(self.pin, self.dir, lambda _url, error=error: (_ for _ in ()).throw(error), backoff=(1,), sleep=waits.append)
            self.assertEqual(waits, [])

    def test_a_reply_shorter_than_its_content_length_is_retried(self) -> None:
        # A real `http.client` reply whose connection closes after two of
        # its five declared bytes: `read` returns the short body without
        # raising, so the length left unread is what marks it as cut short.
        class Socket:
            def __init__(self, raw: bytes) -> None:
                self.raw = raw

            def makefile(self, *_args: object, **_kwargs: object) -> io.BytesIO:
                return io.BytesIO(self.raw)

        def reply(body: bytes) -> http.client.HTTPResponse:
            raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n" + body
            response = http.client.HTTPResponse(Socket(raw))  # type: ignore[arg-type]
            response.begin()
            return response

        bodies = [b"he", self.body]
        waits: list[float] = []
        path = mp.fetch(self.pin, self.dir, lambda _url: reply(bodies.pop(0)), backoff=(1,), sleep=waits.append)
        self.assertEqual((path.read_bytes(), waits), (self.body, [1]))

        # A complete reply of the declared length that is not the pinned
        # file is still a mismatch, never retried.
        path.unlink()
        waits.clear()
        with self.assertRaises(mp.PackError):
            mp.fetch(self.pin, self.dir, lambda _url: reply(b"hellp"), backoff=(1,), sleep=waits.append)
        self.assertEqual(waits, [])

    def test_a_mismatch_is_never_retried(self) -> None:
        waits: list[float] = []
        with self.assertRaises(mp.PackError):
            mp.fetch(self.pin, self.dir, lambda _url: io.BytesIO(b"hellp"), backoff=(1, 2), sleep=waits.append)
        self.assertEqual(waits, [])

    def test_a_restored_copy_that_matches_is_used_without_a_download(self) -> None:
        # What the workflow's cache of upstream files relies on: a copy put
        # there by anyone is measured, and kept only when it is the pinned one.
        (self.dir / "a file.onnx").write_bytes(self.body)

        def opener(_url: str) -> io.BytesIO:
            raise AssertionError("must not download")

        self.assertEqual(mp.fetch(self.pin, self.dir, opener).read_bytes(), self.body)

    def test_only_transport_failures_count_as_transient(self) -> None:
        message = email.message.Message()
        for code in (408, 429, 500, 502, 503, 504, 520, 599):
            self.assertTrue(mp.is_transient(urllib.error.HTTPError("https://x", code, "", message, None)), code)
        for code in (400, 401, 403, 404, 410, 600):
            self.assertFalse(mp.is_transient(urllib.error.HTTPError("https://x", code, "", message, None)), code)
        self.assertTrue(mp.is_transient(urllib.error.URLError("no route")))
        self.assertTrue(mp.is_transient(TimeoutError()))
        self.assertFalse(mp.is_transient(OSError("disk full")))
        self.assertFalse(mp.is_transient(mp.PackError("mismatch")))

class RegistryBlobTest(unittest.TestCase):
    """A pinned file that is a blob of a public registry repository."""

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)
        self.body = b"hello"
        self.digest = hashlib.sha256(self.body).hexdigest()
        self.pin = mp.SourcePin("", "", "model.onnx", mp.FilePin(len(self.body), self.digest), "registry.example/owner/models/tiny-weights")
        self.blob_url = f"https://registry.example/v2/owner/models/tiny-weights/blobs/sha256:{self.digest}"
        self.token_requests: list[urllib.request.Request] = []
        self.blob_requests: list[urllib.request.Request] = []
        self.followed: list[str] = []

    def transport(self, request: urllib.request.Request) -> tuple[int, dict[str, str], bytes]:
        self.token_requests.append(request)
        return 200, {}, b'{"token":"anonymous.pull-token"}'

    def redirecting(self, location: str | None, status: int = 307) -> Any:
        def send(request: urllib.request.Request) -> io.BytesIO:
            self.blob_requests.append(request)
            headers = email.message.Message()
            if location is not None:
                headers["Location"] = location
            raise urllib.error.HTTPError(request.full_url, status, "redirect", headers, None)

        return send

    def follow(self, url: str) -> io.BytesIO:
        self.followed.append(url)
        return io.BytesIO(self.body)

    def test_the_blob_is_asked_for_with_a_pull_token_and_the_redirect_opened_without_it(self) -> None:
        stored = "https://storage.example/blobs/abc?sig=x%2Fy"
        reply = mp.open_registry_blob(self.pin, self.transport, self.redirecting(stored), self.follow)
        self.assertEqual(reply.read(), self.body)
        [token_request] = self.token_requests
        self.assertEqual(token_request.full_url, "https://registry.example/token?service=registry.example&scope=repository:owner/models/tiny-weights:pull")
        self.assertIsNone(token_request.get_header("Authorization"))
        [blob_request] = self.blob_requests
        self.assertEqual(blob_request.full_url, self.blob_url)
        self.assertEqual(blob_request.get_header("Authorization"), "Bearer anonymous.pull-token")
        # The address the registry named is opened as a bare address: the
        # token stays with the registry.
        self.assertEqual(self.followed, [stored])

    def test_a_blob_the_registry_serves_itself_is_read_from_its_reply(self) -> None:
        def send(request: urllib.request.Request) -> io.BytesIO:
            self.blob_requests.append(request)
            return io.BytesIO(self.body)

        self.assertEqual(mp.open_registry_blob(self.pin, self.transport, send, self.follow).read(), self.body)
        self.assertEqual(self.followed, [])

    def test_every_redirect_status_is_followed_and_no_other(self) -> None:
        for status in (301, 302, 303, 307, 308):
            with self.subTest(status=status):
                reply = mp.open_registry_blob(self.pin, self.transport, self.redirecting("https://storage.example/b", status), self.follow)
                self.assertEqual(reply.read(), self.body)
        self.followed.clear()
        for status in (300, 304, 401, 404, 500):
            with self.subTest(status=status), self.assertRaises(urllib.error.HTTPError) as raised:
                mp.open_registry_blob(self.pin, self.transport, self.redirecting("https://storage.example/b", status), self.follow)
            self.assertEqual(raised.exception.code, status)
        self.assertEqual(self.followed, [])

    def test_a_redirect_this_client_will_not_use_is_refused(self) -> None:
        for location in (None, "", "http://storage.example/b", "/v2/blobs/b", "https://user@storage.example/b", "https://storage.example/b\r\nX: 1"):
            with self.subTest(location=location), self.assertRaises(mp.PackError):
                mp.open_registry_blob(self.pin, self.transport, self.redirecting(location), self.follow)
        self.assertEqual(self.followed, [])

    def test_a_refused_or_unusable_token_opens_nothing(self) -> None:
        def refused(_request: urllib.request.Request) -> tuple[int, dict[str, str], bytes]:
            return 503, {}, b""

        with self.assertRaises(urllib.error.HTTPError) as raised:
            mp.open_registry_blob(self.pin, refused, self.redirecting("https://storage.example/b"), self.follow)
        self.assertEqual(raised.exception.code, 503)
        # A registry that is briefly down is tried again; one that says no is not.
        self.assertTrue(mp.is_transient(raised.exception))

        def denied(_request: urllib.request.Request) -> tuple[int, dict[str, str], bytes]:
            return 401, {}, b""

        with self.assertRaises(urllib.error.HTTPError) as raised:
            mp.open_registry_blob(self.pin, denied, self.redirecting("https://storage.example/b"), self.follow)
        self.assertFalse(mp.is_transient(raised.exception))

        def garbled(_request: urllib.request.Request) -> tuple[int, dict[str, str], bytes]:
            return 200, {}, b'{"token":"two words"}'

        with self.assertRaises(mp.PackError):
            mp.open_registry_blob(self.pin, garbled, self.redirecting("https://storage.example/b"), self.follow)
        self.assertEqual((self.blob_requests, self.followed), ([], []))

    def test_fetch_measures_a_registry_blob_against_its_pin(self) -> None:
        opened: list[str] = []

        def opener(url: str) -> io.BytesIO:
            opened.append(url)
            return io.BytesIO(self.body)

        path = mp.fetch(self.pin, self.dir, opener)
        self.assertEqual((path.name, path.read_bytes()), ("model.onnx", self.body))
        self.assertEqual(opened, [self.blob_url])
        other = mp.SourcePin("", "", "model.onnx", mp.FilePin(5, HEX_A), self.pin.registry)
        with self.assertRaises(mp.PackError):
            mp.fetch(other, self.dir / "other", opener)


class LayoutTest(unittest.TestCase):
    def test_a_row_pack_is_magic_count_width_ids_digests_rows(self) -> None:
        content = bytes(range(12))
        head, rows = mp.encode_rows([2, 5, 9], content, 4)
        self.assertEqual(head[:8], b"BCROWS2\0")
        self.assertEqual(struct.unpack_from("<II", head, 8), (3, 4))
        self.assertEqual(struct.unpack_from("<3I", head, 16), (2, 5, 9))
        self.assertEqual(head[28:], hashlib.sha256(content).digest())
        self.assertEqual(rows, content)

    def test_a_row_pack_lists_a_digest_for_each_block_of_whole_rows(self) -> None:
        # Two rows of 1,500 bytes fit in a block of 4,096; a row of 5,000
        # bytes is a block of its own.
        for width, count, blocks in ((1500, 5, [3000, 3000, 1500]), (5000, 2, [5000, 5000]), (4096, 1, [4096]), (7, 0, [])):
            content = random.Random(width).randbytes(width * count)
            head, rows = mp.encode_rows(range(count), content, width)
            digests, at = b"", 0
            for size in blocks:
                digests += hashlib.sha256(content[at : at + size]).digest()
                at += size
            with self.subTest(width=width):
                self.assertEqual(head[16 + 4 * count :], digests)
                self.assertEqual(rows, content)

    def test_row_packs_refuse_bad_input(self) -> None:
        for ids, rows, width in (([1, 1], b"abcd", 2), ([2, 1], b"abcd", 2), ([-1, 0], b"abcd", 2), ([1], b"abc", 2), ([1], b"", 0)):
            with self.subTest(ids=ids), self.assertRaises(mp.PackError):
                mp.encode_rows(ids, rows, width)

    def fixture_pack(self) -> tuple[bytes, bytes]:
        """The model description and row pack the shared fixtures hold."""
        head, content = mp.encode_rows(range(6), bytes(range(6 * 6)), 6)
        rows = head + content
        files = {
            mp.GRAPH_NAME: mp.sha256_bytes(b"graph"),
            mp.TOKENIZER_NAME: mp.sha256_bytes(b"tokenizer"),
            mp.BASE_ROWS_NAME: mp.sha256_bytes(rows),
        }
        tables = [mp.TableInfo("embeddings.weight", "i8", 2), mp.TableInfo("embeddings.scale", "f32", 1)]
        framing = mp.Framing(("\n", "<br>"), ("<bos>",), ("<eos>",))
        return mp.pack_manifest(tiny_spec(), files, mp.sha256_bytes(head).sha256, tables, framing), rows

    def test_the_builder_writes_the_shared_fixtures(self) -> None:
        manifest, rows = self.fixture_pack()
        expected = {"builder-model.json": manifest, "builder-base.rows": rows}
        if os.environ.get("UPDATE_MODEL_PACK_FIXTURES"):
            FIXTURES.mkdir(parents=True, exist_ok=True)
            for name, data in expected.items():
                (FIXTURES / name).write_bytes(data)
        for name, data in expected.items():
            with self.subTest(name=name):
                self.assertEqual((FIXTURES / name).read_bytes(), data, "run with UPDATE_MODEL_PACK_FIXTURES=1")

    def test_the_model_description_lists_every_file(self) -> None:
        manifest, rows = self.fixture_pack()
        document = json.loads(manifest)
        self.assertEqual(document["format"], 2)
        self.assertEqual(document["model_id"], "tiny")
        self.assertEqual(document["languages"], {})
        self.assertEqual(document["tokenizer"]["query_prefix"], "Query: ")
        self.assertEqual(document["tokenizer"]["literal_pieces"], ["\n", "<br>"])
        self.assertEqual(
            document["base_rows"],
            {
                "pack": {"file": "base.rows", "bytes": len(rows), "sha256": hashlib.sha256(rows).hexdigest()},
                "head_sha256": hashlib.sha256(rows[:-36]).hexdigest(),
            },
        )
        self.assertEqual([table["width"] for table in document["tables"]], [2, 1])
        with self.assertRaises(mp.PackError):
            mp.file_entry("../escape", mp.sha256_bytes(b""))

    def test_the_oci_manifest_names_each_file_and_has_no_time_stamp(self) -> None:
        files = [("model.json", mp.sha256_bytes(b"m")), ("core.onnx", mp.sha256_bytes(b"graph"))]
        manifest = mp.oci_manifest(tiny_spec(), "https://github.com/example/repo", files)
        self.assertEqual(manifest, mp.oci_manifest(tiny_spec(), "https://github.com/example/repo", files))
        document = json.loads(manifest)
        self.assertEqual(document["artifactType"], "application/vnd.bookclerk.model-pack.v1")
        self.assertEqual(
            document["config"],
            {
                "mediaType": "application/vnd.oci.empty.v1+json",
                "digest": "sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
                "size": 2,
            },
        )
        self.assertEqual([layer["annotations"]["org.opencontainers.image.title"] for layer in document["layers"]], ["model.json", "core.onnx"])
        self.assertEqual(document["layers"][1]["digest"], "sha256:" + hashlib.sha256(b"graph").hexdigest())
        self.assertEqual(document["annotations"]["org.opencontainers.image.source"], "https://github.com/example/repo")
        self.assertIn(REVISION, document["annotations"]["org.opencontainers.image.description"])
        self.assertNotIn("created", manifest.decode())


class TokenizerPlanTest(unittest.TestCase):
    def test_a_metaspace_tokenizer_keeps_added_tokens_for_the_plugin(self) -> None:
        plan = mp.tokenizer_plan(tokenizer_json(), "added")
        kinds = {piece: kind for piece, kind, _ in plan.pieces}
        self.assertEqual(kinds["<pad>"], mp.PIECE_CONTROL)
        self.assertEqual(kinds["<unk>"], mp.PIECE_UNKNOWN)
        self.assertEqual(kinds["\n"], mp.PIECE_CONTROL)
        self.assertEqual(kinds["<0x41>"], mp.PIECE_BYTE)
        self.assertEqual(kinds["<0x09>"], mp.PIECE_BYTE)
        self.assertNotIn("\t", kinds)
        scores = {piece: score for piece, _, score in plan.pieces}
        self.assertEqual((scores["a"], scores["ab"], scores["▁ab"], scores["abab"]), (0.0, -0.0, -1.0, -2.0))
        self.assertTrue(plan.add_dummy_prefix)
        self.assertFalse(plan.split_by_whitespace)
        self.assertTrue(plan.byte_fallback)
        self.assertEqual((plan.unk_id, plan.bos_id, plan.eos_id, plan.pad_id), (3, 2, 1, 0))
        self.assertEqual(plan.framing, mp.Framing(("\n",), ("<bos>",), ("<eos>",)))

    def test_a_plain_tokenizer_lets_sentencepiece_match_added_tokens(self) -> None:
        split = {"type": "Split", "pattern": {"String": " "}, "behavior": "MergedWithPrevious", "invert": False}
        plan = mp.tokenizer_plan(tokenizer_json(split), "none")
        kinds = {piece: kind for piece, kind, _ in plan.pieces}
        self.assertEqual(kinds["\n"], mp.PIECE_USER_DEFINED)
        self.assertEqual(kinds["<unused0>"], mp.PIECE_USER_DEFINED)
        self.assertEqual(kinds["<bos>"], mp.PIECE_CONTROL)
        self.assertFalse(plan.add_dummy_prefix)
        self.assertFalse(plan.split_by_whitespace)
        self.assertEqual(plan.framing.literal_pieces, ())

    def test_tokenizers_the_conversion_does_not_understand_are_refused(self) -> None:
        def broken(change: Any) -> dict[str, Any]:
            document = tokenizer_json()
            change(document)
            return document

        cases = [
            broken(lambda d: d["model"].update(type="Unigram")),
            broken(lambda d: d["model"].update(vocab={"a": 1})),
            broken(lambda d: d["model"].update(unk_token="<missing>")),
            broken(lambda d: d.update(post_processor={"type": "BertProcessing"})),
            broken(lambda d: d["post_processor"].update(single=[{"SpecialToken": {"id": "<bos>"}}])),
            broken(lambda d: d["post_processor"].update(single=[{"Other": {}}])),
        ]
        for document in cases:
            with self.subTest(document=str(document)[:60]), self.assertRaises(mp.PackError):
                mp.tokenizer_plan(document, "added")


class SpeechPackTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)

    def test_a_piece_list_loses_its_blank_piece(self) -> None:
        self.assertEqual(mp.parse_vocabulary(VOCABULARY), ["<unk>", "\u2581a", "b", "\u2581c", "."])
        # A piece may hold a space; the id is what follows the last one.
        self.assertEqual(mp.parse_vocabulary("a b 0\n<blk> 1"), ["a b"])

    def test_malformed_piece_lists_are_refused(self) -> None:
        for text in ("", "<blk> 0\n", "a 0\nb 1\n", "a 1\n<blk> 2\n", "a\n<blk> 1\n", " 0\n<blk> 1\n", "a x\n<blk> 1\n", "a \u0661\n<blk> 1\n", "a 0\na 1\n<blk> 2\n", "a 0\nb 0\n<blk> 2\n"):
            with self.subTest(text=text), self.assertRaises(mp.PackError):
                mp.parse_vocabulary(text)

    def fixture_description(self) -> bytes:
        """The speech model description the shared fixture holds."""
        files = {mp.ENCODER_NAME: mp.sha256_bytes(b"encoder"), mp.DECODER_NAME: mp.sha256_bytes(b"decoder")}
        return mp.speech_manifest(speech_spec(), files, mp.parse_vocabulary(VOCABULARY))

    def test_the_builder_writes_the_shared_speech_fixture(self) -> None:
        path = FIXTURES / "builder-speech-model.json"
        if os.environ.get("UPDATE_MODEL_PACK_FIXTURES"):
            path.write_bytes(self.fixture_description())
        self.assertEqual(path.read_bytes(), self.fixture_description(), "run with UPDATE_MODEL_PACK_FIXTURES=1")

    def test_the_description_keeps_its_field_order_whatever_the_pins_order(self) -> None:
        document = speech_document()
        entry = document["models"]["heard"]
        for key in ("encoder_io", "decoder_io", "features"):
            entry[key] = dict(reversed(entry[key].items()))
        spec = mp.parse_pins(json.dumps(document)).models["heard"]
        files = {mp.ENCODER_NAME: mp.sha256_bytes(b"encoder"), mp.DECODER_NAME: mp.sha256_bytes(b"decoder")}
        self.assertEqual(mp.speech_manifest(spec, files, mp.parse_vocabulary(VOCABULARY)), self.fixture_description())

    def fetched(self) -> tuple[Any, Path]:
        """A speech model whose pins match files written to a work directory."""
        contents = {"encoder-model.onnx": b"encoder", "decoder-model.onnx": b"decoder", "vocab.txt": VOCABULARY.encode(), "features.onnx": b"graph", "en.wav": b"en", "de.wav": b"de"}
        work = self.dir / "work"
        work.mkdir()
        document = speech_document()
        entry = document["models"]["heard"]
        for pin in (entry["encoder"], entry["decoder"], entry["vocabulary"], entry["features_graph"], *entry["recordings"]):
            data = contents[pin["path"].rsplit("/", 1)[-1]]
            (work / pin["path"].rsplit("/", 1)[-1]).write_bytes(data)
            pin.update(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
        return mp.parse_pins(json.dumps(document)).models["heard"], work

    def test_a_speech_pack_is_the_published_graphs_and_a_description(self) -> None:
        spec, work = self.fetched()
        out = self.dir / "out"
        built = mp.build_speech(spec, "https://github.com/example/repo", work, out)
        self.assertEqual([name for name, _ in built.files], ["model.json", "encoder.onnx", "decoder.onnx"])
        self.assertEqual((out / "heard" / "encoder.onnx").read_bytes(), b"encoder")
        self.assertEqual((out / "heard" / "decoder.onnx").read_bytes(), b"decoder")
        self.assertEqual((out / "heard" / "model.json").read_bytes(), self.fixture_description())
        document = json.loads((out / "heard" / "model.json").read_bytes())
        self.assertEqual(document["architecture"]["encoder"]["model"], {"file": "encoder.onnx", "bytes": 7, "sha256": hashlib.sha256(b"encoder").hexdigest()})
        # What was written is what a later `pin` or `publish` measures.
        again = mp.read_built(spec, out)
        self.assertEqual((again.model_json, again.manifest, again.files), (built.model_json, built.manifest, built.files))
        manifest = json.loads(built.manifest_bytes)
        self.assertEqual(manifest["annotations"]["org.opencontainers.image.licenses"], "CC-BY-4.0")
        self.assertIn(f"https://huggingface.co/owner/name/tree/{REVISION}", manifest["annotations"]["org.opencontainers.image.description"])

    def test_a_speech_build_refuses_files_that_are_not_the_pinned_ones(self) -> None:
        spec, work = self.fetched()
        (work / "vocab.txt").write_bytes(b"a 0\n<blk> 1\n")
        with self.assertRaises(mp.PackError):
            mp.build_speech(spec, "https://github.com/example/repo", work, self.dir / "out")

    def test_words_apart_counts_dropped_added_and_changed_words(self) -> None:
        self.assertEqual(mp.words_apart("a b c", "a b c"), 0)
        self.assertEqual(mp.words_apart("hacer por tu", "hacer tú por tu"), 1)
        self.assertEqual(mp.words_apart("a b c d", "a x c"), 2)
        self.assertEqual(mp.words_apart("", "a b"), 2)
        self.assertEqual(mp.words_apart("a b", ""), 2)
        self.assertEqual(mp.words_apart("b a", "a b"), 2)

    def test_a_speech_check_allows_one_differing_word_in_25(self) -> None:
        self.assertEqual(mp.speech_slips_allowed(24), 0)
        self.assertEqual(mp.speech_slips_allowed(25), 1)
        self.assertEqual(mp.speech_slips_allowed(63), 2)

    def test_greedy_decoding_follows_tokens_and_durations(self) -> None:
        # Blank is 5; durations skip 0, 1 or 2 frames. The script is what the
        # decoder answers, in order: (token, duration index).
        script = [(1, 0), (2, 0), (5, 0), (5, 2), (3, 1), (4, 0), (4, 0)]
        calls: list[tuple[int, int, int]] = []

        def step(frame: int, last: int, state: int) -> tuple[int, int, int]:
            calls.append((frame, last, state))
            token, duration = script[len(calls) - 1]
            return token, duration, state + 1

        tokens = mp.greedy_tokens(step, 6, 5, [0, 1, 2], 2, 0)
        self.assertEqual(tokens, [1, 2, 3, 4, 4])
        self.assertEqual(
            calls,
            [
                (0, 5, 0),  # a token that stays on the frame
                (0, 1, 1),  # the second: the frame's limit of two is reached
                (1, 2, 2),  # blank without a duration moves one frame
                (2, 2, 2),  # blank keeps the state and skips two
                (4, 2, 2),  # a token that skips one
                (5, 3, 3),
                (5, 4, 4),  # the limit again, on the last frame
            ],
        )
        self.assertEqual(mp.greedy_tokens(step, 0, 5, [0], 1, 0), [])

    def test_pieces_join_into_words(self) -> None:
        pieces = mp.parse_vocabulary(VOCABULARY)
        self.assertEqual(mp.pieces_text(pieces, [1, 2, 0, 3, 4]), "ab c.")
        self.assertEqual(mp.pieces_text(pieces, []), "")


class WhisperPackTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)

    def test_a_whisper_model_lists_what_it_fetches(self) -> None:
        spec = whisper_spec()
        self.assertEqual(spec.kind, "speech")
        self.assertEqual(spec.upstream, spec.encoder)
        self.assertEqual(
            [pin.local_name for pin in spec.sources()],
            ["encoder_model.onnx", "encoder_model.onnx_data", "decoder_model.onnx", "decoder_with_past_model.onnx", "tokenizer.json", "generation_config.json", "en.wav", "de.wav"],
        )
        self.assertEqual(spec.alignment_heads, ((0, 1), (1, 0)))
        digest = spec.sources_digest()
        document = whisper_document()
        document["models"]["whisp"]["tokenizer"]["sha256"] = HEX_B
        self.assertNotEqual(mp.parse_pins(json.dumps(document)).models["whisp"].sources_digest(), digest)
        document = whisper_document()
        document["models"]["whisp"]["hints"] = []
        self.assertEqual(mp.parse_pins(json.dumps(document)).models["whisp"].sources_digest(), digest)
        # A speech model without the field is a transducer.
        self.assertIsInstance(speech_spec(), mp.SpeechSpec)

    def test_malformed_whisper_pins_are_refused(self) -> None:
        def broken(change: Any) -> str:
            document = whisper_document()
            change(document["models"]["whisp"])
            return json.dumps(document)

        cases = [
            broken(lambda m: m.update(architecture="ctc")),
            broken(lambda m: m.update(tokenizer="x")),
            broken(lambda m: m.pop("generation_config")),
            broken(lambda m: m.update(encoder_data=source("onnx/other.bin"))),
            broken(lambda m: m.update(recordings=[])),
            broken(lambda m: m.update(max_audio_ms=0)),
            broken(lambda m: m.update(word_times="yes")),
            broken(lambda m: m["shape"].pop("layers")),
            broken(lambda m: m["shape"].update(width=0)),
            broken(lambda m: m["shape"].update(extra=1)),
            broken(lambda m: m.update(alignment_heads=[])),
            broken(lambda m: m.update(alignment_heads=[[1, 0], [0, 1]])),
            broken(lambda m: m.update(alignment_heads=[[0, 1], [0, 1]])),
            broken(lambda m: m.update(alignment_heads=[[0, 1, 2]])),
            broken(lambda m: m.update(alignment_heads=[[0, -1]])),
            broken(lambda m: m.update(alignment_heads=[[0, True]])),
            broken(lambda m: m.update(hints="Ada")),
            broken(lambda m: m.update(hints=[""])),
        ]
        for text in cases:
            with self.subTest(text=text[-200:]), self.assertRaises(mp.PackError):
                mp.parse_pins(text)

    def test_byte_level_pieces_become_bytes(self) -> None:
        table = mp.byte_level_table()
        self.assertEqual(len(table), 256)
        self.assertEqual(sorted(table.values()), list(range(256)))
        self.assertEqual((table["a"], table["\u0120"], table["\u010a"], table["\u0100"], table["\u00ff"]), (0x61, 0x20, 0x0A, 0x00, 0xFF))
        pieces = mp.whisper_pieces(whisper_tokenizer())
        # A character may be split over two tokens: "à" is C3 A0.
        self.assertEqual(pieces[:6], [b"a", b"b", b"ab", b" a", b"\xc3", b"\xa0"])
        self.assertEqual(pieces[6:8], [b"<|endoftext|>", b"<|startoftranscript|>"])
        self.assertEqual(len(pieces), 14)

    def test_tokenizers_that_are_not_byte_level_are_refused(self) -> None:
        def broken(change: Any) -> dict[str, Any]:
            document = whisper_tokenizer()
            change(document)
            return document

        cases = [
            [],
            broken(lambda d: d["model"].update(type="Unigram")),
            broken(lambda d: d["model"].update(vocab=[])),
            broken(lambda d: d.update(pre_tokenizer=None)),
            broken(lambda d: d["model"]["vocab"].update({"\u2603": 14})),
            broken(lambda d: d["model"]["vocab"].update(b=0)),
            broken(lambda d: d["model"]["vocab"].update(b=True)),
            broken(lambda d: d["added_tokens"].append({"id": 20, "content": "<|late|>"})),
            broken(lambda d: d["added_tokens"].append({"id": "14", "content": "<|late|>"})),
            broken(lambda d: d["added_tokens"].append({"id": 14, "content": None})),
            broken(lambda d: d["added_tokens"].append({"id": 14, "content": "x" * (mp.MAX_TOKEN_BYTES + 1)})),
        ]
        for document in cases:
            with self.subTest(document=str(document)[-80:]), self.assertRaises(mp.PackError):
                mp.whisper_pieces(document)

    def test_a_token_table_is_magic_count_and_length_prefixed_texts(self) -> None:
        self.assertEqual(mp.encode_tokens([b"ab", b"", b"\xc3"]), b"BCTOKS1\0" + bytes([3, 0, 0, 0, 2]) + b"ab" + bytes([0, 1, 0xC3]))
        self.assertEqual(mp.encode_tokens([]), b"BCTOKS1\0\0\0\0\0")

    def fixture_files(self) -> dict[str, bytes]:
        """The token table and Whisper model description the shared fixtures hold."""
        pieces = mp.whisper_pieces(whisper_tokenizer())
        tokens = mp.encode_tokens(pieces)
        files = {
            mp.ENCODER_NAME: mp.sha256_bytes(b"encoder"),
            mp.DECODER_NAME: mp.sha256_bytes(b"decoder"),
            mp.DECODER_WITH_PAST_NAME: mp.sha256_bytes(b"later"),
            mp.TOKENS_NAME: mp.sha256_bytes(tokens),
        }
        return {"builder-tokens.bin": tokens, "builder-whisper-model.json": mp.whisper_manifest(whisper_spec(), files, whisper_generation(), len(pieces))}

    def test_the_builder_writes_the_shared_whisper_fixtures(self) -> None:
        for name, data in self.fixture_files().items():
            if os.environ.get("UPDATE_MODEL_PACK_FIXTURES"):
                (FIXTURES / name).write_bytes(data)
            with self.subTest(name=name):
                self.assertEqual((FIXTURES / name).read_bytes(), data, "run with UPDATE_MODEL_PACK_FIXTURES=1")

    def test_the_description_lists_languages_and_tokens_in_order(self) -> None:
        document = json.loads(self.fixture_files()["builder-whisper-model.json"])
        self.assertEqual(document["languages"], ["de", "en"])
        whisper = document["architecture"]
        self.assertEqual(whisper["language_tokens"], [8, 9])
        self.assertEqual((whisper["suppress"], whisper["begin_suppress"]), ([1, 5, 11], [3, 6]))
        self.assertEqual((whisper["end_of_text"], whisper["start_of_transcript"], whisper["transcribe"], whisper["start_of_previous"], whisper["no_timestamps"], whisper["first_timestamp"]), (6, 7, 10, 11, 12, 13))
        self.assertEqual((whisper["vocabulary"], whisper["alignment_heads"], whisper["max_tokens"]), (14, 2, 32))
        self.assertEqual(whisper["decoder_with_past"]["file"], "decoder-with-past.onnx")
        self.assertNotIn("features", document)
        self.assertNotIn("vocabulary", document)

    def test_decoding_settings_that_lack_a_part_are_refused(self) -> None:
        def broken(change: Any) -> dict[str, Any]:
            settings = whisper_generation()
            change(settings)
            return settings

        files = {name: mp.sha256_bytes(b"x") for name in (mp.ENCODER_NAME, mp.DECODER_NAME, mp.DECODER_WITH_PAST_NAME, mp.TOKENS_NAME)}
        cases = [
            broken(lambda g: g.pop("eos_token_id")),
            broken(lambda g: g.update(task_to_id={})),
            broken(lambda g: g.update(task_to_id=None)),
            broken(lambda g: g.update(lang_to_id=[])),
            broken(lambda g: g.update(lang_to_id={})),
            broken(lambda g: g.update(lang_to_id={"<|en|>": "9"})),
            broken(lambda g: g.update(suppress_tokens=[1, True])),
            broken(lambda g: g.update(no_timestamps_token_id="12")),
        ]
        for settings in cases:
            with self.subTest(settings=str(settings)[-80:]), self.assertRaises(mp.PackError):
                mp.whisper_manifest(whisper_spec(), files, settings, 14)

    def test_greedy_writing_takes_the_likeliest_allowed_token_until_the_end(self) -> None:
        # Tokens 0 to 3 are text, 4 ends the transcript, 5 is never allowed.
        answers = [[0, 9, 1, 5, 3, 99], [5, 0, 0, 0, 4, 99], [0, 0, 7, 0, 6, 99], [0, 0, 0, 0, 8, 99]]
        calls: list[list[int]] = []

        def step(tokens: Sequence[int]) -> list[int]:
            calls.append(list(tokens))
            return answers[len(calls) - 1]

        writable = [True, True, True, True, True, False]
        # The first token written may not be token 1, so the runner-up is taken.
        first = [True, False, True, True, True, False]
        self.assertEqual(mp.whisper_greedy(step, [7, 8], writable, first, 4, 10), [3, 0, 2])
        self.assertEqual(calls, [[7, 8], [3], [0], [2]])
        calls.clear()
        # The limit ends the writing without another step.
        self.assertEqual(mp.whisper_greedy(step, [7], writable, writable, 4, 2), [1, 0])
        self.assertEqual(calls, [[7], [1]])
        calls.clear()
        self.assertEqual(mp.whisper_greedy(step, [7], writable, writable, 4, 0), [])
        # Nothing allowed ends the transcript.
        self.assertEqual(mp.whisper_greedy(step, [7], [False] * 6, [False] * 6, 4, 3), [])

    def test_the_attention_of_a_layer_has_the_exported_name(self) -> None:
        self.assertEqual(mp.attention_name(3), "/model/decoder/layers.3/encoder_attn/Softmax_output_0")


class BuiltTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.out = Path(self.tmp.name)
        self.spec = tiny_spec()
        directory = self.out / "tiny"
        directory.mkdir()
        self.contents = {"model.json": b"{}\n", "core.onnx": b"graph", "base.rows": b"rows"}
        for name, data in self.contents.items():
            (directory / name).write_bytes(data)
        files = [(name, mp.sha256_bytes(data)) for name, data in self.contents.items()]
        self.manifest = mp.oci_manifest(self.spec, "https://github.com/example/repo", files)
        (self.out / "tiny.oci-manifest.json").write_bytes(self.manifest)

    def test_a_built_pack_is_measured_from_disk(self) -> None:
        built = mp.read_built(self.spec, self.out)
        self.assertEqual(built.model_json, mp.sha256_bytes(b"{}\n"))
        self.assertEqual(built.manifest, mp.sha256_bytes(self.manifest))
        self.assertEqual([name for name, _ in built.files], list(self.contents))

    def test_a_changed_or_missing_file_is_refused(self) -> None:
        (self.out / "tiny" / "core.onnx").write_bytes(b"other")
        with self.assertRaises(mp.PackError):
            mp.read_built(self.spec, self.out)
        (self.out / "tiny" / "core.onnx").unlink()
        with self.assertRaises(mp.PackError):
            mp.read_built(self.spec, self.out)
        (self.out / "tiny.oci-manifest.json").unlink()
        with self.assertRaises(mp.PackError):
            mp.read_built(self.spec, self.out)

    def test_a_manifest_that_does_not_start_with_the_description_is_refused(self) -> None:
        files = [("core.onnx", mp.sha256_bytes(b"graph"))]
        (self.out / "tiny.oci-manifest.json").write_bytes(mp.oci_manifest(self.spec, "https://github.com/example/repo", files))
        with self.assertRaises(mp.PackError):
            mp.read_built(self.spec, self.out)

    def test_the_pin_report_names_each_digest_that_differs(self) -> None:
        built = mp.read_built(self.spec, self.out)
        self.assertEqual(len(mp.pin_report(self.spec, built)), 2)
        text = mp.rewrite_pack_pins(json.dumps(pins_document()), "tiny", built.model_json.sha256, built.manifest.sha256)
        self.assertEqual(mp.pin_report(mp.parse_pins(text).models["tiny"], built), [])


class CheckHelpersTest(unittest.TestCase):
    def test_the_check_texts_cover_the_offered_languages(self) -> None:
        texts = mp.load_check_texts()
        self.assertGreaterEqual(len(texts), 50)
        self.assertTrue(any(item["query"] for item in texts))
        joined = "\n".join(item["text"] for item in texts)
        for sample in ("lighthouse", "Buchhandlung", "librairie", "novela negra", "commissario", "livraria", "喫茶店"):
            self.assertIn(sample, joined)

    def test_malformed_check_texts_are_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "texts.json"
            for content in ("[]", "{}", '[{"text": "a"}]', '[{"text": 1, "query": false}]', '["a"]'):
                path.write_text(content, encoding="utf-8")
                with self.subTest(content=content), self.assertRaises(mp.PackError):
                    mp.load_check_texts(path)

    def test_token_ids_are_compared_text_by_text(self) -> None:
        self.assertEqual(mp.compare_ids([[1, 2], [3]], [[1, 2], [3]]), [])
        self.assertEqual(mp.compare_ids([[1, 2], [3], [4]], [[1, 2], [3, 9], []]), [1, 2])
        with self.assertRaises(mp.PackError):
            mp.compare_ids([[1]], [])

    def test_the_largest_vector_difference_is_found(self) -> None:
        self.assertEqual(mp.largest_difference([[0.0, 1.0]], [[0.0, 1.0]]), 0.0)
        self.assertAlmostEqual(mp.largest_difference([[0.0, 1.0], [0.5, 0.5]], [[0.0, 1.0], [0.5, 0.25]]), 0.25)
        for found in ([], [[0.0]]):
            with self.subTest(found=found), self.assertRaises(mp.PackError):
                mp.largest_difference([[0.0, 1.0]], found)

    def test_the_least_similar_pair_sets_the_similarity(self) -> None:
        self.assertEqual(mp.least_cosine([[0.0, 1.0]], [[0.0, 1.0]]), 1.0)
        self.assertAlmostEqual(mp.least_cosine([[0.0, 1.0], [1.0, 0.0]], [[0.0, 1.0], [0.6, 0.8]]), 0.6)
        with self.assertRaises(mp.PackError):
            mp.least_cosine([[0.0, 1.0]], [[0.0, float("nan")]])

    def test_a_number_that_is_not_finite_is_refused_wherever_it_is(self) -> None:
        for bad in (float("nan"), float("inf")):
            for found in ([[bad, 1.0], [0.5, 0.5]], [[0.0, 1.0], [0.5, bad]]):
                with self.subTest(found=found), self.assertRaises(mp.PackError):
                    mp.largest_difference([[0.0, 1.0], [0.5, 0.5]], found)


class FakeRegistry:
    """An in-memory registry speaking the calls the client makes."""

    def __init__(self) -> None:
        self.blobs: dict[str, bytes] = {}
        self.manifests: dict[str, bytes] = {}
        self.log: list[tuple[str, str]] = []
        self.token_status = 200
        self.refuse: set[str] = set()
        self.stored_digest: str | None = None

    def __call__(self, request: urllib.request.Request) -> tuple[int, dict[str, str], bytes]:
        method, url = request.get_method(), request.full_url
        self.log.append((method, url))
        if "/token?" in url:
            assert request.get_header("Authorization", "").startswith("Basic ")
            return self.token_status, {}, json.dumps({"token": "t0ken"}).encode()
        assert request.get_header("Authorization") == "Bearer t0ken"
        if method in self.refuse:
            return 403, {}, b""
        data = request.data.read() if hasattr(request.data, "read") else request.data
        if method == "HEAD":
            return (200 if url.rsplit("/", 1)[-1] in self.blobs else 404), {}, b""
        if method == "POST":
            return 202, {"location": "/v2/owner/models/tiny/blobs/uploads/1?state=x"}, b""
        if "/blobs/uploads/" in url:
            digest = url.rsplit("digest=", 1)[-1]
            assert digest == "sha256:" + hashlib.sha256(data).hexdigest()
            assert request.get_header("Content-length") == str(len(data))
            self.blobs[digest] = data
            return 201, {}, b""
        self.manifests[url.rsplit("/", 1)[-1]] = data
        digest = self.stored_digest or "sha256:" + hashlib.sha256(data).hexdigest()
        return 201, {"docker-content-digest": digest}, b""


class RegistryTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.out = Path(self.tmp.name)
        self.spec = tiny_spec()
        (self.out / "tiny").mkdir()
        self.contents = {"model.json": b"{}\n", "core.onnx": b"graph"}
        for name, data in self.contents.items():
            (self.out / "tiny" / name).write_bytes(data)
        files = [(name, mp.sha256_bytes(data)) for name, data in self.contents.items()]
        self.manifest = mp.oci_manifest(self.spec, "https://github.com/example/repo", files)
        (self.out / "tiny.oci-manifest.json").write_bytes(self.manifest)
        self.built = mp.read_built(self.spec, self.out)
        self.fake = FakeRegistry()
        self.registry = mp.Registry("registry.example/owner/models/tiny", "user", "secret", self.fake)

    def test_a_publish_sends_every_blob_then_the_manifest(self) -> None:
        result = mp.publish(self.spec, self.built, self.registry)
        digest = "sha256:" + hashlib.sha256(self.manifest).hexdigest()
        self.assertEqual(result, {"name": "registry.example/owner/models/tiny", "digest": digest, "tag": "sha256-" + digest[7:19], "uploaded": 3})
        self.assertEqual(sorted(self.fake.blobs.values()), sorted([b"{}", b"{}\n", b"graph"]))
        self.assertEqual(self.fake.manifests, {result["tag"]: self.manifest})
        self.assertEqual(sum(1 for _, url in self.fake.log if "/token?" in url), 1)
        self.assertIn("scope=repository:owner/models/tiny:pull,push", self.fake.log[0][1])
        self.assertFalse(any("secret" in url for _, url in self.fake.log))

    def test_the_manifest_pushed_is_the_one_measured(self) -> None:
        (self.out / "tiny.oci-manifest.json").write_bytes(self.manifest.replace(b"example", b"another"))
        result = mp.publish(self.spec, self.built, self.registry)
        self.assertEqual(self.fake.manifests, {result["tag"]: self.manifest})

    def source_spec(self, body: bytes) -> Any:
        """The tiny model with its graph pinned to a registry blob holding `body`."""
        document = pins_document()
        document["models"]["tiny"]["graph"] = {**registry_source(), "bytes": len(body), "sha256": hashlib.sha256(body).hexdigest()}
        return mp.parse_pins(json.dumps(document)).models["tiny"]

    def test_source_files_are_pushed_to_the_repository_that_pins_them(self) -> None:
        spec = self.source_spec(b"weights")
        (self.out / "model.onnx").write_bytes(b"weights")
        opened: list[str] = []

        def connect(reference: str) -> mp.Registry:
            opened.append(reference)
            return mp.Registry(reference, "user", "secret", self.fake)

        results = mp.publish_sources(spec, "https://github.com/example/repo", self.out, connect)
        self.assertEqual(opened, ["registry.example/owner/models/tiny-weights"])
        manifest = mp.source_manifest(spec, "https://github.com/example/repo", [spec.upstream])
        digest = "sha256:" + hashlib.sha256(manifest).hexdigest()
        self.assertEqual(results, [{"name": opened[0], "digest": digest, "tag": "sha256-" + digest[7:19], "uploaded": 2}])
        self.assertEqual(sorted(self.fake.blobs.values()), [b"weights", b"{}"])
        self.assertEqual(self.fake.manifests, {results[0]["tag"]: manifest})
        layers = json.loads(manifest)["layers"]
        self.assertEqual([layer["annotations"]["org.opencontainers.image.title"] for layer in layers], ["model.onnx"])
        self.assertEqual(json.loads(manifest)["artifactType"], mp.OCI_SOURCE_ARTIFACT_TYPE)
        self.assertEqual(mp.publish_sources(spec, "https://github.com/example/repo", self.out, connect)[0]["uploaded"], 0)

    def test_source_files_that_are_not_the_pinned_ones_are_not_pushed(self) -> None:
        spec = self.source_spec(b"weights")

        def connect(reference: str) -> mp.Registry:
            raise AssertionError(reference)

        with self.assertRaises(mp.PackError):
            mp.publish_sources(spec, "s", self.out, connect)
        (self.out / "model.onnx").write_bytes(b"other")
        with self.assertRaises(mp.PackError):
            mp.publish_sources(spec, "s", self.out, connect)
        with self.assertRaisesRegex(mp.PackError, "no source file pinned to a registry"):
            mp.publish_sources(self.spec, "s", self.out, connect)

    def test_publishing_again_sends_no_blob(self) -> None:
        mp.publish(self.spec, self.built, self.registry)
        again = mp.publish(self.spec, self.built, self.registry)
        self.assertEqual(again["uploaded"], 0)

    def test_refusals_are_reported(self) -> None:
        self.fake.token_status = 401
        with self.assertRaises(mp.PackError):
            self.registry.has_blob(mp.sha256_bytes(b"x"))
        self.fake.token_status = 200
        for method in ("POST", "PUT"):
            self.fake.refuse = {method}
            with self.subTest(method=method), self.assertRaises(mp.PackError):
                self.registry.push_blob(mp.sha256_bytes(b"x"), b"x")
        with self.assertRaises(mp.PackError):
            self.registry.push_manifest(self.manifest, "tag")
        self.fake.refuse = set()
        self.fake.stored_digest = "sha256:" + HEX_A
        with self.assertRaises(mp.PackError):
            self.registry.push_manifest(self.manifest, "tag")

    def test_an_upload_address_that_is_not_https_is_refused(self) -> None:
        def transport(request: urllib.request.Request) -> tuple[int, dict[str, str], bytes]:
            if request.get_method() == "POST":
                return 202, {"location": "http://registry.example/upload"}, b""
            return self.fake(request)

        registry = mp.Registry("registry.example/owner/models/tiny", "user", "secret", transport)
        with self.assertRaises(mp.PackError):
            registry.push_blob(mp.sha256_bytes(b"x"), b"x")

    def test_a_reference_must_be_host_and_lowercase_path(self) -> None:
        for reference in ("registry.example", "https://registry.example/a", "registry.example/Owner/x", "/x"):
            with self.subTest(reference=reference), self.assertRaises(mp.PackError):
                mp.Registry(reference, "user", "secret")


#: Fragments mutations splice in: JSON, address, header and shell syntax.
FRAGMENTS = [
    '"', "{", "}", "[", "]", ":", ",", "\\n", "\n", "\r\n", " ", "/", "//", "?", "#", "&", "=", "@", "%", "\\", "$", "`",
    "https://", "http://", "ghcr.io", "evil.example", '"token":', "null", "true", "1", "a", "Z", "é", "\u0000", "\x00",
]
TOKEN_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._~+/=-"
PATH_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._~!$&'()*+,;=:@%/?-"
HOST_START_CHARS = "abcdefghijklmnopqrstuvwxyz0123456789"
HOST = "ghcr.io"
DIGEST = "d" * 64


def expected_token(raw: bytes) -> str | None:
    """Independent oracle: the token a reply holds, or ``None``."""
    if len(raw) > mp.MAX_REPLY_BYTES:
        return None
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError, RecursionError):
        return None
    token = value.get("token") if type(value) is dict else None
    if type(token) is not str or not 1 <= len(token) <= 8192:
        return None
    return token if all(c in TOKEN_CHARS for c in token) else None


def expected_target(location: str) -> str | None:
    """Independent oracle: the upload address for a location, or ``None``."""
    prefix = "https://" + HOST
    path = location
    if location[: len(prefix) + 1] == prefix + "/":
        path = location[len(prefix) :]
    if not 1 <= len(path) <= 4096 or path[0] != "/" or path[:2] == "//":
        return None
    if not all(c in PATH_CHARS for c in path):
        return None
    return prefix + path + ("&" if "?" in path else "?") + "digest=sha256:" + DIGEST


def expected_redirect(location: str) -> str | None:
    """Independent oracle: the blob address for a location, or ``None``."""
    scheme = "https://"
    if location[: len(scheme)] != scheme:
        return None
    rest = location[len(scheme) :]
    slash = rest.find("/")
    if slash < 0:
        return None
    authority, path = rest[:slash], rest[slash:]
    host, colon, port = authority.partition(":")
    if colon and not (1 <= len(port) <= 5 and all(c in "0123456789" for c in port)):
        return None
    if not 1 <= len(host) <= 253 or host[0] not in HOST_START_CHARS or not all(c in HOST_START_CHARS + ".-" for c in host):
        return None
    if len(path) > 4096 or not all(c in PATH_CHARS for c in path):
        return None
    return location


def run_redirect(location: str) -> str | None:
    """Checks a blob redirect, mapping a refusal to ``None``."""
    try:
        return mp.blob_redirect(location)
    except mp.PackError:
        return None


def run_token(raw: bytes) -> str | None:
    """Reads a token, mapping a refusal to ``None``."""
    try:
        return mp.parse_token_reply(raw)
    except mp.PackError:
        return None


def run_target(location: str) -> str | None:
    """Builds an upload address, mapping a refusal to ``None``."""
    try:
        return mp.upload_target(HOST, location, DIGEST)
    except mp.PackError:
        return None


def assert_safe(case: unittest.TestCase, kind: str, raw: bytes, label: str) -> None:
    """Checks one reader against its oracle and the output invariants."""
    if kind == "token":
        got = run_token(raw)
        case.assertEqual(got, expected_token(raw), label)
        if got is not None:
            case.assertRegex(got, r"\A[\x21-\x7e]+\Z", label)
        return
    # A header value reaches the client as text; bytes that are not
    # UTF-8 arrive as Latin-1.
    try:
        location = raw.decode("utf-8")
    except UnicodeDecodeError:
        location = raw.decode("latin-1")
    if kind == "redirect":
        got = run_redirect(location)
        case.assertEqual(got, expected_redirect(location), label)
        if got is not None:
            case.assertEqual(got, location, label)
            case.assertTrue(got.startswith("https://"), label)
            case.assertRegex(got, r"\A[\x21-\x7e]+\Z", label)
            case.assertNotIn("@", got[len("https://") :].split("/", 1)[0], label)
            case.assertNotIn("#", got, label)
    else:
        got = run_target(location)
        case.assertEqual(got, expected_target(location), label)
        if got is not None:
            case.assertTrue(got.startswith(f"https://{HOST}/"), label)
            case.assertFalse(got.startswith(f"https://{HOST}//"), label)
            case.assertRegex(got, r"\A[\x21-\x7e]+\Z", label)
            case.assertTrue(got.endswith("digest=sha256:" + DIGEST), label)


def accepted(kind: str, raw: bytes) -> bool:
    """Whether the reader of `kind` accepts an input."""
    if kind == "token":
        return run_token(raw) is not None
    text = raw.decode("utf-8", "replace")
    return (run_redirect(text) if kind == "redirect" else run_target(text)) is not None


def corpus(kind: str) -> list[Path]:
    """The seed files for one reader."""
    return sorted(p for p in (CORPUS / kind).iterdir() if p.is_file())


class RegistryReplyCorpusTest(unittest.TestCase):
    """Replays the seed corpus of registry replies."""

    def test_corpus_matches_oracle(self) -> None:
        for kind in ("token", "location", "redirect"):
            paths = corpus(kind)
            self.assertGreater(len(paths), 10)
            for path in paths:
                assert_safe(self, kind, path.read_bytes(), f"{kind}/{path.name}")

    def test_expected_outcomes(self) -> None:
        wanted = {
            "token": {"typical", "with_other_fields", "duplicate_key"},
            "location": {"relative", "relative_no_query", "absolute_same_host", "percent"},
            "redirect": {"typical", "with_port", "root_only"},
        }
        for kind, names in wanted.items():
            for path in corpus(kind):
                self.assertEqual(accepted(kind, path.read_bytes()), path.name in names, f"{kind}/{path.name}")
        self.assertEqual(run_token((CORPUS / "token" / "duplicate_key").read_bytes()), "second")
        self.assertEqual(
            run_target((CORPUS / "location" / "relative").read_bytes().decode()),
            f"https://{HOST}/v2/bookclerk/models/bekko-a8m/blobs/uploads/0f3c?state=abc.DEF-123_~&digest=sha256:{DIGEST}",
        )
        self.assertEqual(run_target("/v2/upload"), f"https://{HOST}/v2/upload?digest=sha256:{DIGEST}")

    def test_oversized_and_deep_replies_are_refused(self) -> None:
        self.assertIsNone(run_token((CORPUS / "token" / "typical").read_bytes() + b" " * mp.MAX_REPLY_BYTES))
        self.assertIsNone(run_token(b'{"token":"' + b"a" * 8193 + b'"}'))
        self.assertIsNone(run_token(b"[" * 30_000 + b"]" * 30_000))
        self.assertIsNone(run_target("/" + "a" * 4096))
        self.assertIsNotNone(run_redirect("https://storage.example/" + "a" * 4095))
        self.assertIsNone(run_redirect("https://storage.example/" + "a" * 4096))
        self.assertIsNone(run_redirect("https://" + "a" * 254 + "/"))


class RegistryReplyFuzzTest(unittest.TestCase):
    """Seeded mutation fuzzing over the corpus, replayable from the seed."""

    ITERATIONS = 4000

    def mutate(self, rng: random.Random, text: str) -> bytes:
        for _ in range(rng.randint(1, 4)):
            pos = rng.randint(0, len(text))
            op = rng.random()
            if op < 0.5:
                text = text[:pos] + rng.choice(FRAGMENTS) + text[pos:]
            elif op < 0.75:
                text = text[:pos] + text[pos + rng.randint(1, 3) :]
            else:
                text = text[:pos] + chr(rng.randint(0, 0x2FF)) + text[pos:]
        raw = text.encode("utf-8", "surrogatepass")
        if rng.random() < 0.05 and raw:
            cut = rng.randint(0, len(raw) - 1)
            raw = raw[:cut] + bytes([rng.randint(0x80, 0xFF)]) + raw[cut + 1 :]
        return raw

    def test_mutations_match_oracle(self) -> None:
        for kind, seed in (("token", 20261122), ("location", 1294), ("redirect", 2241)):
            seeds = [p.read_bytes().decode("utf-8", "replace") for p in corpus(kind)]
            rng = random.Random(seed)
            taken = 0
            for n in range(self.ITERATIONS):
                raw = self.mutate(rng, rng.choice(seeds))
                assert_safe(self, kind, raw, f"{kind} iteration {n}: {raw!r}")
                taken += accepted(kind, raw)
            # The mutations reach both outcomes.
            self.assertGreater(taken, 50, kind)
            self.assertLess(taken, self.ITERATIONS - 50, kind)

    def test_generated_values_match_oracle(self) -> None:
        rng = random.Random(8192)
        alphabet = TOKEN_CHARS + " \n\"é#\\"
        for n in range(self.ITERATIONS):
            body = "".join(rng.choice(alphabet) for _ in range(rng.randint(0, 40)))
            raw = json.dumps({rng.choice(["token", "Token", "access_token"]): rng.choice([body, body, None, 7, [body]])}).encode()
            assert_safe(self, "token", raw, f"generated token {n}: {raw!r}")
            prefix = rng.choice(["/", "/", "//", "", f"https://{HOST}/", f"https://{HOST}", "https://evil.example/", f"http://{HOST}/"])
            assert_safe(self, "location", (prefix + body).encode(), f"generated location {n}: {prefix + body!r}")
            start = rng.choice(["https://storage.example/", "https://storage.example:443/", "https://", "http://storage.example/", "https://a@b/", "//", ""])
            assert_safe(self, "redirect", (start + body).encode(), f"generated redirect {n}: {start + body!r}")


class CommandLineTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)
        self.models = self.dir / "models.json"
        self.models.write_text(json.dumps(pins_document(), indent=2) + "\n", encoding="utf-8")
        self.saved = mp.MODELS_FILE
        mp.MODELS_FILE = self.models
        self.addCleanup(setattr, mp, "MODELS_FILE", self.saved)
        self.env = dict(os.environ)
        self.addCleanup(lambda: (os.environ.clear(), os.environ.update(self.env)))
        os.environ.pop("REGISTRY_PASSWORD", None)
        (self.dir / "out" / "tiny").mkdir(parents=True)
        (self.dir / "out" / "tiny" / "model.json").write_bytes(b"{}\n")
        files = [("model.json", mp.sha256_bytes(b"{}\n"))]
        (self.dir / "out" / "tiny.oci-manifest.json").write_bytes(mp.oci_manifest(tiny_spec(), "https://github.com/example/repo", files))

    def run_main(self, *args: str) -> tuple[int, str]:
        out, err = io.StringIO(), io.StringIO()
        saved = sys.stdout, sys.stderr
        sys.stdout, sys.stderr = out, err
        try:
            status = mp.main([*args, "--out", str(self.dir / "out"), "--work", str(self.dir / "work")])
        finally:
            sys.stdout, sys.stderr = saved
        return status, out.getvalue() + err.getvalue()

    def test_list_prints_the_model_ids(self) -> None:
        self.assertEqual(self.run_main("list"), (0, '["tiny"]\n'))

    def test_an_unknown_model_and_missing_options_fail(self) -> None:
        for args in (("pin", "--model", "other"), ("build", "--model", "tiny"), ("check", "--model", "tiny"), ("fetch",)):
            with self.subTest(args=args):
                status, output = self.run_main(*args)
                self.assertEqual(status, 1)
                self.assertIn("error:", output)

    def test_sources_digest_prints_a_workflow_output(self) -> None:
        expected = mp.parse_pins(self.models.read_text(encoding="utf-8")).models["tiny"].sources_digest()
        # Two upstream files of five bytes each.
        self.assertEqual(self.run_main("sources-digest", "--model", "tiny"), (0, f"sources_digest={expected}\nsources_bytes=10\n"))

    def test_pin_fails_on_a_difference_and_write_records_it(self) -> None:
        status, output = self.run_main("pin", "--model", "tiny")
        self.assertEqual(status, 1)
        self.assertIn("not the pinned one", output)
        self.assertEqual(self.run_main("pin", "--model", "tiny", "--write")[0], 0)
        status, output = self.run_main("pin", "--model", "tiny")
        self.assertEqual((status, output), (0, "tiny matches its pins\n"))

    def test_publish_refuses_an_unpinned_build_and_needs_credentials(self) -> None:
        status, output = self.run_main("publish", "--model", "tiny")
        self.assertEqual(status, 1)
        self.assertIn("refusing to publish", output)
        self.run_main("pin", "--model", "tiny", "--write")
        status, output = self.run_main("publish", "--model", "tiny")
        self.assertEqual(status, 1)
        self.assertIn("REGISTRY_USERNAME", output)

    def test_publish_sources_needs_credentials_and_a_registry_pin(self) -> None:
        status, output = self.run_main("publish-sources", "--model", "tiny")
        self.assertEqual(status, 1)
        self.assertIn("REGISTRY_USERNAME", output)
        with mock.patch.dict(os.environ, {"REGISTRY_USERNAME": "user", "REGISTRY_PASSWORD": "secret"}):
            status, output = self.run_main("publish-sources", "--model", "tiny")
        self.assertEqual(status, 1)
        self.assertIn("no source file pinned to a registry", output)
        self.assertNotIn("secret", output)

    def test_a_build_without_its_upstream_files_fails(self) -> None:
        status, output = self.run_main("build", "--model", "tiny", "--spm-to-fb", "/nonexistent")
        self.assertEqual(status, 1)
        self.assertIn("run `fetch` first", output)

    def test_kind_prints_a_workflow_output(self) -> None:
        self.models.write_text(json.dumps(speech_document(), indent=2) + "\n", encoding="utf-8")
        self.assertEqual(self.run_main("kind", "--model", "tiny"), (0, "kind=embedding\n"))
        self.assertEqual(self.run_main("kind", "--model", "heard"), (0, "kind=speech\n"))

    def test_a_speech_model_builds_without_the_converter_and_pins(self) -> None:
        contents = {"encoder-model.onnx": b"encoder", "decoder-model.onnx": b"decoder", "vocab.txt": VOCABULARY.encode(), "features.onnx": b"graph", "en.wav": b"en", "de.wav": b"de"}
        document = speech_document()
        entry = document["models"]["heard"]
        for pin in (entry["encoder"], entry["decoder"], entry["vocabulary"], entry["features_graph"], *entry["recordings"]):
            data = contents[pin["path"].rsplit("/", 1)[-1]]
            pin.update(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
        self.models.write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8")

        # Nothing fetched yet: the build says so, and so does the check.
        for command in ("build", "check"):
            status, output = self.run_main(command, "--model", "heard", "--examples", str(self.dir))
            self.assertEqual(status, 1, command)
            self.assertIn("run `fetch` first", output)
        work = self.dir / "work" / "heard"
        work.mkdir(parents=True)
        for name, data in contents.items():
            (work / name).write_bytes(data)

        status, output = self.run_main("build", "--model", "heard")
        self.assertEqual(status, 0, output)
        self.assertIn("encoder.onnx\t7\t", output)
        self.assertIn("model_json_sha256=", output)
        self.assertEqual(self.run_main("pin", "--model", "heard")[0], 1)
        self.assertEqual(self.run_main("pin", "--model", "heard", "--write"), (0, "rewrote the pins of heard\n"))
        self.assertEqual(self.run_main("pin", "--model", "heard"), (0, "heard matches its pins\n"))
        # The other model's pins are as they were.
        self.assertEqual(mp.parse_pins(self.models.read_text(encoding="utf-8")).models["tiny"].model_json_sha256, HEX_A)


class ConverterPinsTest(unittest.TestCase):
    def test_the_converter_build_pins_every_source_by_commit(self) -> None:
        build = (ROOT / "scripts" / "model-packs" / "build-spm-to-fb.sh").read_text(encoding="utf-8")
        self.assertRegex(build, r'(?m)^SENTENCEPIECE_COMMIT="[0-9a-f]{40}"$')
        pins = build.split("DEPENDENCIES=(", 1)[1].split("\n)", 1)[0].strip().splitlines()
        self.assertEqual(len(pins), 4)
        for pin in pins:
            self.assertRegex(pin, r'^\s*"[a-z-]+ https://github\.com/[a-z/-]+ [0-9a-f]{40}"')

    def test_the_converter_build_fetches_nothing_while_configuring(self) -> None:
        build = (ROOT / "scripts" / "model-packs" / "build-spm-to-fb.sh").read_text(encoding="utf-8")
        self.assertIn("-DFETCHCONTENT_FULLY_DISCONNECTED=ON", build)
        self.assertLess(build.index('fetch_commit "$work/deps/$name"'), build.index('cmake -S "$work/sentencepiece/lite"'))


if __name__ == "__main__":
    unittest.main()
