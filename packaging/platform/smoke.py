#!/usr/bin/env python3
"""Runs the platform archive on this computer and uses it as its first owner does.

    smoke.py <bookclerk-platform-….tar.gz | .zip> [<older archive>]

The archive is unpacked into a folder of its own and `bookclerkd` started from
there on a new files folder: nothing is installed and no path outside the
temporary folder is written. The Owner signs in, adds an audiobook and finds
it stored (`packaging/smoke/library.py`), which takes the jailed database,
storage and media helpers. Then the daemon is stopped, started again, and must
still have the book.

Then it is updated and the update undone, as docs/server/install.md says: the
older archive, in a folder of its own, makes a second library, the newer one
opens it, and the older one opens it again. Without an older archive a second
copy of the same one stands in for it, which still tests that a library does
not depend on the folder it was started from. An older version may refuse the
library only because the newer one changed the released database layout.

It runs on Linux, macOS and Windows, with nothing but Python.
"""

from __future__ import annotations

import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

#: The client that uses the library.
LIBRARY = Path(__file__).resolve().parents[1] / "smoke" / "library.py"

#: Files every platform bundle carries beside its programs.
BUNDLED = ("LICENSE", "TRADEMARK.md", "THIRD-PARTY-NOTICES.txt", "SBOM.cdx.json", "ui/dist/index.html")

#: Seconds a start may take, which installs the platform plugins the first time.
START_TIMEOUT = 180

#: What a version logs when it refuses a library with a newer layout.
NEWER_LAYOUT = "newer than this binary"

#: Seconds the daemon gets to stop.
STOP_TIMEOUT = 60


class NewerLayoutError(Exception):
    """An older version refused a library whose layout a newer one changed."""


def unpack(archive: Path, into: Path) -> Path:
    """Unpacks the archive and returns the folder that holds ``bookclerkd``.

    # Errors
    Exits when the archive lacks a file every bundle carries.
    """
    if archive.suffix == ".zip":
        shutil.unpack_archive(archive, into)
    else:
        shutil.unpack_archive(archive, into, filter="data")
    daemon = "bookclerkd.exe" if os.name == "nt" else "bookclerkd"
    found = sorted(into.rglob(daemon))
    if len(found) != 1:
        sys.exit(f"::error::{archive.name} holds {len(found)} {daemon}")
    bundle = found[0].parent
    for name in BUNDLED:
        file = bundle / name
        if not file.is_file() or file.stat().st_size == 0:
            sys.exit(f"::error::{archive.name} has no {name}")
    return bundle


def free_port() -> int:
    """Returns a loopback port nothing listens on."""
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return int(probe.getsockname()[1])


