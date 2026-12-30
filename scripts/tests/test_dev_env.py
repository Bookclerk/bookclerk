#!/usr/bin/env python3
"""Dev Container, provision script and Dockerfile consistency checks.

The Dev Container image installs its tools through scripts/dev-env/provision.sh
so there is one list of what a development environment needs. These tests keep
that list, the CI tool pins, the base-image pins and the two Dev Container
configurations from drifting apart.
"""

from __future__ import annotations

import importlib.util
import io
import json
import os
import random
import re
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from types import ModuleType
from unittest.mock import patch

import yaml

ROOT = Path(__file__).resolve().parents[2]


def _load(name: str, path: Path) -> ModuleType:
    """Import a script that is not on the module path."""
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


tool_versions = _load("tool_versions", ROOT / "scripts" / "tool_versions.py")
desktop_packages = _load("desktop_packages", ROOT / "scripts" / "desktop_packages.py")
PROVISION = ROOT / "scripts" / "dev-env" / "provision.sh"
DEVCONTAINER_DOCKERFILE = ROOT / ".devcontainer" / "Dockerfile"
DEVCONTAINER_DEFAULT = ROOT / ".devcontainer" / "devcontainer.json"
DEVCONTAINER_DESKTOP = ROOT / ".devcontainer" / "devcontainer.linux-desktop.json"
CI_WORKFLOW = ROOT / ".github" / "workflows" / "ci.yml"
DEPENDABOT = ROOT / ".github" / "dependabot.yml"
PUBLISH_WORKFLOW = ROOT / ".github" / "workflows" / "images-publish.yml"
TOOL_VERSIONS = ROOT / ".tool-versions"

# Keys the Linux desktop configuration must share verbatim with the default
# one; it only adds mounts, runArgs and desktop environment variables.
SHARED_DEVCONTAINER_KEYS = (
    "build",
    "workspaceFolder",
    "remoteUser",
    "updateRemoteUserUID",
    "forwardPorts",
    "portsAttributes",
    "postCreateCommand",
    "postStartCommand",
    "customizations",
)

# `image:tag@sha256:<64 hex>`; the registry may carry a port.
PINNED_REF = re.compile(r"^[^\s:@/]+(?::\d+)?(?:/[^\s:@/]+)*:[^\s@:/]+@sha256:[0-9a-f]{64}$")

# Debian release codenames that may appear in base-image tags.
DEBIAN_CODENAMES = ("bullseye", "bookworm", "trixie", "forky")


