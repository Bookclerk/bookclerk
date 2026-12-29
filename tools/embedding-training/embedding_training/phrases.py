"""Search phrases, written by a local chat model from descriptions."""

from __future__ import annotations

import concurrent.futures
import itertools
import json
import random
import re
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from .files import drop_unfinished, read_lines
from .settings import Environment, Recipe
from .testsets import owned_authors
from .texts import body, words

#: What the chat model is asked.
PROMPT = """\
You help a library test its search. Below is a book's description. Write \
three different things a reader might type into a search box when they want a \
book like this one, without knowing that this book exists.

- One about the mood or feeling, one about the setting or situation, one \
about the theme or kind of story.
- 3 to 12 words each, in plain everyday words, the way people really type. \
No quotation marks, no full sentences needed.
- Never use the title, an author, or the name of a character, place in the \
story, series or publisher.

Answer with the three lines only.

Description:
{}"""

#: Books are drawn from this many rows, so that a short trial run of the
#: first stage has phrases too.
DRAWN_FROM = 100_000

#: Most bytes read of one answer.
MOST_BYTES = 1 << 20


def accept(title: str, description: str, answer: str) -> list[str]:
    """Reads a chat model's answer and drops lines that give the book away.

    Args:
        title: The book's title.
        description: Its description, whose capitalized words count as names.
        answer: What the model wrote.

    Returns:
        At most three phrases of 3 to 14 words.
    """
    short = " ".join(words(title.split(":")[0]))
    names = {name.lower() for name in re.findall(r"(?<=[a-z,;] )[A-Z][a-z]{2,}", description)}
    kept = []
    for line in answer.splitlines():
        phrase = re.sub(r"^\s*(?:[-*•]|\d+[.)])\s*", "", line).strip(' "“”*')
        parts = phrase.split()
        if not 3 <= len(parts) <= 14:
            continue
        if len(short) > 4 and short in " ".join(words(phrase)):
            continue
        # A capital inside the phrase that the description also has.
        if any(p[0].isupper() and p.strip(".,'’s").lower() in names for p in parts[1:]):
            continue
        kept.append(phrase)
    return kept[:3]


def read_reply(reply: bytes) -> str:
    """Takes the text out of a chat server's reply.

    Args:
        reply: The body of the reply.

    Returns:
        The model's answer.

    Raises:
        ValueError: The reply has another shape.
    """
    try:
        text = json.loads(reply)["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError, RecursionError) as error:
        raise ValueError("not a chat completion") from error
    if not isinstance(text, str):
        raise ValueError("the answer is not text")
    return text.strip()


def ask(environment: Environment, recipe: Recipe, description: str) -> str:
    """Asks for one book's phrases.

    Args:
        environment: Where the chat server is.
        recipe: How to ask.
        description: The book's description.

    Returns:
        The answer; empty when the server refuses the text as too long.

    Raises:
        OSError: The server does not answer after four tries.
    """
    settings = recipe.phrases
    question = {
        "messages": [{"role": "user", "content": PROMPT.format(description)}],
        "temperature": settings.temperature,
        "top_p": settings.top_p,
        "max_tokens": settings.max_tokens,
        "seed": settings.seed,
        "chat_template_kwargs": {"enable_thinking": False},
    }
    request = urllib.request.Request(
        environment.chat.url.rstrip("/") + "/v1/chat/completions",
        json.dumps(question).encode(),
        {"Content-Type": "application/json"},
    )
    for wait in (5, 10, 15, None):
        try:
            with urllib.request.urlopen(request, timeout=600) as reply:
                return read_reply(reply.read(MOST_BYTES))
        except urllib.error.HTTPError as error:
            if error.code == 400:
                return ""
            if wait is None:
                raise
        except OSError:
            if wait is None:
                raise
        time.sleep(wait)
    raise AssertionError("the last try returns or raises")


def choose(
    environment: Environment, books: Path, count: int, shortest: int
) -> list[dict[str, Any]]:
    """Draws English books with a description worth asking about.

    Args:
        environment: Where the owned audiobooks' authors are.
        books: ``train.jsonl`` or ``val.jsonl``.
        count: How many.
        shortest: Fewest characters of a description.

    Returns:
        Rows without phrases.
    """
    owned = owned_authors(environment)
    found = [
        {
            "title": b["title"],
            "text": b["text"],
            "g": b["authors"][0],
            "authors": b["authors"],
            "work": b["id"],
        }
        for b in read_lines(books, DRAWN_FROM)
        if b["lang"] == "eng" and shortest <= b["chars"] <= 1600 and owned.isdisjoint(b["authors"])
    ]
    return random.Random(11).sample(found, min(count, len(found)))


def phrases(environment: Environment, recipe: Recipe) -> str:
    """Writes ``phrases.jsonl`` and, for testing, ``phrases-dev.jsonl``.

    Can be stopped at any time and goes on where it was.

    Args:
        environment: Where the chat server and the work folder are.
        recipe: How many books, and how to ask.

    Returns:
        A summary with the counts.
    """
    settings, summary = recipe.phrases, []
    jobs = (
        ("phrases-dev.jsonl", "val.jsonl", settings.test_books, 300),
        ("phrases.jsonl", "train.jsonl", settings.books, 250),
    )
    with concurrent.futures.ThreadPoolExecutor(environment.chat.parallel) as pool:
        for name, source, count, shortest in jobs:
            out = environment.file("data", name)
            drop_unfinished(out)
            done = {row["work"] for row in read_lines(out)} if out.exists() else set()
            books = choose(environment, environment.file("data", source), count, shortest)
            todo = iter([book for book in books if book["work"] not in done])
            kept = len(done)
            with out.open("a", encoding="utf-8") as file:
                while block := list(itertools.islice(todo, 320)):
                    texts = [body(book["text"]) for book in block]
                    answers = pool.map(lambda text: ask(environment, recipe, text), texts)
                    for book, text, answer in zip(block, texts, answers, strict=True):
                        if found := accept(book["title"], text, answer):
                            row = json.dumps(book | {"phrases": found}, ensure_ascii=False)
                            file.write(row + "\n")
                            kept += 1
                    file.flush()
                    print(f"{name}: {kept} books", flush=True)
            summary.append(f"{name}: phrases for {kept} of {len(books)} books")
    return "; ".join(summary)
