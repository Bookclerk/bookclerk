#!/usr/bin/env python3
"""Tests for how a release is prepared, checked and used.

Run with ``python3 scripts/tests/test_release_assets.py`` from the repository
root. Needs PyYAML (``scripts/tests/requirements.txt``).
"""

from __future__ import annotations

import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
import zipfile
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "packaging" / "smoke"))

import library  # noqa: E402  (packaging/smoke/library.py)
import release_assets  # noqa: E402

VERSION = "1.2.3"
NAMES = [
    "Bookclerk_1.2.3_amd64.deb",
    "Bookclerk_1.2.3_amd64.AppImage",
    "Bookclerk_1.2.3_x64-setup.exe",
    "Bookclerk_1.2.3_aarch64.dmg",
    "bookclerk-server_1.2.3_amd64.deb",
    "bookclerk-platform-1.2.3-linux-x64-gnu.tar.gz",
    "bookclerk-platform-1.2.3-macos-arm64.tar.gz",
    "bookclerk-platform-1.2.3-windows-x64.zip",
]
DIGEST = "sha256:" + "b" * 64
IMAGES = json.dumps({f"ghcr.io/o/{name}": DIGEST for name in ("bookclerk", "bookclerk-dev", "bookclerk-demo")})
SBOM = json.dumps({"bomFormat": "CycloneDX", "components": [{"name": "serde"}]}).encode()


def workflow(name: str) -> dict:
    """Loads one of the repository's workflows."""
    return yaml.safe_load((ROOT / ".github" / "workflows" / name).read_text(encoding="utf-8"))


def packages(folder: Path, sbom: bytes = SBOM) -> None:
    """Writes one small file of every kind a release ships."""
    folder.mkdir(parents=True)
    for name in NAMES:
        path = folder / name
        if name.endswith(".zip"):
            with zipfile.ZipFile(path, "w") as packed:
                packed.writestr("bookclerk/SBOM.cdx.json", sbom)
                packed.writestr("bookclerk/plugins/pk/SBOM.cdx.json", b"another")
        elif name.endswith(".tar.gz"):
            with tarfile.open(path, "w:gz") as packed_tar:
                for inner, body in (("bookclerk/plugins/pk/SBOM.cdx.json", b"another"),
                                    ("bookclerk/SBOM.cdx.json", sbom)):
                    entry = tarfile.TarInfo(inner)
                    entry.size = len(body)
                    packed_tar.addfile(entry, io.BytesIO(body))
        else:
            path.write_bytes(name.encode())


class AssembleTests(unittest.TestCase):
    """A release is all of its files or none."""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.source = Path(folder.name) / "packages"
        self.target = Path(folder.name) / "release"

    def test_every_file_is_listed_and_checks_out(self) -> None:
        packages(self.source / "nested")
        release_assets.assemble(self.source, self.target, VERSION)
        listed = (self.target / "SHA256SUMS").read_text().split()[1::2]
        boms = [f"bookclerk-1.2.3-{t}.cdx.json" for t in ("linux-x64-gnu", "macos-arm64", "windows-x64")]
        self.assertEqual(sorted(listed), sorted(NAMES + boms))
        self.assertEqual(sorted(p.name for p in self.target.iterdir()), sorted([*listed, "SHA256SUMS"]))
        subprocess.run(["sha256sum", "--check", "--strict", "--quiet", "SHA256SUMS"], cwd=self.target, check=True)
        for name in boms:
            self.assertEqual((self.target / name).read_bytes(), SBOM)

    def refused(self, reason: str) -> None:
        """Asserts that the files are refused for ``reason`` and no list is written."""
        with self.assertRaisesRegex(release_assets.ReleaseAssetsError, reason):
            release_assets.assemble(self.source, self.target, VERSION)
        self.assertFalse((self.target / "SHA256SUMS").exists())

    def test_a_missing_doubled_empty_or_unknown_file_stops_it(self) -> None:
        packages(self.source)
        dmg = self.source / "Bookclerk_1.2.3_aarch64.dmg"
        body = dmg.read_bytes()
        dmg.unlink()
        self.refused("macOS: none")
        dmg.write_bytes(b"")
        self.refused("empty: Bookclerk_1.2.3_aarch64.dmg")
        dmg.write_bytes(body)
        (self.source / "again").mkdir()
        (self.source / "again" / dmg.name).write_bytes(body)
        self.refused("more than one")
        (self.source / "again" / dmg.name).rename(self.source / "Bookclerk_1.2.4_aarch64.dmg")
        self.refused("unexpected file: Bookclerk_1.2.4")

    def test_an_archive_without_its_bill_of_materials_stops_it(self) -> None:
        for sbom in (b"", b"[]", b'{"bomFormat": "CycloneDX", "components": []}'):
            with self.subTest(sbom=sbom), tempfile.TemporaryDirectory() as folder:
                self.source, self.target = Path(folder) / "packages", Path(folder) / "release"
                packages(self.source, sbom)
                self.refused("SBOM.cdx.json")

    def test_the_tested_images_are_listed(self) -> None:
        packages(self.source)
        lines = release_assets.assemble(self.source, self.target, VERSION, IMAGES)
        self.assertTrue(any(line.endswith("  bookclerk-1.2.3-images.json") for line in lines))
        self.assertEqual(json.loads((self.target / "bookclerk-1.2.3-images.json").read_text()), json.loads(IMAGES))

    def test_an_incomplete_or_malformed_image_list_stops_it(self) -> None:
        good = json.loads(IMAGES)
        other_owner = {**good, "ghcr.io/p/bookclerk": DIGEST}
        del other_owner["ghcr.io/o/bookclerk"]
        for images in ({}, {"ghcr.io/o/bookclerk": DIGEST}, other_owner, {**good, "ghcr.io/o/more": DIGEST},
                       {**good, "ghcr.io/o/bookclerk": "latest"}, {**good, "ghcr.io/o/bookclerk": DIGEST + "\n"},
                       {**good, "docker.io/o/bookclerk": DIGEST}, []):
            with self.subTest(images=images), self.assertRaises(release_assets.ReleaseAssetsError):
                release_assets.image_list(json.dumps(images))
        with self.assertRaises(release_assets.ReleaseAssetsError):
            release_assets.image_list("")

    def test_only_a_plain_version_is_released(self) -> None:
        for version in ("1.2", "1.2.3-rc.1", "01.2.3", "v1.2.3", "1.2.3\n", ""):
            with self.subTest(version=version), self.assertRaises(release_assets.ReleaseAssetsError):
                release_assets.select(NAMES, version)


