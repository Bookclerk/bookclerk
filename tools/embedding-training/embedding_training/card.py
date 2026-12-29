"""Finds the graphics card that ``device.train`` names, and checks its memory.

Needs no packages until a card is asked about.
"""

from __future__ import annotations

import os
import subprocess

from .settings import Busy, SettingsError


def split_device(name: str) -> tuple[str, int]:
    """Splits a device's name as PyTorch writes it.

    Args:
        name: ``cpu``, ``cuda`` or, for one card of several, ``cuda:1``.

    Returns:
        The kind and the number; 0 when the name has none. The number is
        CUDA's own: it counts the cards that ``CUDA_VISIBLE_DEVICES`` shows, in
        CUDA's order, and so can differ from the number ``nvidia-smi`` prints.

    Raises:
        SettingsError: What follows the colon is not a number.
    """
    kind, colon, number = name.partition(":")
    if colon and not (number.isascii() and number.isdigit()):
        raise SettingsError(f"device.train: {name!r} is not a device")
    return kind, int(number or 0)


def card_id(number: int) -> str:
    """Gives the id that ``nvidia-smi`` knows a card by.

    Args:
        number: The card's number as CUDA counts.

    Returns:
        ``GPU-`` and the card's UUID, which no renumbering changes.
    """
    import torch

    return f"GPU-{torch.cuda.get_device_properties(number).uuid}"


def check_card(device: str, limit: int) -> None:
    """Refuses to go on while other programs hold much of a card's memory.

    Only the card that the setting names is looked at.

    Args:
        device: ``device.train``, numbered as ``split_device`` says.
        limit: Memory they may hold, in MiB; 0 checks nothing.

    Raises:
        Busy: They hold more.
    """
    kind, number = split_device(device)
    if not limit or kind != "cuda":
        return
    card = card_id(number)

    def ask(query: str) -> str:
        """Asks the driver's own tool one question about the card."""
        command = ["nvidia-smi", "-i", card, query, "--format=csv,noheader,nounits"]
        return subprocess.run(command, capture_output=True, text=True, check=True).stdout

    used = int(ask("--query-gpu=memory.used").strip())
    for line in ask("--query-compute-apps=pid,used_memory").splitlines():
        process, memory = (part.strip() for part in line.split(","))
        if process == str(os.getpid()) and memory.isdigit():
            used -= int(memory)
    if used > limit:
        raise Busy(f"other programs hold {used} MiB of the memory of {device}")