class Daemon:
    """``bookclerkd`` from the bundle, running while the ``with`` block does."""

    def __init__(self, bundle: Path, env: dict[str, str], url: str, log: Path) -> None:
        self.bundle = bundle
        self.env = env
        self.url = url
        self.log = log
        self.process: subprocess.Popen[bytes] | None = None

    def __enter__(self) -> Daemon:
        """Starts the daemon and waits until it answers.

        # Errors
        ``NewerLayoutError`` when it stops for that reason. Exits, with the
        daemon's log, when it stops for another or does not answer in time.
        """
        flags = subprocess.CREATE_NEW_PROCESS_GROUP if sys.platform == "win32" else 0
        with self.log.open("ab") as log:
            self.process = subprocess.Popen(
                [self.bundle / "bookclerkd"], env=self.env, stdout=log, stderr=log, creationflags=flags
            )
        deadline = time.monotonic() + START_TIMEOUT
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        while time.monotonic() < deadline and self.process.poll() is None:
            try:
                with opener.open(f"{self.url}/health", timeout=5):
                    return self
            except OSError:
                time.sleep(1)
        stopped = self.process.poll() is not None
        if stopped and NEWER_LAYOUT in self.log.read_text(encoding="utf-8", errors="replace"):
            raise NewerLayoutError
        self.fail("bookclerkd did not answer /health")
        return self

    def __exit__(self, *_: object) -> None:
        """Stops the daemon and waits for it.

        Elsewhere it is asked to stop, as a service manager does. Windows has
        no such request for a program without a console of its own, so there
        it ends at once, and the next start finds what a crash would leave.
        """
        assert self.process is not None
        if self.process.poll() is None:
            if sys.platform == "win32":
                self.process.send_signal(signal.CTRL_BREAK_EVENT)
            else:
                self.process.terminate()
        try:
            self.process.wait(STOP_TIMEOUT)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            print(f"::warning::bookclerkd was still running after {STOP_TIMEOUT} s", file=sys.stderr)

    def fail(self, message: str) -> None:
        """Prints the daemon's log and exits with ``message``."""
        print(self.log.read_text(encoding="utf-8", errors="replace"), file=sys.stderr)
        if self.process is not None and self.process.poll() is None:
            self.process.kill()
        sys.exit(f"::error::{message}")

    def use(self, step: str, state: Path, books: Path) -> None:
        """Runs ``library.py`` against the daemon.

        # Arguments
        * ``step``: ``first`` or ``again``.
        * ``state``: where ``library.py`` keeps what it made.
        * ``books``: the folder the library stores its books in.
        """
        env = dict(os.environ)
        if step == "first":
            token = subprocess.run(
                [self.bundle / "bookclerk", "daemon", "token"], env=self.env, stdout=subprocess.PIPE, check=True
            )
            env["BOOKCLERK_SMOKE_TOKEN"] = token.stdout.decode().strip()
        done = subprocess.run(
            [sys.executable, LIBRARY, step, "--url", self.url, "--state", state, "--books", books], env=env, check=False
        )
        if done.returncode != 0:
            self.fail(f"the library could not be used ({step} start)")


class Library:
    """A new library in a folder of its own, for one bundle after another."""

    def __init__(self, work: Path) -> None:
        self.work = work
        self.files = work / "library"
        self.files.mkdir(parents=True)
        self.starts = 0

    def start(self, bundle: Path, step: str) -> None:
        """Starts the bundle's daemon on the library, uses it and stops it.

        # Arguments
        * ``bundle``: the folder that holds ``bookclerkd``.
        * ``step``: ``first`` or ``again`` (see ``library.py``).

        # Errors
        As ``Daemon``; exits when the library can't be used.
        """
        port = free_port()
        env = {name: value for name, value in os.environ.items() if not name.startswith("BOOKCLERK_")}
        env["BOOKCLERK_FILES_DIR"] = str(self.files)
        env["BOOKCLERK_DAEMON_LISTEN"] = f"127.0.0.1:{port}"
        self.starts += 1
        log = self.work / f"start-{self.starts}.log"
        with Daemon(bundle, env, f"http://127.0.0.1:{port}", log) as daemon:
            daemon.use(step, self.work / "state.json", self.files / "Audiobooks")


def main() -> int:
    """Reads the command line and returns the exit status."""
    if len(sys.argv) not in (2, 3):
        print("usage: smoke.py <platform archive> [<older archive>]", file=sys.stderr)
        return 2
    archive = Path(sys.argv[1]).resolve()
    older_archive = Path(sys.argv[-1]).resolve()
    # Windows can hold a file for a moment after its process ended.
    with tempfile.TemporaryDirectory(prefix="bookclerk-smoke-", ignore_cleanup_errors=True) as directory:
        work = Path(directory).resolve()
        bundle = unpack(archive, work / "bundle")
        library = Library(work / "new")
        library.start(bundle, "first")
        library.start(bundle, "again")
        print(f"{archive.name}: a new library works", flush=True)

        older = unpack(older_archive, work / "older")
        library = Library(work / "updated")
        library.start(older, "first")
        library.start(bundle, "again")
        print(f"{archive.name}: keeps the library of {older_archive.name}", flush=True)
        try:
            library.start(older, "again")
            print(f"{older_archive.name}: opens it again after the update", flush=True)
        except NewerLayoutError:
            print(
                f"::notice::{archive.name} changed the database layout, so going back to {older_archive.name} "
                "takes the recovery point made before the update."
            )
    print(f"the platform archive works: {archive.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