class VerifyReleaseTests(unittest.TestCase):
    """``verify-release.sh`` accepts exactly what was prepared."""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        packages(self.work / "packages")
        self.release = self.work / "release"
        release_assets.assemble(self.work / "packages", self.release, VERSION, IMAGES)
        # `gh` answers a download with the folder, and an attestation check
        # with success only for the signer and commit a release must have.
        stub = self.work / "bin" / "gh"
        stub.parent.mkdir()
        stub.write_text(
            "#!/usr/bin/env bash\n"
            'if [[ "$1 $2" == "release download" ]]; then cp "$RELEASE"/* "${@: -1}"; exit; fi\n'
            '[[ "$1 $2" == "attestation verify" && "$3" == */SHA256SUMS && "$*" == *"--source-digest $BUILT"* \\\n'
            '  && "$*" == *"--signer-workflow o/r/.github/workflows/release-prepare.yml"* \\\n'
            '  && "$*" == *--deny-self-hosted-runners* ]]\n'
        )
        stub.chmod(0o755)

    def verify(self, tag: str = "v1.2.3", built: str = "a" * 40, *more: str) -> subprocess.CompletedProcess[str]:
        """Runs the script on the prepared folder, built from commit ``built``."""
        env = dict(os.environ, PATH=f"{self.work / 'bin'}:{os.environ['PATH']}", RELEASE=str(self.release),
                   BUILT=built, GITHUB_REPOSITORY="o/r")
        return subprocess.run(["bash", str(ROOT / "scripts/ci/verify-release.sh"), tag, "a" * 40, *more],
                              env=env, cwd=self.work, text=True, capture_output=True)

    def test_the_prepared_files_pass(self) -> None:
        result = self.verify()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_the_tested_images_are_handed_on(self) -> None:
        images = self.work / "images.json"
        result = self.verify("v1.2.3", "a" * 40, str(images))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(images.read_text()), json.loads(IMAGES))
        images.unlink()
        self.assertEqual(self.verify("v1.2.3", "a" * 40, images.name).returncode, 0)
        self.assertEqual(json.loads(images.read_text()), json.loads(IMAGES))
        for path in self.release.iterdir():
            path.unlink()
        self.release.rmdir()
        release_assets.assemble(self.work / "packages", self.release, VERSION)
        self.assertIn("which images were tested", self.verify("v1.2.3", "a" * 40, str(images)).stderr)

    def test_anything_else_is_refused(self) -> None:
        self.assertIn("was not made by", self.verify(built="b" * 40).stderr)
        self.assertNotEqual(self.verify(tag="v1.2.3-rc.1").returncode, 0)
        extra = self.release / "extra.exe"
        extra.write_bytes(b"x")
        self.assertIn("does not list: extra.exe", self.verify().stderr)
        extra.unlink()
        deb = self.release / NAMES[0]
        body = deb.read_bytes()
        deb.write_bytes(b"changed")
        self.assertNotEqual(self.verify().returncode, 0)
        deb.unlink()
        self.assertNotEqual(self.verify().returncode, 0)
        deb.write_bytes(body)
        self.assertEqual(self.verify().returncode, 0)
        (self.release / "SHA256SUMS").unlink()
        self.assertIn("has no SHA256SUMS", self.verify().stderr)


