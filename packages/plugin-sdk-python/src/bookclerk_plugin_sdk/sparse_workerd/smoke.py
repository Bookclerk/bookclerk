"""Out-of-tree workerd plugin smoke: ensure → materialize → describe + health.

Spawns the pinned Cloudflare ``workerd`` with a materialized Cap'n Proto config
and POSTs ``describe`` (plus a ``POST /invoke`` ``health`` call for storefront,
remoteLibrary, metadata, covers, metadataFiles, notifier and ai guests) to the HTTP bridge. Does not require the Rust
``bookclerk-workerd`` binary.
"""

from __future__ import annotations

import json
import os
import secrets
import socket
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from .._toml_exact import read_manifest_text
from ..path_guard import cli_user_path, resolve_under
from ..tools import validate_manifest
from .config import materialize_config
from .ensure import (
    default_cache_dir,
    ensure_workerd,
    validate_spawn_executable,
)

# Default Cap'n Proto config name written by materialize_config.
_WORKERD_SMOKE_CONFIG = "workerd-config.capnp"


def _free_loopback_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _wait_for_health(base: str, token: str, timeout_s: float = 15.0) -> None:
    url = f"{base}/health"
    deadline = time.monotonic() + timeout_s
    while True:
        try:
            req = urllib.request.Request(
                url,
                headers={"Authorization": f"Bearer {token}"},
                method="GET",
            )
            with urllib.request.urlopen(req, timeout=1.0) as resp:  # noqa: S310 — loopback
                if 200 <= resp.status < 300:
                    return
        except (urllib.error.URLError, TimeoutError, OSError):
            pass
        if time.monotonic() > deadline:
            raise TimeoutError(f"timeout waiting for {url}")
        time.sleep(0.05)


# Entrypoints with a ``health`` method, in probe order, and their interfaces.
_HEALTH_INTERFACES: tuple[tuple[str, str], ...] = (
    ("storefront", "ContentSource"),
    ("remoteLibrary", "RemoteLibrary"),
    ("metadata", "MetadataProvider"),
    ("mediaDownload", "MediaDownloader"),
    ("metadataFiles", "MetadataFiles"),
    ("notifier", "Notifier"),
    ("ai", "AiModels"),
    ("observabilityDestination", "ObservabilityDestination"),
)


def _health_ifaces(entrypoints: list[Any]) -> list[str]:
    """Interfaces to probe for ``health``, from a manifest's entrypoints.

    Args:
        entrypoints: The manifest's ``entrypoints`` list.

    Returns:
        Every interface in ``_HEALTH_INTERFACES`` order whose entrypoint the
        plugin exports; empty when none has a health probe (the default
        entrypoint's event / job triggers have none).
    """
    names = {str(e) for e in entrypoints}
    return [iface for entrypoint, iface in _HEALTH_INTERFACES if entrypoint in names]


def _require_healthy(iface: str, health: Any) -> Any:
    """Return a ``HealthOk`` reply, or raise when it reports not ready.

    Args:
        iface: Interface the reply came from, for the error message.
        health: The decoded ``HealthOk`` dict.

    Returns:
        ``health`` unchanged when its ``ok`` is true.

    Raises:
        RuntimeError: When ``ok`` is false, with the guest's detail.
    """
    if not (health or {}).get("ok"):
        detail = (health or {}).get("detail") or "no detail"
        raise RuntimeError(f"{iface}.health reported not ready: {detail}")
    return health


def _health_codecs(iface: str) -> tuple[Any, Any]:
    """Params and results codecs of ``iface``'s ``health`` method.

    Args:
        iface: ``ContentSource``, ``RemoteLibrary``, ``MetadataProvider``,
            ``MediaDownloader``, ``MetadataFiles``, ``Notifier``, ``AiModels`` or
            ``ObservabilityDestination``.

    Returns:
        The ``(params, results)`` struct codecs.

    Raises:
        ValueError: When ``iface`` has no health probe.
    """
    from .. import _wire

    codecs = {
        "ContentSource": (
            _wire._content_source_health_params_codec,
            _wire._content_source_health_results_codec,
        ),
        "RemoteLibrary": (
            _wire._remote_library_health_params_codec,
            _wire._remote_library_health_results_codec,
        ),
        "MetadataProvider": (
            _wire._metadata_provider_health_params_codec,
            _wire._metadata_provider_health_results_codec,
        ),
        "MediaDownloader": (
            _wire._media_downloader_health_params_codec,
            _wire._media_downloader_health_results_codec,
        ),
        "MetadataFiles": (
            _wire._metadata_files_health_params_codec,
            _wire._metadata_files_health_results_codec,
        ),
        "Notifier": (
            _wire._notifier_health_params_codec,
            _wire._notifier_health_results_codec,
        ),
        "AiModels": (
            _wire._ai_models_health_params_codec,
            _wire._ai_models_health_results_codec,
        ),
        "ObservabilityDestination": (
            _wire._observability_destination_health_params_codec,
            _wire._observability_destination_health_results_codec,
        ),
    }
    if iface not in codecs:
        raise ValueError(f"{iface} has no health probe")
    return codecs[iface]


