"""Turns trained weights into the ONNX graph that ships, and runs it.

The published graph of the base model is kept and only its numbers change,
so nothing about how the model runs can differ. ``scripts/model_packs.py``
rounds it to 8 bits here exactly as it does for the pack that ships.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from collections.abc import Sequence
from pathlib import Path
from types import ModuleType
from typing import Any

import numpy as np

from .scoring import unit
from .settings import Environment, Recipe

#: Name of the token table among the weights.
TOKENS = "embeddings.tok_embeddings.weight"

#: Most tokens of a text, as in the pack.
MAX_TOKENS = 512

#: The repository's packing scripts.
SCRIPTS = Path(__file__).resolve().parents[3] / "scripts"

#: What the untrained model is called in every step.
BASE = "base"


def model_packs() -> ModuleType:
    """Imports ``scripts/model_packs.py``.

    Returns:
        The module.
    """
    if "model_packs" not in sys.modules:
        spec = importlib.util.spec_from_file_location("model_packs", SCRIPTS / "model_packs.py")
        if spec is None or spec.loader is None:
            raise ImportError(f"no model_packs.py in {SCRIPTS}")
        module = importlib.util.module_from_spec(spec)
        sys.modules["model_packs"] = module
        spec.loader.exec_module(module)
    return sys.modules["model_packs"]


def base_file(environment: Environment, recipe: Recipe, name: str) -> Path:
    """Finds a file of the base model, downloading it when needed.

    Args:
        environment: Local folders that replace downloads.
        recipe: The base model.
        name: The file's path in the repository.

    Returns:
        The file.
    """
    if folder := environment.models.get(recipe.base.repository):
        return folder / name
    from huggingface_hub import hf_hub_download

    repository, revision = recipe.base.repository, recipe.base.revision
    return Path(hf_hub_download(repository, name, revision=revision))


def fill_graph(
    graph: Any, published: dict[str, np.ndarray], trained: dict[str, np.ndarray]
) -> None:
    """Puts trained numbers in the place of the published ones.

    The graph names its tables differently from the weights, so each is found
    by its values.

    Args:
        graph: The base model's ONNX graph, changed in place.
        published: The base model's weights.
        trained: The trained weights.

    Raises:
        ValueError: The token table was trained, or a table of the graph is
            not exactly one of the published weights.
    """
    from onnx import numpy_helper

    if not np.array_equal(trained[TOKENS], published[TOKENS]):
        raise ValueError("the token table has changed; the pack keeps the published one")
    missing = set(published) - {TOKENS}
    for tensor in graph.graph.initializer:
        values = numpy_helper.to_array(tensor)
        small = values.size < 100 or tensor.name.startswith("static_small")
        if values.dtype != np.float32 or small:
            continue
        found = [
            (name, turned)
            for name, weight in published.items()
            for turned in ((False, True) if weight.ndim == 2 else (False,))
            if np.array_equal(weight.T if turned else weight, values)
        ]
        if len(found) != 1:
            raise ValueError(f"{tensor.name} matches {len(found)} published weights")
        name, turned = found[0]
        new = trained[name].T if turned else trained[name]
        tensor.CopyFrom(numpy_helper.from_array(np.ascontiguousarray(new), tensor.name))
        missing.discard(name)
    if missing:
        raise ValueError(f"the graph has no table for {sorted(missing)[0]}")


def graph_files(environment: Environment, name: str) -> tuple[Path, Path]:
    """Says where a model's two graphs are.

    Args:
        environment: Where the work folder is.
        name: The model.

    Returns:
        The 32-bit graph and the 8-bit one.
    """
    folder = ("graphs", name)
    return environment.file(*folder, "model.onnx"), environment.file(*folder, "model-int8.onnx")


def kept_nodes(recipe: Recipe, name: str) -> tuple[str, ...]:
    """Says which nodes of a model stay in 32-bit floats.

    Args:
        recipe: The lists.
        name: The model, or ``base``.

    Returns:
        The nodes' names.
    """
    return recipe.pack.base_full_precision if name == BASE else recipe.pack.full_precision


def make_graphs(environment: Environment, recipe: Recipe, name: str) -> str:
    """Writes a model's 32-bit and 8-bit graphs.

    Args:
        environment: Where the work folder is.
        recipe: The base model, and what stays in 32 bits.
        name: The trained weights' name, or ``base``.

    Returns:
        The files' sizes.
    """
    import onnx
    import torch
    from safetensors.torch import load_file

    weights = load_file(base_file(environment, recipe, "model.safetensors"))
    published = {key: value.float().numpy() for key, value in weights.items()}
    trained = published
    if name != BASE:
        path = environment.file("models", f"{name}.pt")
        state = torch.load(path, map_location="cpu", weights_only=True)
        trained = {key: value.float().numpy() for key, value in state.items()}
    graph = onnx.load(str(base_file(environment, recipe, recipe.base.graph)))
    fill_graph(graph, published, trained)
    full, rounded = graph_files(environment, name)
    onnx.save(graph, str(full))
    model_packs().quantize_graph(full, rounded, kept_nodes(recipe, name))
    return f"{full.stat().st_size / 1e6:.1f} MB, {rounded.stat().st_size / 1e6:.1f} MB in 8 bits"


class Runner:
    """Runs a graph with ONNX Runtime on the processor."""

    def __init__(self, graph: Path, tokenizer: Path, threads: int) -> None:
        """Loads the graph.

        Args:
            graph: The graph.
            tokenizer: The base model's tokenizer.
            threads: Threads for one batch.
        """
        import onnxruntime
        from tokenizers import Tokenizer

        options = onnxruntime.SessionOptions()
        options.intra_op_num_threads = threads
        self.session = onnxruntime.InferenceSession(
            str(graph), options, providers=["CPUExecutionProvider"]
        )
        self.inputs = {entry.name for entry in self.session.get_inputs()}
        self.tokenizer = Tokenizer.from_file(str(tokenizer))
        self.tokenizer.no_padding()
        self.tokenizer.enable_truncation(MAX_TOKENS)

    def embed(self, texts: Sequence[str], together: int = 16) -> np.ndarray:
        """Makes vectors.

        Args:
            texts: The texts.
            together: Texts in one batch. With 1, a text's vector does not
                depend on the others, as in the plugin.

        Returns:
            One row of length 1 for each text.
        """
        tokens = [found.ids for found in self.tokenizer.encode_batch(list(texts))]
        order = np.argsort([len(ids) for ids in tokens], kind="stable")
        rows: list[np.ndarray] = [np.zeros(0)] * len(tokens)
        for start in range(0, len(order), together):
            places = order[start : start + together]
            width = max(len(tokens[place]) for place in places)
            ids = np.zeros((len(places), width), np.int64)
            mask = np.zeros_like(ids)
            for row, place in enumerate(places):
                ids[row, : len(tokens[place])] = tokens[place]
                mask[row, : len(tokens[place])] = 1
            given = {
                "input_ids": ids,
                "attention_mask": mask,
                "token_type_ids": np.zeros_like(ids),
            }
            given = {name: value for name, value in given.items() if name in self.inputs}
            hidden = self.session.run(["last_hidden_state"], given)[0]
            means = (hidden * mask[..., None]).sum(1) / mask.sum(1)[:, None]
            for place, vector in zip(places, means, strict=True):
                rows[place] = vector
        return unit(np.stack(rows).astype(np.float32))


def runner(environment: Environment, recipe: Recipe, graph: Path, threads: int = 0) -> Runner:
    """Loads one of a model's graphs.

    Args:
        environment: Where to find the tokenizer.
        recipe: The base model.
        graph: The graph.
        threads: Threads for one batch; 0 takes the environment's.

    Returns:
        The loaded graph.
    """
    tokenizer = base_file(environment, recipe, recipe.base.tokenizer)
    return Runner(graph, tokenizer, threads or environment.device.threads)


def check_texts() -> list[str]:
    """Reads the texts that the pack builder checks its 8-bit form on.

    Returns:
        The texts.
    """
    path = SCRIPTS / "model-packs" / "check-texts.json"
    return [entry["text"] for entry in json.loads(path.read_text(encoding="utf-8"))]


def agreement(environment: Environment, recipe: Recipe, name: str) -> float:
    """Compares a model's two forms on the pack builder's check texts.

    Args:
        environment: Where the graphs are.
        recipe: The base model.
        name: The model.

    Returns:
        The least cosine similarity of a text's two vectors.
    """
    texts = check_texts()
    full, rounded = (
        runner(environment, recipe, graph, threads=1).embed(texts, together=1)
        for graph in graph_files(environment, name)
    )
    return float((full * rounded).sum(1).min())


def try_precision(environment: Environment, recipe: Recipe, name: str) -> str:
    """Tries leaving each further matrix product in 32 bits.

    Used when a model's 8-bit form misses the bar: put the best line's node
    into the recipe's ``full_precision``.

    Args:
        environment: Where the graphs are.
        recipe: What stays in 32 bits already.
        name: The model.

    Returns:
        One line a node, best first.
    """
    import onnx

    full, _ = graph_files(environment, name)
    graph = onnx.load(str(full)).graph
    constants = {tensor.name for tensor in graph.initializer}
    nodes = [
        node.name
        for node in graph.node
        if node.op_type == "MatMul" and not constants.isdisjoint(node.input)
    ]
    texts = check_texts()
    wanted = runner(environment, recipe, full, threads=1).embed(texts, together=1)
    trial = environment.file("graphs", name, "trial.onnx")
    kept = kept_nodes(recipe, name)
    lines = []
    for extra in ("", *(node for node in nodes if node not in kept)):
        model_packs().quantize_graph(full, trial, [*kept, extra] if extra else kept)
        found = runner(environment, recipe, trial, threads=1).embed(texts, together=1)
        size = trial.stat().st_size / 1e6
        lines.append((float((wanted * found).sum(1).min()), extra or "as in the recipe", size))
    trial.unlink()
    lines.sort(reverse=True)
    return "\n".join(f"{least:.4f}  {size:.1f} MB  {node}" for least, node, size in lines)