def _tracked_dockerfiles() -> list[Path]:
    """Return every tracked Dockerfile in the repository.

    Returns:
        Absolute paths of tracked files named ``Dockerfile``.
    """
    out = subprocess.run(
        ["git", "ls-files", "*Dockerfile"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    return [ROOT / line for line in out.splitlines() if line.endswith("Dockerfile")]


def _base_images(dockerfile: Path) -> list[str]:
    """Return the external base images a Dockerfile builds from.

    Flags such as ``--platform`` are skipped, and FROM lines that name an
    earlier stage or a build argument are left out: Dependabot can pin
    neither, and neither pulls an image of its own.

    Args:
        dockerfile: Dockerfile to read.

    Returns:
        Each external image reference (``name:tag@sha256:...`` when pinned).
    """
    images: list[str] = []
    stages: set[str] = set()
    for raw in dockerfile.read_text(encoding="utf-8").splitlines():
        tokens = raw.split()
        if not tokens or tokens[0].upper() != "FROM":
            continue
        args = [t for t in tokens[1:] if not t.startswith("--")]
        if not args:
            continue
        image = args[0]
        if not image.startswith("$") and image.lower() not in stages:
            images.append(image)
        if len(args) >= 3 and args[1].upper() == "AS":
            stages.add(args[2].lower())
    return images


def _split_ref(ref: str) -> tuple[str, str, str]:
    """Split a pinned image reference into name, tag and digest.

    Args:
        ref: ``name:tag@sha256:<hex>``, as accepted by ``PINNED_REF``.

    Returns:
        The image name, tag and ``sha256:<hex>`` digest.
    """
    name_tag, digest = ref.split("@", 1)
    name, tag = name_tag.rsplit(":", 1)
    return name, tag, digest


def _tool_versions() -> dict[str, str]:
    """Return the central tool pins in ``.tool-versions``.

    Returns:
        Tool name to version, as ``scripts/tool_versions.py`` parses them.
    """
    return tool_versions.parse_pins(TOOL_VERSIONS.read_text(encoding="utf-8"))


def _setup_steps(action: str) -> list[tuple[str, dict]]:
    """Return every step that uses an action, across the workflows.

    Args:
        action: Action name without the ref, e.g. ``astral-sh/setup-uv``.

    Returns:
        ``(workflow:job, step)`` for each such step.
    """
    found: list[tuple[str, dict]] = []
    for workflow in sorted((ROOT / ".github" / "workflows").glob("*.yml")):
        jobs = yaml.safe_load(workflow.read_text(encoding="utf-8")).get("jobs", {})
        for name, job in jobs.items():
            for step in job.get("steps", []):
                if str(step.get("uses", "")).split("@", 1)[0] == action:
                    found.append((f"{workflow.name}:{name}", step))
    return found


class ProvisionScriptTests(unittest.TestCase):
    """The provision script is the Dev Container's one tool list."""

    def test_nextest_comes_from_tool_versions(self) -> None:
        """provision.sh and CI both install the ``cargo-nextest`` pin in ``.tool-versions``."""
        script = PROVISION.read_text(encoding="utf-8")
        self.assertIn('awk \'$1 == "cargo-nextest" { print $2 }\' "${repo}/.tool-versions"', script)
        self.assertNotRegex(script, r'NEXTEST_VERSION="[0-9]')
        ci = re.findall(r"tool:\s*cargo-nextest@(.+)$", CI_WORKFLOW.read_text(encoding="utf-8"), re.MULTILINE)
        self.assertTrue(ci, "cargo-nextest install not found in ci.yml")
        self.assertEqual({"${{ steps.pins.outputs.cargo-nextest }}"}, set(ci))
        dockerfile = DEVCONTAINER_DOCKERFILE.read_text(encoding="utf-8")
        self.assertIn("COPY .tool-versions /tmp/bookclerk-dev/.tool-versions", dockerfile)

    def test_rust_comes_from_tool_versions(self) -> None:
        """rust-toolchain.toml, provision.sh and every CI Rust install use the ``rust`` pin."""
        pins = _tool_versions()
        toolchain = (ROOT / "rust-toolchain.toml").read_text(encoding="utf-8")
        self.assertEqual(pins["rust"], tool_versions.toolchain_channel(toolchain))
        script = PROVISION.read_text(encoding="utf-8")
        self.assertIn('awk \'$1 == "rust" { print $2 }\' "${repo}/.tool-versions"', script)
        self.assertIn('rustup toolchain install "${RUST_VERSION}"', script)
        self.assertNotIn("rustup toolchain install stable", script)
        steps = _setup_steps("dtolnay/rust-toolchain")
        self.assertTrue(steps, "no dtolnay/rust-toolchain step found")
        for where, step in steps:
            with self.subTest(job=where):
                toolchain_input = str((step.get("with") or {}).get("toolchain", ""))
                # Nightly-only jobs pin a dated nightly; the reusable publisher
                # takes the caller's toolchain. Everything else reads the pin.
                if toolchain_input.startswith("nightly-") or toolchain_input == "${{ inputs.rust_toolchain }}":
                    continue
                self.assertEqual("${{ steps.pins.outputs.rust }}", toolchain_input)
                # rust-toolchain.toml lists rustfmt and clippy; a pinned
                # release is not the runner's preinstalled stable, so a step
                # that skipped them would leave rustup installing them on the
                # first cargo call, where parallel calls race (bin/cargo-fmt).
                components = str((step.get("with") or {}).get("components", ""))
                self.assertLessEqual({"rustfmt", "clippy"}, {c.strip() for c in components.split(",")})
        for workflow in sorted((ROOT / ".github" / "workflows").glob("*.yml")):
            jobs = yaml.safe_load(workflow.read_text(encoding="utf-8")).get("jobs", {})
            for name, job in jobs.items():
                ids: list[str] = []
                for step in job.get("steps", []):
                    if "steps.pins.outputs.rust" in str(step.get("with") or {}):
                        with self.subTest(job=f"{workflow.name}:{name}"):
                            self.assertIn("pins", ids, "the Read tool pins step must come first")
                    if step.get("id"):
                        ids.append(step["id"])

    def test_tool_versions_parses(self) -> None:
        """``.tool-versions`` holds exactly the pins ``scripts/tool_versions.py`` knows."""
        pins = _tool_versions()
        self.assertEqual(tool_versions.parse_pins(TOOL_VERSIONS.read_text(encoding="utf-8")), pins)
        # actions/setup-node takes the first line its pattern matches,
        # `^(?:node(js)?\s+)?v?(?<version>[^\s]+)$` (multiline), so check it
        # reads our Node.js pin rather than another tool's line or a comment.
        found = re.search(
            r"^(?:node(js)?\s+)?v?(?P<version>[^\s]+)$",
            TOOL_VERSIONS.read_text(encoding="utf-8"),
            re.MULTILINE,
        )
        self.assertIsNotNone(found)
        self.assertEqual(pins["nodejs"], found.group("version"))

    def test_workflows_read_node_and_uv_from_tool_versions(self) -> None:
        """Every setup-node and setup-uv step reads ``.tool-versions``, never a literal."""
        for action, file_key, literal_key in (
            ("actions/setup-node", "node-version-file", "node-version"),
            ("astral-sh/setup-uv", "version-file", "version"),
        ):
            steps = _setup_steps(action)
            self.assertTrue(steps, f"no {action} step found")
            for where, step in steps:
                with self.subTest(action=action, job=where):
                    inputs = step.get("with") or {}
                    self.assertEqual(".tool-versions", inputs.get(file_key))
                    self.assertNotIn(literal_key, inputs)

    def test_images_match_tool_versions(self) -> None:
        """Every Node.js and uv base image is the version ``.tool-versions`` pins."""
        pins = _tool_versions()
        seen: set[str] = set()
        for dockerfile in _tracked_dockerfiles():
            for ref in _base_images(dockerfile):
                if "@" not in ref:
                    continue
                name, tag, _ = _split_ref(ref)
                where = f"{dockerfile.relative_to(ROOT)}: {name}"
                with self.subTest(image=where):
                    if name == "node":
                        seen.add(name)
                        self.assertEqual(pins["nodejs"], tag.split("-", 1)[0].split(".", 1)[0])
                    elif name == "ghcr.io/astral-sh/uv":
                        seen.add(name)
                        self.assertEqual(pins["uv"], tag)
        self.assertEqual({"node", "ghcr.io/astral-sh/uv"}, seen)

    def test_bump_workflow_reads_tools_from_the_script(self) -> None:
        """tool-versions-bump.yml bumps whatever ``tool_versions.py bumpable`` lists."""
        workflow = yaml.safe_load(
            (ROOT / ".github" / "workflows" / "tool-versions-bump.yml").read_text(encoding="utf-8")
        )
        runs = "\n".join(step.get("run", "") for step in workflow["jobs"]["bump"]["steps"])
        self.assertIn("for tool in $(python3 scripts/tool_versions.py bumpable); do", runs)
        self.assertNotIn("matrix", workflow["jobs"]["bump"].get("strategy", {}))

    def test_dependabot_leaves_tool_versions_pins_alone(self) -> None:
        """Dependabot skips the uv image and Node.js majors, which .tool-versions owns."""
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        docker = next(u for u in config["updates"] if u["package-ecosystem"] == "docker")
        ignored = {i["dependency-name"]: i.get("update-types") for i in docker.get("ignore", [])}
        # Dependabot drops the registry host from the name it matches ignores
        # against (#669 bumped the uv image while only the full reference
        # was ignored), so the host-less name is the one that counts.
        self.assertEqual(None, ignored.get("astral-sh/uv", "missing"))
        self.assertEqual(["version-update:semver-major"], ignored.get("node"))

    def test_npm_pins_match_tool_versions(self) -> None:
        """A tool's npm packages are pinned to exactly its ``.tool-versions`` version, lockfile included.

        Playwright's image only ships its own release's browsers, so
        ``@playwright/test`` or the ``playwright-core`` override on another
        version fails the UI visual jobs. TypeScript is one version wherever
        the repository type-checks.
        """
        pins = _tool_versions()
        checked = 0
        for tool in (t for t in tool_versions.TOOLS if t.npm_dirs):
            for npm_dir in tool.npm_dirs:
                manifest = json.loads((ROOT / npm_dir / "package.json").read_text(encoding="utf-8"))
                lock = json.loads((ROOT / npm_dir / "package-lock.json").read_text(encoding="utf-8"))
                declared = {
                    **manifest.get("dependencies", {}),
                    **manifest.get("devDependencies", {}),
                }
                for package in tool.npm_packages:
                    checked += 1
                    with self.subTest(tool=tool.name, npm_dir=npm_dir, package=package):
                        pinned = [v for v in (declared.get(package), manifest.get("overrides", {}).get(package)) if v]
                        self.assertTrue(pinned, f"{npm_dir}/package.json does not pin {package}")
                        self.assertEqual({pins[tool.name]}, set(pinned))
                        self.assertEqual(pins[tool.name], lock["packages"][f"node_modules/{package}"]["version"])
        self.assertGreater(checked, 0, "no tool pins npm packages")

    def test_typescript_pin_covers_every_package(self) -> None:
        """Every tracked package.json that declares TypeScript follows the pin, or is a TypeDoc package.

        A directory left off ``TYPESCRIPT_DIRS`` would keep its own
        TypeScript, which neither the bump workflow nor Dependabot moves.
        """
        listed = subprocess.run(
            ["git", "ls-files", "-z", "--", "package.json", "*/package.json"],
            cwd=ROOT,
            capture_output=True,
            check=True,
        ).stdout.decode("utf-8")
        declaring = set()
        for name in filter(None, listed.split("\0")):
            manifest = json.loads((ROOT / name).read_text(encoding="utf-8"))
            sections = ("dependencies", "devDependencies", "peerDependencies", "optionalDependencies", "overrides")
            if any("typescript" in manifest.get(section, {}) for section in sections):
                declaring.add(str(Path(name).parent))
        self.assertEqual(declaring, set(tool_versions.TYPESCRIPT_DIRS) | set(tool_versions.TYPEDOC_DIRS))
        self.assertFalse(set(tool_versions.TYPESCRIPT_DIRS) & set(tool_versions.TYPEDOC_DIRS))

    def test_typedoc_packages_hold_typescript_below_7(self) -> None:
        """TypeDoc lives only in its own packages, on TypeScript 6, which Dependabot keeps below 7.

        TypeDoc peers on TypeScript 6.0 at most: beside TypeScript 7 it
        fails ``npm ci`` (#1772, #1808).
        """
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        for npm_dir in tool_versions.TYPEDOC_DIRS:
            with self.subTest(npm_dir=npm_dir):
                manifest = json.loads((ROOT / npm_dir / "package.json").read_text(encoding="utf-8"))
                self.assertRegex(manifest["devDependencies"]["typescript"], r"\A6\.[0-9]+\.[0-9]+\Z")
                self.assertIn("typedoc", manifest["devDependencies"])
                updates = [
                    u
                    for u in config["updates"]
                    if u["package-ecosystem"] == "npm" and f"/{npm_dir}" in (u.get("directories") or [u.get("directory")])
                ]
                self.assertEqual(1, len(updates), f"/{npm_dir} needs one Dependabot entry")
                self.assertIn(
                    {"dependency-name": "typescript", "versions": [">=7"]},
                    updates[0].get("ignore", []),
                )
        for npm_dir in tool_versions.TYPESCRIPT_DIRS:
            with self.subTest(npm_dir=npm_dir):
                manifest = json.loads((ROOT / npm_dir / "package.json").read_text(encoding="utf-8"))
                self.assertNotIn("typedoc", manifest.get("devDependencies", {}))
                self.assertNotIn("typedoc", manifest.get("dependencies", {}))

    def test_workflow_images_match_tool_versions(self) -> None:
        """Every workflow job running in a tool's image uses the pinned tag, all on one digest."""
        pins = _tool_versions()
        checked = 0
        for tool in (t for t in tool_versions.TOOLS if t.image is not None):
            digests: set[str] = set()
            for workflow in sorted((ROOT / ".github" / "workflows").glob("*.yml")):
                for line in workflow.read_text(encoding="utf-8").splitlines():
                    found = re.fullmatch(rf"\s*image:\s+{re.escape(tool.image)}:(\S+)", line)
                    if found is None:
                        continue
                    checked += 1
                    with self.subTest(workflow=workflow.name, image=tool.image):
                        tag, _, digest = found.group(1).partition("@")
                        self.assertEqual(tool.image_tag.format(version=pins[tool.name]), tag)
                        self.assertRegex(digest, r"\Asha256:[0-9a-f]{64}\Z")
                        digests.add(digest)
            with self.subTest(image=tool.image):
                self.assertLessEqual(len(digests), 1, f"{tool.image} is pinned to more than one digest")
        self.assertGreater(checked, 0, "no workflow runs in a pinned tool image")

    def test_bump_workflow_commits_what_apply_writes(self) -> None:
        """tool-versions-bump.yml commits the files ``apply`` and the lockfile step change, with a token allowed to push workflows."""
        workflow = yaml.safe_load(
            (ROOT / ".github" / "workflows" / "tool-versions-bump.yml").read_text(encoding="utf-8")
        )
        steps = workflow["jobs"]["publish"]["steps"]
        create = next(s for s in steps if str(s.get("uses", "")).startswith("peter-evans/create-pull-request@"))
        paths = set(create["with"]["add-paths"].split())
        self.assertLessEqual({".tool-versions", "rust-toolchain.toml", "*Dockerfile", ".github/workflows/*.yml"}, paths)
        if any(t.npm_dirs for t in tool_versions.TOOLS):
            self.assertLessEqual({"*package.json", "*package-lock.json"}, paths)
        app = next(s for s in steps if s.get("id") == "app")
        self.assertEqual("write", app["with"].get("permission-workflows"))

    def test_dependabot_leaves_npm_tool_pins_alone(self) -> None:
        """Dependabot skips the npm packages ``.tool-versions`` owns, in their directory."""
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        for tool in (t for t in tool_versions.TOOLS if t.npm_dirs):
            for update in (u for u in config["updates"] if u["package-ecosystem"] == "npm"):
                directories = update.get("directories") or [update["directory"]]
                if not {f"/{d}" for d in tool.npm_dirs} & set(directories):
                    continue
                ignored = {i["dependency-name"]: i for i in update.get("ignore", [])}
                for package in tool.npm_packages:
                    with self.subTest(tool=tool.name, package=package):
                        self.assertEqual({"dependency-name": package}, ignored.get(package))

    def test_dependabot_bumps_vitest_with_its_plugins(self) -> None:
        """vitest and @vitest/* move in one pull request in every npm directory using both.

        @vitest/coverage-v8 peers on the exact vitest version, so separate
        bumps each fail ``npm ci`` (#1033 and #1034 did, then #1687 and #1694
        with a vitest-only group ahead of the Workers' minor/patch group).
        """
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        checked = 0
        for update in (u for u in config["updates"] if u["package-ecosystem"] == "npm"):
            for directory in update.get("directories") or [update["directory"]]:
                manifest = ROOT / directory.lstrip("/") / "package.json"
                if not manifest.is_file():
                    continue
                package = json.loads(manifest.read_text(encoding="utf-8"))
                names = {**package.get("dependencies", {}), **package.get("devDependencies", {})}
                if "vitest" not in names or not any(n.startswith("@vitest/") for n in names):
                    continue
                checked += 1
                with self.subTest(directory=directory):
                    grouped = any(
                        "update-types" not in group
                        and ({"vitest", "@vitest/*"} <= set(group.get("patterns", [])) or "*" in group.get("patterns", []))
                        for group in update.get("groups", {}).values()
                    )
                    self.assertTrue(grouped, f"{directory}: vitest and @vitest/* are not in one group for every update type")
        self.assertGreater(checked, 0, "no npm directory uses vitest with a @vitest/ plugin")

    def test_dependabot_groups_every_update(self) -> None:
        """No Dependabot update gets a pull request of its own.

        Each pull request costs a full merge-queue run, so every entry has
        groups that together take every update type, digest-only updates
        included.
        """
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        for update in config["updates"]:
            name = f"{update['package-ecosystem']} {update.get('directories') or update.get('directory')}"
            with self.subTest(update=name):
                self.assertIn("schedule", update)
                groups = update.get("groups", {}).values()
                catch_all = any("*" in g.get("patterns", ["*"]) and "update-types" not in g for g in groups)
                types = {t for g in groups if "*" in g.get("patterns", ["*"]) for t in g.get("update-types", [])}
                self.assertTrue(
                    catch_all or {"major", "minor", "patch"} <= types,
                    f"{name}: some updates would get a pull request each",
                )

    def test_dependabot_uses_no_multi_ecosystem_group(self) -> None:
        """Every Dependabot pull request answers ``@dependabot rebase``.

        Dependabot ignored ``@dependabot rebase`` on the multi-ecosystem
        ``tooling`` pull request (#1844), so after a merge-queue drop for a
        conflict it was never rebased or re-queued. Each ecosystem gets a
        group of its own instead.
        """
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        self.assertNotIn("multi-ecosystem-groups", config)
        for update in config["updates"]:
            with self.subTest(update=update["package-ecosystem"]):
                self.assertNotIn("multi-ecosystem-group", update)

    def test_dependabot_github_actions_group_takes_digest_updates(self) -> None:
        """Action pins are grouped without ``update-types``.

        A re-tagged release changes only the pinned commit, which is not a
        minor or patch update, so a minor/patch group left #1696 and #1697 as
        two pull requests for one repository's actions.
        """
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        actions = next(u for u in config["updates"] if u["package-ecosystem"] == "github-actions")
        self.assertTrue(any("update-types" not in g for g in actions.get("groups", {}).values()))

    def test_dependabot_covers_every_lockfile(self) -> None:
        """Every tracked lockfile outside ``examples/`` is in a Dependabot entry.

        That includes ``fuzz/Cargo.lock``: fuzz/ is its own workspace, and a
        major of a crate both use (rusqlite, capnp, cc) that moved only in
        the root lockfile broke the fuzz build. A package whose only
        dependencies are local ``file:`` paths has nothing to update.
        """
        config = yaml.safe_load(DEPENDABOT.read_text(encoding="utf-8"))
        ecosystems = {"Cargo.lock": "cargo", "package-lock.json": "npm", "uv.lock": "uv"}
        covered = {
            (u["package-ecosystem"], d)
            for u in config["updates"]
            for d in (u.get("directories") or [u["directory"]])
        }
        tracked = subprocess.run(
            ["git", "ls-files", "--", *(f"*{name}" for name in ecosystems)],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.split()
        checked = 0
        for lockfile in (Path(t) for t in tracked):
            if lockfile.parts[0] == "examples" or lockfile.name not in ecosystems:
                continue
            manifest = ROOT / lockfile.parent / "package.json"
            if lockfile.name == "package-lock.json":
                package = json.loads(manifest.read_text(encoding="utf-8"))
                specs = {**package.get("dependencies", {}), **package.get("devDependencies", {})}
                if all(spec.startswith("file:") for spec in specs.values()):
                    continue
            checked += 1
            directory = "/" if lockfile.parent == Path(".") else f"/{lockfile.parent.as_posix()}"
            with self.subTest(lockfile=str(lockfile)):
                self.assertIn((ecosystems[lockfile.name], directory), covered)
        self.assertGreater(checked, 0, "no lockfile found")

    def test_session_setup_finds_node_and_uv_images(self) -> None:
        """session-setup.sh copies Node.js and uv out of these two FROM lines."""
        names = {_split_ref(ref)[0] for ref in _base_images(DEVCONTAINER_DOCKERFILE)}
        self.assertIn("node", names)
        self.assertIn("ghcr.io/astral-sh/uv", names)

    def test_dockerfile_installs_through_provision_script(self) -> None:
        """The Dev Container Dockerfile delegates every package install."""
        dockerfile = DEVCONTAINER_DOCKERFILE.read_text(encoding="utf-8")
        self.assertIn("scripts/dev-env/provision.sh", dockerfile)
        for tool in ("apt-get install", "cargo install", "pip install", "rustup component add"):
            self.assertNotIn(tool, dockerfile, f"{tool} belongs in scripts/dev-env/provision.sh")


class BaseImageTests(unittest.TestCase):
    """Base images are tag-and-digest pinned, aligned, and tracked."""

    def test_every_from_is_tag_and_digest_pinned(self) -> None:
        """Dependabot needs the tag to track and the digest to pin."""
        for dockerfile in _tracked_dockerfiles():
            for ref in _base_images(dockerfile):
                with self.subTest(dockerfile=str(dockerfile.relative_to(ROOT)), ref=ref):
                    self.assertRegex(ref, PINNED_REF)

    def test_shared_images_use_one_tag_and_digest(self) -> None:
        """An image used in several Dockerfiles is pinned identically."""
        seen: dict[str, tuple[str, str]] = {}
        for dockerfile in _tracked_dockerfiles():
            rel = str(dockerfile.relative_to(ROOT))
            for ref in _base_images(dockerfile):
                name, tag, digest = _split_ref(ref)
                if name not in seen:
                    seen[name] = (f"{tag}@{digest}", rel)
                    continue
                with self.subTest(image=name):
                    self.assertEqual(
                        f"{tag}@{digest}",
                        seen[name][0],
                        f"{name} pinned differently in {rel} and {seen[name][1]}",
                    )

    def test_one_debian_release(self) -> None:
        """Every Debian-based image tag names the same release."""
        releases: dict[str, str] = {}
        for dockerfile in _tracked_dockerfiles():
            for ref in _base_images(dockerfile):
                _, tag, _ = _split_ref(ref)
                for codename in DEBIAN_CODENAMES:
                    if codename in tag:
                        releases[f"{dockerfile.relative_to(ROOT)}: {ref.split('@', 1)[0]}"] = codename
        self.assertTrue(releases, "no Debian-based base image found")
        self.assertEqual(len(set(releases.values())), 1, releases)

    def test_dependabot_covers_every_dockerfile_directory(self) -> None:
        """Every directory with a pinnable Dockerfile is in the docker ecosystem."""
        config = DEPENDABOT.read_text(encoding="utf-8")
        block = config.split("package-ecosystem: docker", 1)
        self.assertEqual(len(block), 2, "no docker ecosystem in dependabot.yml")
        listed = set(re.findall(r'^\s+-\s+"(/[^"]*)"\s*$', block[1].split("package-ecosystem:", 1)[0], re.MULTILINE))
        for dockerfile in _tracked_dockerfiles():
            if not _base_images(dockerfile):
                continue
            directory = "/" + str(dockerfile.parent.relative_to(ROOT))
            with self.subTest(directory=directory):
                self.assertIn(directory, listed)


class DevcontainerConfigTests(unittest.TestCase):
    """The Linux desktop configuration only adds to the default one."""

    def test_desktop_config_shares_default_keys(self) -> None:
        """Shared keys stay identical and default env vars carry over."""
        default = json.loads(DEVCONTAINER_DEFAULT.read_text(encoding="utf-8"))
        desktop = json.loads(DEVCONTAINER_DESKTOP.read_text(encoding="utf-8"))
        for key in SHARED_DEVCONTAINER_KEYS:
            with self.subTest(key=key):
                self.assertEqual(default.get(key), desktop.get(key))
        for section in ("containerEnv", "remoteEnv"):
            for name, value in default.get(section, {}).items():
                with self.subTest(section=section, name=name):
                    self.assertEqual(desktop.get(section, {}).get(name), value)


class ImagePublishWorkflowTests(unittest.TestCase):
    """Registry write and signing rights stay in the jobs that need them."""

    @classmethod
    def setUpClass(cls) -> None:
        """Load the publish workflow once (PyYAML from scripts/tests/requirements.txt)."""
        import yaml

        cls.workflow = yaml.safe_load(PUBLISH_WORKFLOW.read_text(encoding="utf-8"))
        cls.jobs = cls.workflow["jobs"]

    def test_permissions_are_per_job(self) -> None:
        """Only push jobs write packages; only the attest job mints OIDC tokens."""
        self.assertEqual(self.workflow["permissions"], {"contents": "read"})
        for name, job in self.jobs.items():
            perms = job.get("permissions", {})
            with self.subTest(job=name):
                self.assertEqual(perms.get("contents"), "read")
                if name in ("build", "publish", "attest"):
                    self.assertEqual(perms.get("packages"), "write")
                else:
                    self.assertNotEqual(perms.get("packages"), "write")
                if name == "attest":
                    self.assertEqual(perms.get("id-token"), "write")
                    self.assertEqual(perms.get("attestations"), "write")
                else:
                    self.assertNotIn("id-token", perms)
                    # `plan` verifies the provenance of published images.
                    self.assertEqual(perms.get("attestations"), "read" if name == "plan" else None)

    def test_desktop_packages_cannot_write(self) -> None:
        """Building the installers, nightly or for a release, writes to nothing."""
        import yaml

        call = self.jobs["desktop"]
        self.assertEqual(call["uses"], "./.github/workflows/desktop-packages.yml")
        self.assertEqual(call["needs"], "plan")
        self.assertEqual(call["with"], {"runners": "${{ needs.plan.outputs.desktop }}"})
        self.assertIn("needs.plan.outputs.desktop != '[]'", call["if"])
        self.assertEqual(call["permissions"], {"contents": "read"})
        called = yaml.safe_load((PUBLISH_WORKFLOW.parent / "desktop-packages.yml").read_text(encoding="utf-8"))
        self.assertEqual(called["permissions"], {"contents": "read"})
        self.assertEqual({name: job["permissions"] for name, job in called["jobs"].items()},
                         {"package": {"contents": "read"}})

    def test_a_release_is_checked_before_it_is_tagged(self) -> None:
        """The images get a release's tags only after its files were verified."""
        steps = self.jobs["plan"]["steps"]
        check = next(i for i, s in enumerate(steps) if "verify-release.sh" in s.get("run", ""))
        plan = next(i for i, s in enumerate(steps) if s.get("id") == "plan")
        self.assertLess(check, plan)
        self.assertEqual(steps[check]["if"], "github.event_name == 'release'")
        self.assertNotIn("${{", steps[check]["run"])
        self.assertNotIn("continue-on-error", steps[check])
        self.assertEqual(steps[check]["env"]["IMAGES"], steps[plan]["env"]["RELEASE_IMAGES"])

    def test_unavailable_installer_metadata_preserves_the_image_plan(self) -> None:
        """A failed lookup selects every installer and the image build still has outputs."""
        step = next(step for step in self.jobs["plan"]["steps"] if step.get("id") == "plan")
        # A successful login and missing image tags exercise the normal scheduled plan.
        # The login stub reads the token it is piped, as `docker login
        # --password-stdin` does: one that returned unread could close the
        # pipe before `printf` wrote, and `pipefail` would fail the step with
        # SIGPIPE (141) on an unlucky schedule.
        stub = 'docker() { [[ "$1" == login ]] || return 1; cat >/dev/null; }\n'
        subset = ["macos-latest"]
        for status, expected in [(0, subset), (1, list(desktop_packages.RUNNERS.values()))]:
            with self.subTest(status=status), tempfile.TemporaryDirectory() as directory:
                output = Path(directory) / "outputs"
                planner = f"python3() {{ echo '{json.dumps(subset)}'; return {status}; }}\n"
                env = dict(os.environ, EVENT="schedule", OWNER="Bookclerk", SHA="a" * 40,
                           REF="refs/heads/main", GH_TOKEN="fixture", ACTOR="fixture",
                           GITHUB_OUTPUT=str(output))
                result = subprocess.run(["bash", "-c", stub + planner + step["run"]], env=env, cwd=ROOT,
                                        text=True, capture_output=True, check=True)
                values = dict(line.split("=", 1) for line in output.read_text().splitlines())
                self.assertEqual(json.loads(values["desktop"]), expected)
                self.assertEqual(values["push"], "true")
                self.assertIn("bookclerk", values["build"])
                self.assertEqual("::warning::" in result.stdout, status != 0)

    def test_release_tag_goes_through_the_parser(self) -> None:
        """The release tag reaches the registry only through the fuzzed parser."""
        plan = next(step for step in self.jobs["plan"]["steps"] if step.get("id") == "plan")
        self.assertIn("python3 scripts/image_release_tags.py", plan["run"])
        self.assertNotIn("BASH_REMATCH", plan["run"])
        self.assertFalse(self.jobs["plan"]["steps"][0]["with"]["persist-credentials"])
        self.assertIn("scripts/image_release_tags.py", self.workflow[True]["pull_request"]["paths"])

    def test_pull_requests_never_push(self) -> None:
        """A pull request run builds and checks but cannot publish."""
        plan = next(step for step in self.jobs["plan"]["steps"] if step.get("id") == "plan")["run"]
        self.assertIn("pull_request) push=false", plan)
        # A run by hand from another branch must not publish unreviewed code.
        self.assertIn('if [[ "$EVENT" != release && "$REF" != refs/heads/main ]]; then\n  push=false', plan)
        gate = "needs.plan.outputs.push == 'true'"
        self.assertIn(gate, self.jobs["publish"]["if"])
        self.assertIn(gate, self.jobs["attest"]["if"])
        self.assertIn(gate, self.jobs["build"]["if"])
        dry_run = self.jobs["dry-run"]
        self.assertIn("needs.plan.outputs.push == 'false'", dry_run["if"])
        self.assertEqual(dry_run["permissions"], {"contents": "read"})
        for name in ("dry-run", "build"):
            with self.subTest(job=name):
                pushes = [s for s in self.jobs[name]["steps"] if "docker push" in s.get("run", "")]
                self.assertEqual(len(pushes), 1 if name == "build" else 0)

    def test_dry_run_builds_what_publishes(self) -> None:
        """The pull request dry run covers every image and architecture the build job pushes."""
        for name in ("dry-run", "build"):
            with self.subTest(job=name):
                uses = [s.get("uses") for s in self.jobs[name]["steps"]]
                self.assertIn("./.github/actions/image-build", uses)
        self.assertEqual(
            self.jobs["dry-run"]["strategy"]["matrix"],
            self.jobs["build"]["strategy"]["matrix"],
        )

    def test_only_what_the_run_built_is_attested(self) -> None:
        """Digests travel between the jobs as artifacts; no job signs or joins what a tag points at."""
        attest = self.jobs["attest"]
        self.assertEqual(attest["strategy"]["matrix"]["image"], "${{ fromJSON(needs.plan.outputs.build) }}")
        self.assertEqual(attest["steps"][0]["with"]["name"], "index-digest-${{ matrix.image }}")
        self.assertNotIn("imagetools inspect", json.dumps(attest))
        self.assertNotIn("sha_tag", json.dumps(attest))
        join = next(s for s in self.jobs["publish"]["steps"] if s.get("id") == "join")["run"]
        self.assertIn('sources+=("$repo@$1")', join)
        self.assertIn("--metadata-file", join)

    def test_every_image_has_a_description_of_its_own(self) -> None:
        """Each image has one line within the registry's 512 characters, and every build and index gets it."""
        action = ROOT / ".github" / "actions" / "image-build"
        described = json.loads((action / "descriptions.json").read_text(encoding="utf-8"))
        self.assertEqual(set(described), {entry["image"] for entry in self.jobs["publish"]["strategy"]["matrix"]["include"]})
        self.assertEqual(len(set(described.values())), len(described))
        for image, text in described.items():
            with self.subTest(image=image):
                self.assertTrue(text.isprintable() and 0 < len(text) <= 512)
        self.assertEqual((action / "action.yml").read_text(encoding="utf-8").count("org.opencontainers.image.description=$description"), 2)
        self.assertIn("image-build/descriptions.json", next(s for s in self.jobs["plan"]["steps"] if s.get("id") == "plan")["run"])

    def test_a_description_goes_on_a_new_index_and_never_on_a_retag(self) -> None:
        """Annotating a retagged index would give it another digest than the one that was tested."""
        join = next(s for s in self.jobs["publish"]["steps"] if s.get("id") == "join")["run"]
        old, new = "sha256:" + "b" * 64, "sha256:" + "c" * 64
        stub = (
            'docker() { if [[ "$1" == login ]]; then cat >/dev/null; return; fi; printf "%s\\n" "$@" > "$CALLED"; '
            """printf '{"containerimage.descriptor":{"digest":"%s"}}' "$RESULT" > "$METADATA"; }\n"""
        )
        for case, build, retag, result_digest in (("built", '["bookclerk"]', "{}", new), ("retagged", "[]", json.dumps({"bookclerk": old}), old)):
            with self.subTest(case), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                (root / "amd64.digest").write_text(old)
                env = dict(os.environ, IMAGE="bookclerk", ARCHES="amd64", REGISTRY="ghcr.io/o", TAGS="edge", BUILD=build,
                           RETAG=retag, GH_TOKEN="fixture", ACTOR="fixture", DIGESTS=directory, METADATA=str(root / "metadata"),
                           INDEX_DIGEST=str(root / "index"), DESCRIPTION="One: a, b = c", CALLED=str(root / "called"),
                           RESULT=result_digest, GITHUB_OUTPUT=str(root / "output"), GITHUB_STEP_SUMMARY=str(root / "summary"))
                done = subprocess.run(["bash", "-c", stub + join], env=env, text=True, capture_output=True)
                self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
                called = (root / "called").read_text().splitlines()
                self.assertEqual("index:org.opencontainers.image.description=One: a, b = c" in called, case == "built")
                self.assertEqual("--annotation" in called, case == "built")

    def test_the_attestation_index_is_described_after_it_is_stored(self) -> None:
        """GitHub shows the newest version's description, and the attestation is pushed last."""
        import yaml

        packs = yaml.safe_load((PUBLISH_WORKFLOW.parent / "model-packs.yml").read_text(encoding="utf-8"))["jobs"]
        digest = "sha256:" + "b" * 64
        for name, jobs in (("images", self.jobs), ("packs", packs)):
            steps = jobs["attest"]["steps"]
            self.assertTrue(steps[-2]["uses"].startswith("actions/attest@"))
            self.assertNotIn("${{", steps[-1]["run"])
            for status in (0, 1):
                with self.subTest(name, status=status), tempfile.TemporaryDirectory() as directory:
                    called = Path(directory) / "called"
                    (Path(directory) / "published-tiny.json").write_text(
                        json.dumps({"name": "ghcr.io/o/x", "digest": digest, "description": "One: a, b"}))
                    env = dict(os.environ, REPO="ghcr.io/o/x", DIGEST=digest, DESCRIPTION="One: a, b", MODEL="tiny",
                               CALLED=str(called), STATUS=str(status))
                    stub = 'docker() { printf "%s\\n" "$@" > "$CALLED"; return "$STATUS"; }\n'
                    done = subprocess.run(["bash", "-c", stub + steps[-1]["run"]], env=env, cwd=directory,
                                          text=True, capture_output=True)
                    # The attestation is stored by now: a failure is only a warning.
                    self.assertEqual(done.returncode, 0, done.stderr)
                    self.assertEqual("::warning::" in done.stdout, status == 1)
                    ref = "ghcr.io/o/x:sha256-" + "b" * 64
                    self.assertEqual(called.read_text().splitlines(), [
                        "buildx", "imagetools", "create", "-t", ref,
                        "--annotation", "index:org.opencontainers.image.description=One: a, b", ref])

    def test_an_unverified_published_image_is_built_again(self) -> None:
        """An image under the commit's tag counts only with this workflow's provenance."""
        step = next(step for step in self.jobs["plan"]["steps"] if step.get("id") == "plan")
        digest = "sha256:" + "b" * 64
        stub = (
            'docker() { if [[ "$1" == login ]]; then cat >/dev/null; else '
            f"""echo '{{"digest": "{digest}"}}'; fi; }}\n"""
            'gh() { [[ "$*" == *"--source-digest $SHA"* && "$*" == *images-publish.yml* ]] || return 9; return "$VERIFIED"; }\n'
            'python3() { if [[ "$1" == */demo_image.py ]]; then command python3 "$@"; '
            # Reads the tag it is piped, or `printf` could die of SIGPIPE.
            'elif [[ "$1" == */image_release_tags.py ]]; then cat >/dev/null; echo "[]"; else echo "[]"; fi; }\n'
        )
        for verified in ("0", "1"):
            with self.subTest(verified=verified), tempfile.TemporaryDirectory() as directory:
                output = Path(directory) / "outputs"
                env = dict(os.environ, EVENT="schedule", OWNER="Bookclerk", SHA="a" * 40, REF="refs/heads/main",
                           GH_TOKEN="fixture", ACTOR="fixture",
                           GITHUB_REPOSITORY="Bookclerk/bookclerk", GITHUB_OUTPUT=str(output), VERIFIED=verified)
                result = subprocess.run(["bash", "-c", stub + step["run"]], env=env, cwd=ROOT,
                                        text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                values = dict(line.split("=", 1) for line in output.read_text().splitlines())
                if verified == "1":
                    self.assertIn("bookclerk", json.loads(values["build"]))
                    self.assertEqual(json.loads(values["retag"]), {})
                else:
                    self.assertEqual(json.loads(values["build"]), [])
                    self.assertEqual(json.loads(values["retag"]), {})

    def test_a_release_tags_only_the_images_that_were_tested(self) -> None:
        """The digests come from the release's own list; nothing is looked up by tag or built."""
        step = next(step for step in self.jobs["plan"]["steps"] if step.get("id") == "plan")
        names = ("bookclerk", "bookclerk-dev", "bookclerk-demo")
        tested = {name: "sha256:" + str(n) * 64 for n, name in enumerate(names)}
        stub = (
            'docker() { [[ "$1" == login ]] || exit 9; cat >/dev/null; }\n'
            'gh() { [[ "$*" == *"--source-digest $SHA"* && "$*" == *images-publish.yml* && "$3" != *"$GONE"* ]]; }\n'
        )
        listed = {f"ghcr.io/bookclerk/{name}": digest for name, digest in tested.items()}
        partial = {f"ghcr.io/bookclerk/{name}": tested[name] for name in names[:2]}
        for case, images, gone in (("tested", listed, "nothing"), ("gone", listed, tested["bookclerk-dev"]),
                                   ("unlisted", partial, "nothing"), ("no list", None, "nothing")):
            with self.subTest(case), tempfile.TemporaryDirectory() as directory:
                output, listing = Path(directory) / "outputs", Path(directory) / "images.json"
                if images is not None:
                    listing.write_text(json.dumps(images))
                env = dict(os.environ, EVENT="release", OWNER="Bookclerk", SHA="a" * 40, REF="refs/tags/v1.2.3",
                           RELEASE_TAG="v1.2.3", RELEASE_IMAGES=str(listing), GH_TOKEN="fixture", ACTOR="fixture",
                           GITHUB_REPOSITORY="Bookclerk/bookclerk", GITHUB_OUTPUT=str(output), GONE=gone)
                result = subprocess.run(["bash", "-c", stub + step["run"]], env=env, cwd=ROOT,
                                        text=True, capture_output=True)
                if case != "tested":
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(output.exists())
                    continue
                self.assertEqual(result.returncode, 0, result.stderr)
                values = dict(line.split("=", 1) for line in output.read_text().splitlines())
                self.assertEqual(json.loads(values["build"]), [])
                self.assertEqual(json.loads(values["retag"]), tested)
                self.assertEqual(values["tags"].split(), ["1.2.3", "1.2", "1", "latest"])

    def test_architectures(self) -> None:
        """Production and the Dev Container ship arm64 as well as amd64, each built natively."""
        built = {(e["image"], e["arch"]): e["runner"] for e in self.jobs["build"]["strategy"]["matrix"]["include"]}
        for image in ("bookclerk", "bookclerk-dev"):
            with self.subTest(image=image):
                self.assertEqual(built.get((image, "amd64")), "ubuntu-latest")
                self.assertTrue(built.get((image, "arm64"), "").endswith("-arm"))
        joined = {e["image"]: set(e["arches"].split()) for e in self.jobs["publish"]["strategy"]["matrix"]["include"]}
        for image, arches in joined.items():
            with self.subTest(image=image):
                self.assertEqual(arches, {a for (i, a) in built if i == image})


class DesktopPackagePlanTests(unittest.TestCase):
    """Exercise the workflow planner with retained artifacts from a previous attempt."""

    sha = "a" * 40
    repo = "Bookclerk/bookclerk"

    def setUp(self) -> None:
        """Start with a failed publish that produced a Windows and Linux archive."""
        self.run = {
            "id": 12,
            "event": "schedule",
            "head_sha": self.sha,
            "head_branch": "main",
            "head_repository": {"full_name": self.repo},
            "conclusion": "failure",
        }
        self.artifact = {
            "size_in_bytes": 100,
            "expired": False,
            "digest": "sha256:" + "c" * 64,
            "workflow_run": {"id": self.run["id"]},
        }
        self.platforms = {"Linux", "Windows"}

    def runners(self) -> list[str]:
        """Run the planner's normal entry point with GitHub API responses in memory."""
        def api(endpoint: str, **params: str) -> bytes:
            """Serve the trusted workflow lookup and the named archive lookups."""
            if endpoint.endswith("/workflows/images-publish.yml/runs"):
                self.assertEqual(params, {"branch": "main", "head_sha": self.sha})
                return json.dumps({"workflow_runs": [self.run]}).encode()
            self.assertTrue(endpoint.endswith("/artifacts"))
            name = params["name"]
            present = any(name == f"bookclerk-desktop-{platform}-{self.sha}" for platform in self.platforms)
            return json.dumps({"artifacts": [{**self.artifact, "name": name}] if present else []}).encode()

        result = io.StringIO()
        env = {"GITHUB_REPOSITORY": self.repo, "GITHUB_SHA": self.sha}
        with patch.dict(os.environ, env), patch.object(desktop_packages, "api", api), redirect_stdout(result):
            desktop_packages.main()
        return json.loads(result.getvalue())

    def test_same_sha_retries_only_missing_installer(self) -> None:
        """Completed platforms survive a failed macOS job and its retry."""
        self.assertEqual(self.runners(), ["macos-latest"])
        self.platforms.add("macOS")
        self.assertEqual(self.runners(), [])

    def test_stale_archives_do_not_skip_builds(self) -> None:
        """Expired, empty, and unverified archives each require a new build."""
        for changes in [{"expired": True}, {"size_in_bytes": 0}, {"digest": None}, {"workflow_run": {"id": 99}}]:
            with self.subTest(changes=changes), patch.dict(self.artifact, changes):
                self.assertEqual(self.runners(), list(desktop_packages.RUNNERS.values()))

    def test_only_main_publish_runs_can_supply_archives(self) -> None:
        """Other commits, pull requests, branches, and forks are excluded."""
        for changes in [
            {"head_sha": "b" * 40},
            {"event": "pull_request"},
            {"head_branch": "other"},
            {"head_repository": {"full_name": "fork/bookclerk"}},
        ]:
            with self.subTest(changes=changes), patch.dict(self.run, changes):
                self.assertEqual(self.runners(), list(desktop_packages.RUNNERS.values()))

    def test_metadata_corpus_and_mutations(self) -> None:
        """Replay GitHub's page shapes and mutate the bytes passed to both selectors."""
        name = f"bookclerk-desktop-Linux-{self.sha}"
        corpus = Path(__file__).with_name("desktop_packages_corpus")
        rng = random.Random(20261201)
        self.assertEqual(desktop_packages.trusted_runs((corpus / "runs.json").read_bytes(), self.sha, self.repo), {12})
        self.assertTrue(desktop_packages.has_package((corpus / "artifact.json").read_bytes(), name, {12}))

        def check(raw: bytes) -> None:
            nonfinite: list[str] = []
            try:
                doc = json.loads(raw.decode("utf-8"), parse_constant=nonfinite.append) if len(raw) <= 4_194_304 else None
            except (ValueError, RecursionError):
                doc = None
            if nonfinite:
                doc = None
            run_ids: set[int] = set()
            match doc:
                case {"workflow_runs": list(rows)} if len(rows) <= 100:
                    for run in rows:
                        match run:
                            case {"event": "schedule" | "workflow_dispatch", "head_branch": "main",
                                  "id": ident, "head_sha": sha, "head_repository": {"full_name": repo}}:
                                if type(ident) is int and ident > 0 and sha == self.sha and repo == self.repo:
                                    run_ids.add(ident)
            self.assertEqual(desktop_packages.trusted_runs(raw, self.sha, self.repo), run_ids)

            accepted = False
            match doc:
                case {"artifacts": list(rows)} if len(rows) <= 100:
                    for row in rows:
                        match row:
                            case {"name": archive, "expired": False, "size_in_bytes": size,
                                  "digest": str(digest), "workflow_run": {"id": ident}}:
                                algo, _, value = digest.partition(":")
                                if (archive == name and type(size) is int and size > 0
                                    and type(ident) is int and ident in {1, 12} and algo == "sha256"
                                    and len(value) == 64 and all(ch in "0123456789abcdef" for ch in value)):
                                    accepted = True
            self.assertEqual(desktop_packages.has_package(raw, name, {1, 12}), accepted)

        seeds = sorted(corpus.iterdir())
        self.assertGreaterEqual(len(seeds), 6)
        fragments = [b"", b"null", b"true", b"1", b'""', b'"main"', b"[]", b"{}", b"NaN", b"\xff"]
        for seed in seeds:
            with self.subTest(seed=seed.name):
                raw = seed.read_bytes()
                check(raw)
                for _ in range(500):
                    start = rng.randrange(len(raw) + 1)
                    stop = min(len(raw), start + rng.randrange(12))
                    check(raw[:start] + rng.choice(fragments) + raw[stop:])
        for field, item in [("workflow_runs", self.run), ("artifacts", {**self.artifact, "name": name})]:
            check(json.dumps({field: [item] * 101}).encode())
            check(json.dumps({field: [item]}).encode().ljust(4_194_305))


if __name__ == "__main__":
    unittest.main()