class PrepareWorkflowTests(unittest.TestCase):
    """``release-prepare.yml`` tests first, drafts only when asked, and never publishes."""

    def setUp(self) -> None:
        self.workflow = workflow("release-prepare.yml")
        self.jobs = self.workflow["jobs"]

    def test_only_a_person_starts_it_and_a_rehearsal_is_the_default(self) -> None:
        triggers = self.workflow[True]
        self.assertEqual(set(triggers), {"workflow_dispatch"})
        self.assertIs(triggers["workflow_dispatch"]["inputs"]["draft"]["default"], False)

    def test_only_the_draft_job_can_write(self) -> None:
        self.assertEqual(self.workflow["permissions"], {"contents": "read"})
        for name, job in self.jobs.items():
            writes = {scope for scope, right in job["permissions"].items() if right == "write"}
            with self.subTest(job=name):
                self.assertEqual(writes, {"contents", "id-token", "attestations"} if name == "draft" else set())
        self.assertIn("inputs.draft", self.jobs["draft"]["if"])

    def test_nothing_publishes_a_release(self) -> None:
        for path in sorted((ROOT / ".github" / "workflows").glob("*.y*ml")):
            for name, job in yaml.safe_load(path.read_text(encoding="utf-8"))["jobs"].items():
                for step in job.get("steps", []):
                    run = step.get("run", "").replace("\\\n", " ")
                    with self.subTest(workflow=path.name, job=name):
                        self.assertNotRegex(run, r"gh release (edit|upload|delete)|--draft=false")
                        for line in re.findall(r"gh release create.*", run):
                            self.assertEqual((path.name, name), ("release-prepare.yml", "draft"))
                            self.assertIn("--draft ", line)

    def test_a_draft_waits_for_every_check(self) -> None:
        self.assertEqual(set(self.jobs["assemble"]["needs"]), {"plan", "images", "packages", "release-tests"})
        condition = self.jobs["assemble"]["if"]
        for job in ("plan", "packages", "release-tests", "images"):
            self.assertIn(f"needs.{job}.result == 'success'", condition)
        self.assertIn("needs.images.result == 'skipped' && !inputs.draft", condition)
        self.assertEqual(self.jobs["draft"]["needs"], "assemble")

    def test_the_tested_digests_reach_the_release(self) -> None:
        gather = next(step for step in self.jobs["assemble"]["steps"] if "release_assets.py" in step.get("run", ""))
        self.assertEqual(gather["env"]["IMAGES"], "${{ needs.plan.outputs.images }}")
        self.assertIn('--images "$IMAGES"', gather["run"])
        self.assertIn("steps.plan.outputs.images", self.jobs["plan"]["outputs"]["images"])

    def test_inputs_reach_scripts_only_through_the_environment(self) -> None:
        for name, job in self.jobs.items():
            for step in job.get("steps", []):
                with self.subTest(job=name, step=step.get("name")):
                    self.assertNotIn("${{", step.get("run", ""))

    def test_the_release_tests_exist(self) -> None:
        """Every test named in release-blockers.sh is still written somewhere."""
        script = (ROOT / "scripts/ci/release-blockers.sh").read_text(encoding="utf-8")
        groups = self.jobs["release-tests"]["strategy"]["matrix"]["group"]
        for group in groups:
            self.assertRegex(script, rf"(?m)^  {group}\)$")
        names = [name for name in re.findall(r"\b[a-z]+(?:_[a-z]+){4,}\b", script)]
        self.assertEqual(len(names), 7)
        for name in names:
            with self.subTest(test=name):
                found = subprocess.run(["git", "grep", "-lE", rf"fn {name}\(", "--", "crates"], cwd=ROOT,
                                       capture_output=True, text=True, check=True)
                self.assertEqual(len(found.stdout.split()), 1)


class SmokeLibraryTests(unittest.TestCase):
    """The made-up audiobook is a well-formed file."""

    def test_the_audiobook_is_tagged_mpeg_audio(self) -> None:
        book = library.audiobook("A Title", "Someone", frames=3)
        self.assertEqual(book[:5], b"ID3\x03\x00")
        size = 0
        for byte in book[6:10]:
            self.assertLess(byte, 0x80)
            size = size << 7 | byte
        self.assertIn(b"TPE1\x00\x00\x00\x08\x00\x00\x00Someone", book[10:10 + size])
        audio = book[10 + size:]
        self.assertEqual(len(audio), 3 * 417)
        for start in range(0, len(audio), 417):
            self.assertEqual(audio[start:start + 4], b"\xff\xfb\x90\x64")

    def test_only_an_unchecked_sign_in_is_asked_again(self) -> None:
        busy = b'{"error":"session_check_unavailable"}'
        answers = {"/busy": [(503, "1", busy), (200, "", b"ok")], "/down": [(503, "1", b'{"error":"other"}')]}

        class Handler(BaseHTTPRequestHandler):
            """Gives each path's answers in turn."""

            def do_GET(self) -> None:
                status, wait, body = answers[self.path].pop(0)
                self.send_response(status)
                if wait:
                    self.send_header("Retry-After", wait)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *args: object) -> None:
                """Keeps the test's output clean."""

        server = HTTPServer(("127.0.0.1", 0), Handler)
        self.addCleanup(server.server_close)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        client = library.Client(f"http://127.0.0.1:{server.server_port}")
        self.assertEqual(client.send("GET", "/busy"), (200, b"ok"))
        self.assertEqual(client.send("GET", "/down")[0], 503)


if __name__ == "__main__":
    unittest.main()