def _invoke_health(base: str, iface: str, token: str) -> Any:
    """``POST /invoke`` health probe for an entrypoint interface.

    Args:
        base: Bridge base URL.
        iface: Cap'n interface name (``ContentSource``, ``RemoteLibrary``,
            ``MetadataProvider``, ``MediaDownloader``, ``MetadataFiles``,
            ``Notifier``, ``AiModels`` or ``ObservabilityDestination``).
        token: Bridge bearer token.

    Returns:
        The ``HealthOk`` dict from the reply union.

    Raises:
        RuntimeError: On a non-200 transport answer or an ``err`` reply.
    """
    from .. import _wire

    params, results = _health_codecs(iface)
    req = urllib.request.Request(
        f"{base}/invoke",
        data=_wire._encode_message(params, {}, _wire.NO_CAPS),
        headers={
            "content-type": "application/x-capnp",
            "Authorization": f"Bearer {token}",
            "x-bookclerk-interface": iface,
            "x-bookclerk-method": "health",
            "x-bookclerk-context": json.dumps({"invocation": {"id": "smoke"}}),
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=30.0) as resp:  # noqa: S310 — loopback
            body = resp.read()
    except urllib.error.HTTPError as err:
        text = err.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"bridge HTTP {err.code}: {text}") from err
    reply = _wire._decode_message(results, body)["result"]
    if reply.get("kind") == "err":
        failure = reply.get("value") or {}
        raise RuntimeError(
            f"{iface}.health failed: {failure.get('code', 'internal')}: "
            f"{failure.get('message', 'plugin error')}"
        )
    return reply.get("value")


def _post_json(url: str, body: dict[str, Any], token: str) -> Any:
    data = json.dumps(body).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        headers={
            "content-type": "application/json",
            "Authorization": f"Bearer {token}",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=30.0) as resp:  # noqa: S310 — loopback
            text = resp.read().decode("utf-8")
            status = resp.status
    except urllib.error.HTTPError as err:
        text = err.read().decode("utf-8", errors="replace")
        status = err.code
        if status != 400:
            raise RuntimeError(f"bridge HTTP {status}: {text}") from err
    value = json.loads(text)
    if isinstance(value, dict) and value.get("error"):
        err = value["error"]
        raise RuntimeError(
            f"POST {url} failed: {err.get('code', 'internal')}: "
            f"{err.get('message', 'bridge error')}"
        )
    return value


def run_smoke(plugin_dir: Path) -> str:
    """Smoke a workerd plugin without the Rust ``bookclerk-workerd`` binary.

    Args:
        plugin_dir: Path to a ``runtime = "workerd"`` plugin root.

    Returns:
        Multi-line status including plugin id and JSON describe/health detail.

    Raises:
        FileNotFoundError: If ``plugin.toml`` is missing.
        ValueError: If the manifest is invalid or not a workerd plugin.
        TimeoutError: If the bridge health endpoint never becomes ready.
        RuntimeError: If the describe/health bridge call fails.

    Examples:
        >>> # print(run_smoke(Path("./my-workerd-plugin")))
    """
    root = cli_user_path(plugin_dir)
    toml_path = resolve_under(root, "plugin.toml")
    if not toml_path.is_file():
        raise FileNotFoundError(f"missing plugin.toml in {root}")
    manifest, _ = read_manifest_text(toml_path.read_text(encoding="utf-8"))
    validate_manifest(manifest)
    runtime = manifest.get("runtime") or "native"
    if runtime != "workerd":
        raise ValueError(f'smoke requires runtime = "workerd" (got {runtime!r})')

    workerd_bin = ensure_workerd(default_cache_dir())
    port = _free_loopback_port()
    bridge_token = secrets.token_hex(32)
    generated = materialize_config(
        root,
        manifest,
        listen_port=port,
        bridge_token=bridge_token,
    )
    config_path = generated.config_path
    listen_addr = generated.listen_addr
    base = f"http://{listen_addr}"

    env = {**os.environ, "BOOKCLERK_PLUGIN_ROOT": str(root)}
    validated_bin = validate_spawn_executable(workerd_bin)
    if validated_bin.name not in ("workerd", "workerd.exe"):
        raise ValueError(f"expected workerd binary, got {validated_bin.name}")
    validated_cfg = validate_spawn_executable(config_path, generated.state_dir)
    if validated_cfg.name != _WORKERD_SMOKE_CONFIG:
        raise ValueError(f"expected {_WORKERD_SMOKE_CONFIG}, got {validated_cfg.name}")
    import_path = validate_spawn_executable(generated.import_path)
    env["PATH"] = f"{validated_bin.parent}{os.pathsep}{env.get('PATH', '')}"
    # Literal argv: workerd serve + config under session cwd; import-path = RO plugin root.
    proc = subprocess.Popen(
        [
            "workerd",
            "serve",
            _WORKERD_SMOKE_CONFIG,
            f"--import-path={import_path}",
        ],
        cwd=str(generated.state_dir),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        text=True,
        shell=False,
    )
    try:
        _wait_for_health(base, bridge_token)
        describe = _post_json(f"{base}/describe", {}, bridge_token)
        # `health` is a method of the storefront, remoteLibrary, metadata,
        # covers, metadataFiles, notifier and ai entrypoints; the default entrypoint (event/job triggers) has no
        # health probe.
        health = {
            iface: _require_healthy(iface, _invoke_health(base, iface, bridge_token))
            for iface in _health_ifaces(manifest.get("entrypoints") or [])
        }
        detail = {
            "plugin": manifest["id"],
            "listen": listen_addr,
            "describe": describe,
            "health": health,
        }
        return f"smoke ok {manifest['id']}\n{json.dumps(detail, indent=2)}"
    except Exception:
        try:
            out, err = proc.communicate(timeout=0.2)
            if out:
                print(out, flush=True)
            if err:
                print(err, flush=True)
        except Exception:  # noqa: BLE001
            pass
        raise
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=3)
