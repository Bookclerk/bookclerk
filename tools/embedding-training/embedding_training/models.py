"""Loads models and makes vectors with PyTorch.

Everything here imports PyTorch, so the other modules import this one only
inside the functions that need it.
"""

from __future__ import annotations

import os
import subprocess
from collections.abc import Iterator, Sequence
from pathlib import Path

import numpy as np
import torch
import torch.nn.functional as F
from sentence_transformers import SentenceTransformer

from .scoring import unit
from .settings import Busy, Environment, Hub

#: Vector lengths the model is trained at. The first numbers of a vector are
#: a shorter vector of their own.
LENGTHS = (384, 128)

#: Most tokens of a text when vectors are made for use or for a test.
MAX_TOKENS = 512


def check_card(limit: int) -> None:
    """Refuses to go on while other programs hold much graphics memory.

    Args:
        limit: Memory they may hold, in MiB; 0 checks nothing.

    Raises:
        Busy: They hold more.
    """
    if not limit:
        return

    def ask(query: str) -> str:
        """Asks the driver's own tool one question."""
        command = ["nvidia-smi", query, "--format=csv,noheader,nounits"]
        return subprocess.run(command, capture_output=True, text=True, check=True).stdout

    used = int(ask("--query-gpu=memory.used").split()[0])
    for line in ask("--query-compute-apps=pid,used_memory").splitlines():
        process, memory = (part.strip() for part in line.split(","))
        if process == str(os.getpid()) and memory.isdigit():
            used -= int(memory)
    if used > limit:
        raise Busy(f"other programs hold {used} MiB of graphics memory")


def batches(texts: Sequence[str], characters: int) -> Iterator[np.ndarray]:
    """Groups texts of like length, longest first.

    Args:
        texts: The texts.
        characters: Characters in one batch once each text is padded.

    Yields:
        Places in ``texts``.
    """
    order = np.argsort([-len(text) for text in texts], kind="stable")
    start = 0
    while start < len(order):
        count = characters // (len(texts[int(order[start])]) + 120)
        count = max(1, min(256, count))
        yield order[start : start + count]
        start += count


class Embedder:
    """A model on a device."""

    def __init__(self, model: SentenceTransformer, characters: int) -> None:
        """Wraps a loaded model.

        Args:
            model: The model.
            characters: Characters in one batch, padding included.
        """
        self.model = model
        self.characters = characters

    @property
    def network(self) -> torch.nn.Module:
        """The transformer itself, without the pooling."""
        return self.model[0].auto_model

    def embed(self, texts: Sequence[str], instruction: str | None = None) -> np.ndarray:
        """Makes vectors.

        Args:
            texts: The texts.
            instruction: Text put before each of them.

        Returns:
            One row of length 1 for each text.

        Raises:
            FloatingPointError: A vector is not finite, which happens when a
                model overflows at half precision.
        """
        self.network.eval()
        out = np.zeros((len(texts), self.model.get_embedding_dimension()), np.float32)
        with torch.inference_mode():
            for places in batches(texts, self.characters):
                found = self.model.encode(
                    [texts[place] for place in places.tolist()],
                    prompt=instruction,
                    batch_size=len(places),
                    normalize_embeddings=True,
                    convert_to_tensor=True,
                )
                out[places] = found.float().cpu().numpy()
        if not np.isfinite(out).all():
            raise FloatingPointError("a vector holds infinite or undefined numbers")
        return unit(out)

    def forward(self, texts: Sequence[str], max_tokens: int, chunk: int = 0) -> torch.Tensor:
        """Makes vectors that a loss can be computed from.

        Args:
            texts: The texts.
            max_tokens: Where longer texts are cut.
            chunk: Texts run together, by length, so that short ones are not
                padded to the longest; 0 runs all at once. The vectors are
                the same.

        Returns:
            One row of length 1 for each text.
        """
        order = np.argsort([len(text) for text in texts], kind="stable")
        size = chunk or len(texts)
        rows = []
        for start in range(0, len(order), size):
            tokens = self.model.tokenizer(
                [texts[place] for place in order[start : start + size].tolist()],
                padding=True,
                truncation=True,
                max_length=max_tokens,
                return_tensors="pt",
            ).to(self.model.device)
            with torch.autocast(self.model.device.type, torch.bfloat16):
                hidden = self.network(**tokens).last_hidden_state
            mask = tokens["attention_mask"].unsqueeze(-1).float()
            rows.append((hidden.float() * mask).sum(1) / mask.sum(1))
        back = torch.from_numpy(np.argsort(order)).to(self.model.device)
        return F.normalize(torch.cat(rows), dim=-1)[back]


def load(
    environment: Environment,
    hub: Hub,
    *,
    weights: Path | None = None,
    half: bool = False,
    max_tokens: int = MAX_TOKENS,
) -> Embedder:
    """Loads a model for the training device.

    Args:
        environment: The device, and local folders that replace downloads.
        hub: Which model.
        weights: Trained weights to put into it.
        half: Whether to run it in 16-bit floats, as the teachers are.
        max_tokens: Where ``embed`` cuts longer texts.

    Returns:
        The model.
    """
    torch.set_num_threads(environment.device.threads)
    folder = environment.models.get(hub.repository)
    model = SentenceTransformer(
        folder or hub.repository,
        revision=None if folder else hub.revision,
        device=environment.device.train,
        model_kwargs={"dtype": torch.float16 if half else torch.float32},
    )
    model.max_seq_length = max_tokens
    device = environment.device
    embedder = Embedder(model, device.teacher_batch_chars if half else device.batch_chars)
    if weights is not None:
        state = torch.load(weights, map_location=environment.device.train, weights_only=True)
        embedder.network.load_state_dict(state)
    return embedder


def freeze_tokens(embedder: Embedder) -> list[torch.nn.Parameter]:
    """Keeps the token table as it is.

    Its 256,000 rows then stay the published ones, and most of the languages'
    words keep a place even when training never shows them.

    Args:
        embedder: The model about to be trained.

    Returns:
        The parameters that are trained.
    """
    trained = []
    for name, parameter in embedder.network.named_parameters():
        parameter.requires_grad = "tok_embeddings" not in name
        if parameter.requires_grad:
            trained.append(parameter)
    return trained


def contrast(
    questions: torch.Tensor,
    answers: torch.Tensor,
    lengths: Sequence[int] = LENGTHS,
    ignore: torch.Tensor | None = None,
) -> torch.Tensor:
    """Asks each row to find its partner among all rows, both ways.

    Args:
        questions: Vectors.
        answers: Their partners, in the same order.
        lengths: Vector lengths the question is asked at; the mean counts.
        ignore: True where a row that is not the partner is not wrong either.

    Returns:
        The loss.
    """
    partner = torch.arange(len(questions), device=questions.device)
    total = questions.new_zeros(())
    for length in lengths:
        left = F.normalize(questions[:, :length], dim=-1)
        right = F.normalize(answers[:, :length], dim=-1)
        scores = left @ right.T / 0.05
        if ignore is not None:
            scores = scores.masked_fill(ignore, -1e4)
        both = F.cross_entropy(scores, partner) + F.cross_entropy(scores.T, partner)
        total = total + both / 2
    return total / len(lengths)


def drift(vectors: torch.Tensor, before: torch.Tensor) -> torch.Tensor:
    """Measures how far vectors have moved from where they were.

    Args:
        vectors: The vectors now.
        before: The same texts' vectors before training.

    Returns:
        One minus the mean cosine similarity.
    """
    return (1 - (vectors * before.to(vectors.device).float()).sum(1)).mean()
