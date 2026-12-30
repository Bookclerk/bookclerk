import json
import re
import shutil
from datetime import date, timedelta
from pathlib import Path
from typing import Any

import pytest

from bookclerk_plugin_sdk.tools import (
    check_plugin,
    env_properties_for,
    fmt_plugin_toml,
    format_manifest,
    generate_types,
    host_env_variable,
    license_files,
    package_plugin,
    sync_embed,
    validate_plugin_id,
)

# The repository root: the nearest folder above holding the ABI crate. A
# fixed depth would break when mutation testing runs these tests from a copy
# under `mutants/` (docs/contributing/ci.md#python-sdk).
ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
FIXTURES = ROOT / "crates" / "bookclerk-plugin-abi" / "fixtures" / "tools"
ECHO_PY = ROOT / "examples" / "plugins-echo-workerd-python"


def test_check_valid_workerd():
    msg = check_plugin(FIXTURES / "valid-workerd")
    assert "echo_workerd_tools" in msg


def test_check_invalid_outbound():
    with pytest.raises(ValueError, match="domains"):
        check_plugin(FIXTURES / "invalid-outbound-no-domains")


def test_check_valid_logo_url():
    msg = check_plugin(FIXTURES / "valid-logo-url")
    assert "logo_url" in msg


def test_check_valid_logo_path():
    msg = check_plugin(FIXTURES / "valid-logo-path")
    assert "logo_path" in msg


def test_check_rejects_logo_javascript():
    with pytest.raises(ValueError, match="logo"):
        check_plugin(FIXTURES / "invalid-logo-javascript")


def test_check_rejects_logo_vbscript():
    with pytest.raises(ValueError, match="logo"):
        check_plugin(FIXTURES / "invalid-logo-vbscript")


def test_check_rejects_logo_parent():
    with pytest.raises(ValueError, match="logo"):
        check_plugin(FIXTURES / "invalid-logo-parent")


def test_check_warns_when_every_event_is_required(tmp_path: Path, capsys):
    root = tmp_path / "plugin"
    shutil.copytree(FIXTURES / "valid-native", root)
    manifest = root / "plugin.toml"
    needed = 'required = true\nreason = "Files books."\n'
    rows = f'\n[[events.consumers]]\ntype = "book_acquired"\n{needed}'
    base = manifest.read_text(encoding="utf-8")
    manifest.write_text(base + rows, encoding="utf-8")
    check_plugin(root)
    assert "[events]" not in capsys.readouterr().err
    rows += f'\n[[events.producers]]\ntype = "demo_synced"\n{needed}'
    manifest.write_text(base + rows, encoding="utf-8")
    check_plugin(root)
    assert "cannot run without any of its [events] and [bindings] rows" in capsys.readouterr().err


def test_check_warns_when_compatibility_date_is_newer_than_pin(tmp_path: Path, capsys):
    from bookclerk_plugin_sdk.tools import WORKERD_PIN_COMPAT_DATE

    # Copy the fixture and set its date to the day after the pin, so the
    # fallback boundary tracks every pin bump.
    newer = (date.fromisoformat(WORKERD_PIN_COMPAT_DATE) + timedelta(days=1)).isoformat()
    plugin = tmp_path / "valid-compat-date-future"
    shutil.copytree(FIXTURES / "valid-compat-date-future", plugin)
    manifest_path = plugin / "plugin.toml"
    lines = manifest_path.read_text(encoding="utf-8").splitlines(keepends=True)
    rewritten = "".join(
        f'compatibility_date = "{newer}"\n' if line.startswith("compatibility_date = ") else line
        for line in lines
    )
    assert newer in rewritten
    manifest_path.write_text(rewritten, encoding="utf-8")
    result = check_plugin(plugin)
    assert result.startswith("ok ")
    assert "Falling back" in capsys.readouterr().err


def test_check_rejects_non_calendar_compatibility_date():
    with pytest.raises(ValueError, match="YYYY-MM-DD"):
        check_plugin(FIXTURES / "invalid-compat-date-shape")


def test_check_rejects_unknown_compatibility_flag():
    with pytest.raises(ValueError, match="not allowed"):
        check_plugin(FIXTURES / "invalid-compat-flag")


def test_check_rejects_experimental_flag():
    with pytest.raises(ValueError, match="host-only"):
        check_plugin(FIXTURES / "invalid-compat-experimental")


def test_check_rejects_python_without_flag_pair():
    with pytest.raises(ValueError, match="must include"):
        check_plugin(FIXTURES / "invalid-python-flags-missing")


def test_check_rejects_python_flags_without_module():
    with pytest.raises(ValueError, match="Python module"):
        check_plugin(FIXTURES / "invalid-flags-without-python")


def test_check_rejects_module_type_mismatch():
    with pytest.raises(ValueError, match="does not match"):
        check_plugin(FIXTURES / "invalid-module-type")


def test_check_accepts_explicit_path_over_py_name():
    msg = check_plugin(FIXTURES / "valid-module-path-wins")
    assert "path_wins_over_py_name" in msg


def test_check_lints_js_main_when_a_python_helper_is_declared():
    msg = check_plugin(FIXTURES / "valid-js-with-python-helper")
    assert "js_main_python_helper" in msg


def test_check_rejects_module_path_when_name_matches_a_different_file():
    with pytest.raises(ValueError, match="not in the workerd load set"):
        check_plugin(FIXTURES / "invalid-module-path")
    with pytest.raises(ValueError, match=r"missing\.js"):
        check_plugin(FIXTURES / "invalid-module-path")


def test_check_accepts_module_name_when_path_is_omitted():
    msg = check_plugin(FIXTURES / "valid-module-name-only")
    assert "echo_workerd_name_only" in msg


def test_check_accepts_producer_that_shares_oauth_name():
    msg = check_plugin(FIXTURES / "valid-producer-shares-oauth-name")
    assert "producer_shares_oauth" in msg


@pytest.mark.parametrize(
    "name",
    [
        "invalid-kv-secret",
        "invalid-kv-work-fs",
        "invalid-kv-oauth-name",
        "invalid-producer-database",
    ],
)
def test_check_rejects_custom_binding_collisions(name: str):
    with pytest.raises(ValueError, match="collides"):
        check_plugin(FIXTURES / name)


def test_check_rejects_work_fs_in_a_workerd_plugin() -> None:
    with pytest.raises(ValueError, match=r"\[work_fs\] is not available"):
        check_plugin(FIXTURES / "invalid-workerd-work-fs")


def test_check_rejects_kv_oauth_binding():
    with pytest.raises(ValueError, match="collides"):
        check_plugin(FIXTURES / "invalid-kv-oauth")


def test_binding_errors_identify_the_row_not_the_name():
    from bookclerk_plugin_sdk.tools import validate_manifest

    base = {
        "api_version": 3,
        "id": "echo",
        "runtime": "native",
        "command": "./echo",
        "entrypoints": ["cli"],
        "capabilities": {"network": {"mode": "deny"}},
    }
    duplicate = {
        **base,
        "kv_namespaces": [{"binding": "CACHE"}, {"binding": "CACHE"}],
    }
    with pytest.raises(
        ValueError, match=r"\[kv_namespaces\]\[1\] binding collides"
    ) as duplicate_err:
        validate_manifest(duplicate)
    assert "CACHE" not in str(duplicate_err.value)

    reserved = {
        **base,
        "kv_namespaces": [{"binding": "CACHE"}, {"binding": "OAUTH"}],
    }
    with pytest.raises(
        ValueError, match=r"\[kv_namespaces\]\[1\] binding collides"
    ) as reserved_err:
        validate_manifest(reserved)
    assert "OAUTH" not in str(reserved_err.value)

    pattern = {
        **base,
        "events": {
            "producers": [
                {"type": "book_ready", "binding": "EVENTS"},
                {"type": "scan_done", "binding": "not-valid"},
            ]
        },
    }
    with pytest.raises(
        ValueError, match=r"\[events\.producers\]\[1\] binding must be"
    ) as pattern_err:
        validate_manifest(pattern)
    assert "not-valid" not in str(pattern_err.value)


def test_check_rejects_undeclared_python_file():
    with pytest.raises(ValueError, match="undeclared Python file"):
        check_plugin(FIXTURES / "invalid-undeclared-python")


def test_materialize_rejects_module_path_when_name_matches_a_different_file():
    import tomllib

    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config

    manifest = tomllib.loads(
        (FIXTURES / "invalid-module-path" / "plugin.toml").read_text(encoding="utf-8")
    )
    with pytest.raises(ValueError, match=r"missing\.js"):
        materialize_config(
            FIXTURES / "invalid-module-path",
            manifest,
            listen_port=0,
            bridge_token="token",
        )


def test_materialize_rejects_disk_only_python_even_with_both_flags():
    import tomllib

    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config
    from bookclerk_plugin_sdk.tools import module_load_key

    assert module_load_key("modules", "./modules/index.js") == "index.js"
    assert module_load_key("./modules", "modules/index.js") == "index.js"
    assert module_load_key("modules", "modules/pkg/./echo.wasm") == "pkg/echo.wasm"
    manifest = tomllib.loads(
        (FIXTURES / "invalid-undeclared-python" / "plugin.toml").read_text(encoding="utf-8")
    )
    with pytest.raises(ValueError, match="undeclared Python file"):
        materialize_config(
            FIXTURES / "invalid-undeclared-python",
            manifest,
            listen_port=0,
            bridge_token="token",
        )
    flagged = tomllib.loads(
        (FIXTURES / "invalid-undeclared-python" / "plugin.toml").read_text(encoding="utf-8")
    )
    flagged["workerd"]["compatibility_flags"] = [
        "python_workers",
        "disable_python_external_sdk",
    ]
    with pytest.raises(ValueError, match="Python module"):
        materialize_config(
            FIXTURES / "invalid-undeclared-python",
            flagged,
            listen_port=0,
            bridge_token="token",
        )


def test_check_rejects_typescript_main():
    with pytest.raises(ValueError, match="not implemented yet"):
        check_plugin(FIXTURES / "invalid-module-ts")


def test_check_accepts_kv_and_queues_declarations():
    assert "valid_kv" in check_plugin(FIXTURES / "valid-kv")
    assert "valid_queues" in check_plugin(FIXTURES / "valid-queues")


def test_check_rejects_plugin_producing_host_event():
    with pytest.raises(ValueError, match="emitted by the host"):
        check_plugin(FIXTURES / "invalid-producer-host-event")


def test_check_rejects_bad_kv_namespace():
    with pytest.raises(ValueError, match="namespace"):
        check_plugin(FIXTURES / "invalid-kv-namespace")


def test_materialize_accepts_kv_fixture():
    import tomllib

    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config

    manifest = tomllib.loads((FIXTURES / "valid-kv" / "plugin.toml").read_text(encoding="utf-8"))
    materialize_config(
        FIXTURES / "valid-kv",
        manifest,
        listen_port=0,
        bridge_token="token",
    )


def test_kv_rows_format_and_type():
    import tomllib

    from bookclerk_plugin_sdk.tools import render_env_types

    manifest = tomllib.loads((FIXTURES / "valid-kv" / "plugin.toml").read_text(encoding="utf-8"))
    rendered = format_manifest(manifest)
    assert 'namespace = "sync.cursors"' in rendered
    assert "max_value_bytes = 4096" in rendered
    assert "max_keys = 500" in rendered
    stub = render_env_types(manifest)
    assert "from bookclerk_plugin_sdk.workerd import KvNamespace" in stub
    assert "    KV: KvNamespace" in stub
    assert "    CURSORS: KvNamespace" in stub
    assert "sync.cursors" in stub


@pytest.mark.parametrize(
    "triggers",
    [
        {"crons": ["*/30 * * * *", "0 3 * * MON"]},
        {"jobs": ["echo.sync"], "crons": ["0 0 * * *"]},
    ],
)
def test_format_keeps_cron_and_job_triggers(triggers: dict[str, list[str]]) -> None:
    import tomllib

    rendered = format_manifest(
        {
            "api_version": 3,
            "id": "echo",
            "runtime": "native",
            "command": "./echo",
            "triggers": triggers,
            "capabilities": {"network": {"mode": "deny"}},
        }
    )
    assert tomllib.loads(rendered)["triggers"] == triggers


def test_format_keeps_queues_declaration():
    text = (FIXTURES / "valid-queues" / "plugin.toml").read_text(encoding="utf-8")
    import tomllib

    rendered = format_manifest(tomllib.loads(text))
    assert "[[queues.producers]]" in rendered
    assert "[[queues.consumers]]" in rendered
    assert 'dead_letter_queue = "jobs-dlq"' in rendered
    assert "not implemented" not in rendered.lower()


def test_validate_rejects_reserved_and_duplicate_queues():
    from bookclerk_plugin_sdk.tools import validate_manifest

    base = {
        "api_version": 3,
        "id": "echo",
        "runtime": "native",
        "command": "./echo",
        "entrypoints": ["cli"],
        "capabilities": {"network": {"mode": "deny"}},
    }
    with pytest.raises(ValueError, match="host-reserved"):
        validate_manifest(
            {**base, "queues": {"producers": [{"queue": "core.events", "binding": "Q"}]}}
        )
    with pytest.raises(ValueError, match="is duplicated"):
        validate_manifest({**base, "queues": {"consumers": [{"queue": "jobs"}, {"queue": "jobs"}]}})
    with pytest.raises(ValueError, match="collides"):
        validate_manifest(
            {**base, "queues": {"producers": [{"queue": "jobs", "binding": "EVENTS"}]}}
        )
    with pytest.raises(ValueError, match="must differ"):
        validate_manifest(
            {**base, "queues": {"consumers": [{"queue": "jobs", "dead_letter_queue": "jobs"}]}}
        )


def test_notifier_deliverability_check_is_a_boolean_formatted_only_when_true():
    from bookclerk_plugin_sdk.tools import validate_manifest

    base = {
        "api_version": 3,
        "id": "mailer",
        "runtime": "native",
        "command": "./mailer",
        "entrypoints": ["notifier"],
        "capabilities": {"network": {"mode": "deny"}},
        "notifier": {"destinations": ["channel"]},
    }
    validate_manifest(
        {**base, "notifier": {"destinations": ["channel"], "deliverability_check": True}}
    )
    with pytest.raises(ValueError, match="deliverability_check` must be a boolean"):
        validate_manifest(
            {**base, "notifier": {"destinations": ["channel"], "deliverability_check": "yes"}}
        )
    on = format_manifest(
        {**base, "notifier": {"destinations": ["channel"], "deliverability_check": True}}
    )
    assert "deliverability_check = true" in on
    assert "deliverability_check" not in format_manifest(base)


def test_notifier_delivery_reports_name_known_kinds_and_are_formatted():
    from bookclerk_plugin_sdk.tools import validate_manifest

    def manifest(reports):
        return {
            "api_version": 3,
            "id": "mailer",
            "runtime": "native",
            "command": "./mailer",
            "entrypoints": ["notifier"],
            "capabilities": {"network": {"mode": "deny"}},
            "notifier": {"destinations": ["channel"], "delivery_reports": reports},
        }

    validate_manifest(manifest(["delivered", "bounced"]))
    with pytest.raises(ValueError, match="unknown kind `opened`"):
        validate_manifest(manifest(["opened"]))
    with pytest.raises(ValueError, match="names a kind twice"):
        validate_manifest(manifest(["bounced", "bounced"]))
    assert 'delivery_reports = [\n    "delivered",\n    "bounced",\n]' in format_manifest(
        manifest(["delivered", "bounced"])
    )
    assert "delivery_reports" not in format_manifest(manifest([]))


def test_validate_metadata_files_rejects_unknown_keys_and_non_bool_writes():
    from bookclerk_plugin_sdk.tools import validate_manifest

    dialect = {"id": "txt", "name": "Text", "file_names": ["desc.txt"], "fields": ["description"]}
    base = {
        "api_version": 3,
        "id": "echo",
        "runtime": "native",
        "command": "./echo",
        "entrypoints": ["metadataFiles"],
        "capabilities": {"network": {"mode": "deny"}},
    }
    validate_manifest({**base, "metadata_files": {"dialects": [{**dialect, "writes": True}]}})
    with pytest.raises(ValueError, match="has unknown key `wrties`"):
        validate_manifest({**base, "metadata_files": {"dialects": [{**dialect, "wrties": True}]}})
    with pytest.raises(ValueError, match="writes must be a boolean"):
        validate_manifest(
            {**base, "metadata_files": {"dialects": [{**dialect, "writes": "false"}]}}
        )
    with pytest.raises(ValueError, match="has unknown key `extra`"):
        validate_manifest({**base, "metadata_files": {"dialects": [dialect], "extra": 1}})


def test_calendar_date_rejects_unicode_digits_and_unquoted_toml_dates():
    import tomllib

    from bookclerk_plugin_sdk.tools import validate_author_compatibility_date, validate_manifest

    with pytest.raises(ValueError, match="YYYY-MM-DD"):
        validate_author_compatibility_date("２０２６-０８-０１")
    text = """
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]
[workerd]
compatibility_date = 2026-08-01
main_module = "index.js"
[capabilities.network]
mode = "deny"
"""
    with pytest.raises(ValueError, match="compatibility_date"):
        validate_manifest(tomllib.loads(text))


_FMT_CORPUS = FIXTURES / "fmt-corpus"
_FMT_CORPUS_INDEX: dict[str, str] = json.loads(
    (_FMT_CORPUS / "index.json").read_text(encoding="utf-8")
)


@pytest.mark.parametrize("name", sorted(_FMT_CORPUS_INDEX))
def test_fmt_matches_the_rust_corpus(name: str, tmp_path: Path) -> None:
    """``fmt`` writes what the Rust formatter wrote for each first-party manifest."""
    target = tmp_path / "plugin.toml"
    shutil.copyfile(ROOT / _FMT_CORPUS_INDEX[name], target)
    fmt_plugin_toml(target, check_only=False)
    # Bytes, so a CRLF write on Windows cannot pass as the LF fixture.
    assert target.read_bytes() == (_FMT_CORPUS / name).read_bytes()
    assert fmt_plugin_toml(_FMT_CORPUS / name, check_only=True).startswith("ok ")


def test_format_manifest_does_not_insert_python_flags():
    rendered = format_manifest(
        {
            "api_version": 3,
            "id": "echo",
            "runtime": "workerd",
            "entrypoints": ["cli"],
            "workerd": {
                "compatibility_date": "2026-08-01",
                "main_module": "plugin.py",
            },
            "modules": [{"name": "plugin.py", "type": "python"}],
            "capabilities": {"network": {"mode": "deny"}},
        }
    )
    assert "python_workers" not in rendered


def test_format_omits_module_path_when_absent():
    rendered = format_manifest(
        {
            "api_version": 3,
            "id": "echo",
            "runtime": "workerd",
            "entrypoints": ["cli"],
            "workerd": {
                "compatibility_date": "2026-08-01",
                "main_module": "index.js",
            },
            "modules": [{"name": "index.js"}],
        }
    )
    assert 'name = "index.js"' in rendered
    assert "path =" not in rendered


def test_check_outbound_needs_domains_or_tcp():
    with pytest.raises(ValueError, match="domains, tcp or a network setting is required"):
        check_plugin(FIXTURES / "invalid-outbound-no-domains")
    check_plugin(FIXTURES / "valid-outbound-tcp-only")


def test_check_rejects_native_with_domains():
    with pytest.raises(ValueError, match="only valid for runtime"):
        check_plugin(FIXTURES / "invalid-native-with-domains")


@pytest.mark.parametrize("padded", [" echo", "echo "])
def test_validate_plugin_id_rejects_whitespace(padded: str):
    with pytest.raises(ValueError, match="whitespace"):
        validate_plugin_id(padded)


# Fixtures with a formatted gold: the Rust `bookclerk-plugin fmt` output,
# which every SDK's formatter must reproduce byte for byte.
FMT_GOLDS = ["valid-native", "valid-workerd", "fmt-full"]


@pytest.mark.parametrize("name", FMT_GOLDS)
def test_fmt_check_gold(name):
    gold = FIXTURES / name / "plugin.fmt.toml"
    assert "ok" in fmt_plugin_toml(gold, check_only=True)


@pytest.mark.parametrize("name", FMT_GOLDS)
def test_format_manifest_matches_gold(name: str) -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text

    source = (FIXTURES / name / "plugin.toml").read_text(encoding="utf-8")
    gold = (FIXTURES / name / "plugin.fmt.toml").read_text(encoding="utf-8")
    assert format_manifest(read_manifest_text(source)[1]) == gold


def test_fmt_rewrites_to_gold(tmp_path: Path) -> None:
    target = tmp_path / "plugin.toml"
    shutil.copy(FIXTURES / "fmt-full" / "plugin.toml", target)
    assert "wrote" in fmt_plugin_toml(target, check_only=False)
    gold = (FIXTURES / "fmt-full" / "plugin.fmt.toml").read_text(encoding="utf-8")
    assert target.read_text(encoding="utf-8") == gold
    assert "ok" in fmt_plugin_toml(target, check_only=True)


def test_fmt_check_rejects_unformatted() -> None:
    with pytest.raises(ValueError, match="would reformat"):
        fmt_plugin_toml(FIXTURES / "fmt-full" / "plugin.toml", check_only=True)


def test_check_echo_python_workerd():
    msg = check_plugin(ECHO_PY)
    assert "echo_workerd_python" in msg


def test_package_python_vendors_sdk_package(tmp_path: Path):
    out = tmp_path / "dist"
    archive = package_plugin(ECHO_PY, out)
    assert archive.is_file()
    import tarfile

    with tarfile.open(archive, "r:gz") as tar:
        names = tar.getnames()
    assert any(n.endswith("bookclerk_plugin_sdk/workerd.py") for n in names)
    assert any(n.endswith("modules/plugin.py") for n in names)


def test_package_carries_the_plugins_license_files(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    import shutil
    import tarfile

    from bookclerk_plugin_sdk import cli

    plugin = tmp_path / "plugin"
    shutil.copytree(ECHO_PY, plugin)
    for name in license_files(plugin):
        (plugin / name).unlink()
    out = tmp_path / "dist"
    assert cli.main(["package", "--out", str(out), str(plugin)]) == 0
    assert "has no LICENSE file" in capsys.readouterr().err

    names = ["LICENSE-MIT", "THIRD-PARTY-NOTICES.txt", "license.rst"]
    for name in [*names, "license.key", "LICENSE_KEY", "licenses.md", "noticeboard"]:
        (plugin / name).write_text(name, encoding="utf-8")
    (plugin / "notice").mkdir()
    assert license_files(plugin) == names
    with tarfile.open(package_plugin(plugin, out), "r:gz") as tar:
        packed = {name.removeprefix("./") for name in tar.getnames()}
    assert packed.issuperset(names)
    assert not packed & {"license.key", "LICENSE_KEY", "licenses.md", "noticeboard", "notice"}
    assert cli.main(["package", "--out", str(out), str(plugin)]) == 0
    assert "has no LICENSE file" not in capsys.readouterr().err

    (plugin / "COPYING").symlink_to("LICENSE-MIT")
    with pytest.raises(ValueError, match="symlink"):
        package_plugin(plugin, out)


def test_package_refuses_module_symlink_without_outside_bytes(tmp_path: Path):

    from bookclerk_plugin_sdk.path_guard import copy_tree_no_symlinks

    plugin = tmp_path / "plugin"
    modules = plugin / "modules"
    modules.mkdir(parents=True)
    (plugin / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    outside = tmp_path / "outside.txt"
    outside.write_text("SECRET_OUTSIDE_BYTES", encoding="utf-8")
    leak = modules / "leak.txt"
    leak.symlink_to(outside)

    dest = tmp_path / "copy"
    with pytest.raises(ValueError, match="symlink"):
        copy_tree_no_symlinks(modules, dest)

    out = tmp_path / "dist"
    with pytest.raises(ValueError, match="symlink"):
        package_plugin(plugin, out)
    assert not any(out.glob("*.tar.gz"))
    assert "SECRET_OUTSIDE_BYTES" not in "".join(
        p.read_text(encoding="utf-8", errors="ignore") for p in out.rglob("*") if p.is_file()
    )


def test_package_refuses_intermediate_dir_symlink(tmp_path: Path):
    plugin = tmp_path / "plugin"
    modules = plugin / "modules"
    modules.mkdir(parents=True)
    (plugin / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    outside = tmp_path / "outside_mods"
    outside.mkdir()
    (outside / "x.py").write_text("x = 1\n", encoding="utf-8")
    (modules / "vendor").symlink_to(outside)
    out = tmp_path / "dist"
    with pytest.raises(ValueError, match="symlink"):
        package_plugin(plugin, out)


def test_package_refuses_version_path_traversal(tmp_path: Path):
    plugin = tmp_path / "plugin"
    modules = plugin / "modules"
    modules.mkdir(parents=True)
    toml = (ECHO_PY / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('version = "1.0.0"', 'version = "../../../victim"', 1)
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    out = tmp_path / "dist"
    out.mkdir()
    victim = tmp_path / "victim-workerd.tar.gz"
    victim.write_bytes(b"PREEXISTING")
    with pytest.raises(ValueError, match=r"\.\.|escape"):
        package_plugin(plugin, out)
    assert victim.read_bytes() == b"PREEXISTING"


def test_package_allows_symlinked_plugin_root(tmp_path: Path):
    real = tmp_path / "real"
    modules = real / "modules"
    modules.mkdir(parents=True)
    (real / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    link = tmp_path / "link"
    link.symlink_to(real)
    out = tmp_path / "dist"
    archive = package_plugin(link, out)
    assert archive.is_file()


def test_refuse_symlink_allows_symlinked_trusted_root(tmp_path: Path):
    from bookclerk_plugin_sdk.path_guard import refuse_symlink_path, resolve_under

    real = tmp_path / "real"
    real.mkdir()
    (real / "child.txt").write_text("ok\n", encoding="utf-8")
    link = tmp_path / "link"
    link.symlink_to(real)
    child = resolve_under(link, "child.txt")
    # Root may be a symlink; child must not be.
    assert refuse_symlink_path(link, child) == child


def test_refuse_symlink_blocks_bookclerk_dir_link(tmp_path: Path):
    from bookclerk_plugin_sdk.path_guard import refuse_symlink_path, resolve_under
    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config

    plugin = tmp_path / "plugin"
    modules = plugin / "modules"
    modules.mkdir(parents=True)
    (plugin / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml")
        .read_text(encoding="utf-8")
        .replace('[[kv_namespaces]]\nbinding = "KV"\n', ""),
        encoding="utf-8",
    )
    for name in ("plugin.py", "notes.py"):
        (modules / name).write_text(
            (ECHO_PY / "modules" / name).read_text(encoding="utf-8"),
            encoding="utf-8",
        )
    outside = tmp_path / "outside_dir"
    outside.mkdir()
    (plugin / ".bookclerk").symlink_to(outside)
    with pytest.raises(ValueError, match="symlink|escape"):
        # realpath containment refuses the symlink escape at resolve_under;
        # refuse_symlink_path remains the suffix guard for non-escaping links.
        bookclerk = resolve_under(plugin, ".bookclerk")
        refuse_symlink_path(plugin, bookclerk)
    # Generated embeds go to a host session dir — plugin `.bookclerk` symlink is ignored.
    generated = materialize_config(
        plugin,
        __import__("tomllib").loads((plugin / "plugin.toml").read_text(encoding="utf-8")),
        listen_port=0,
        bridge_token="token",
    )
    assert not (outside / "bridge.js").exists()
    assert generated.state_dir != plugin
    assert (generated.state_dir / ".bookclerk" / "bridge.js").is_file()
    import shutil

    shutil.rmtree(generated.state_dir, ignore_errors=True)


def test_refuse_symlink_blocks_main_module_link(tmp_path: Path):
    import tomllib

    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config

    plugin = tmp_path / "plugin"
    modules = plugin / "modules"
    modules.mkdir(parents=True)
    (plugin / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml")
        .read_text(encoding="utf-8")
        .replace('[[kv_namespaces]]\nbinding = "KV"\n', ""),
        encoding="utf-8",
    )
    outside = tmp_path / "outside_main.py"
    outside.write_text("# outside\n", encoding="utf-8")
    (modules / "plugin.py").symlink_to(outside)
    with pytest.raises(ValueError, match="symlink"):
        materialize_config(
            plugin,
            tomllib.loads((plugin / "plugin.toml").read_text(encoding="utf-8")),
            listen_port=0,
            bridge_token="token",
        )


def test_sync_embed_optional_vendor(tmp_path: Path):
    staging = tmp_path / "plugin"
    staging.mkdir()
    (staging / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    modules = staging / "modules"
    modules.mkdir()
    for name in ("plugin.py", "notes.py"):
        (modules / name).write_text(
            (ECHO_PY / "modules" / name).read_text(encoding="utf-8"),
            encoding="utf-8",
        )
    assert "synced" in sync_embed(staging)
    assert (modules / "bookclerk_plugin_sdk" / "workerd.py").is_file()
    assert "ok" in check_plugin(staging)


def test_sync_embed_creates_absent_default_modules(tmp_path: Path):
    staging = tmp_path / "plugin"
    staging.mkdir()
    (staging / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    # No modules/ yet — ordinary first-time sync-embed.
    assert not (staging / "modules").exists()
    assert "synced" in sync_embed(staging)
    assert (staging / "modules" / "bookclerk_plugin_sdk" / "workerd.py").is_file()


def test_sync_embed_creates_nested_missing_modules_path(tmp_path: Path):
    staging = tmp_path / "plugin"
    staging.mkdir()
    toml = (ECHO_PY / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('modules_dir = "modules"', 'modules_dir = "mods/nested"')
    if 'modules_dir = "mods/nested"' not in toml:
        # Echo fixture may omit modules_dir (defaults to modules); inject under [workerd].
        toml = toml.replace(
            "[workerd]",
            '[workerd]\nmodules_dir = "mods/nested"',
            1,
        )
    (staging / "plugin.toml").write_text(toml, encoding="utf-8")
    assert "synced" in sync_embed(staging)
    assert (staging / "mods" / "nested" / "bookclerk_plugin_sdk" / "workerd.py").is_file()


def test_sync_embed_refuses_modules_and_leaf_symlinks(tmp_path: Path):
    staging = tmp_path / "plugin"
    staging.mkdir()
    (staging / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "workerd.py").write_text("SECRET", encoding="utf-8")
    modules = staging / "modules"
    modules.symlink_to(outside)
    with pytest.raises(ValueError, match="symlink"):
        sync_embed(staging)

    modules.unlink()
    modules.mkdir()
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    pkg = modules / "bookclerk_plugin_sdk"
    pkg.mkdir()
    (pkg / "workerd.py").symlink_to(outside / "workerd.py")
    with pytest.raises(ValueError, match="symlink"):
        sync_embed(staging)
    assert (outside / "workerd.py").read_text(encoding="utf-8") == "SECRET"


def test_sync_embed_refuses_dangling_package_dir_link(tmp_path: Path):
    staging = tmp_path / "plugin"
    staging.mkdir()
    (staging / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    modules = staging / "modules"
    modules.mkdir()
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    (modules / "bookclerk_plugin_sdk").symlink_to(staging / "missing-pkg")
    with pytest.raises(ValueError, match="symlink"):
        sync_embed(staging)


def test_sync_embed_allows_symlinked_operator_root(tmp_path: Path):
    real = tmp_path / "real-plugin"
    real.mkdir()
    (real / "plugin.toml").write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    modules = real / "modules"
    modules.mkdir()
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    link = tmp_path / "link-plugin"
    link.symlink_to(real)
    assert "synced" in sync_embed(link)
    assert (modules / "bookclerk_plugin_sdk" / "workerd.py").is_file()


def test_package_refuses_toml_leaf_symlink(tmp_path: Path):
    plugin = tmp_path / "plugin"
    plugin.mkdir()
    outside = tmp_path / "evil.toml"
    outside.write_text(
        (ECHO_PY / "plugin.toml").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    (plugin / "plugin.toml").symlink_to(outside)
    modules = plugin / "modules"
    modules.mkdir()
    (modules / "plugin.py").write_text(
        (ECHO_PY / "modules" / "plugin.py").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match="symlink"):
        package_plugin(plugin, tmp_path / "dist")


def test_format_manifest_emits_sealed_and_loopback_tables():
    text = format_manifest(
        {
            "api_version": 3,
            "id": "echo",
            "runtime": "native",
            "command": "./echo",
            "entrypoints": ["cli"],
            "secrets": {"binding": "SECRETS"},
            "oauth": {"binding": "OAUTH"},
            "capabilities": {"network": {"mode": "deny"}},
        }
    )
    assert "\n[secrets]\n" in text
    assert "\n[oauth]\n" in text
    assert 'binding = "SECRETS"' in text
    assert 'binding = "OAUTH"' in text


def test_env_properties_include_sealed_and_loopback_bindings(tmp_path: Path):
    names = [name for name, _, _ in env_properties_for({"id": "echo", "secrets": {}, "oauth": {}})]
    assert "SECRETS" in names
    assert "OAUTH" in names
    (tmp_path / "plugin.toml").write_text(
        format_manifest(
            {
                "api_version": 3,
                "id": "echo",
                "runtime": "native",
                "command": "./echo",
                "entrypoints": ["cli"],
                "secrets": {"binding": "SECRETS"},
                "oauth": {"binding": "OAUTH"},
                "capabilities": {"network": {"mode": "deny"}},
            }
        ),
        encoding="utf-8",
    )
    msg = generate_types(tmp_path)
    stub = (tmp_path / "bookclerk_configuration.py").read_text(encoding="utf-8")
    assert "wrote" in msg
    assert "SECRETS: dict[str, str]" in stub
    assert "OAUTH: Any" in stub
    assert "[secrets]" in stub
    assert "[oauth]" in stub


def test_write_file_under_refuses_leaf_symlink_and_allows_double_dot(tmp_path: Path):
    from bookclerk_plugin_sdk.path_guard import write_file_under

    root = tmp_path / "state"
    root.mkdir()
    written = write_file_under(root, "edition..2.js", "ok")
    assert written.read_text(encoding="utf-8") == "ok"
    victim = tmp_path / "victim"
    victim.write_text("VICTIM", encoding="utf-8")
    (root / "adapter.js").symlink_to(victim)
    with pytest.raises(ValueError, match="symlink"):
        write_file_under(root, "adapter.js", "NEW")
    assert victim.read_text(encoding="utf-8") == "VICTIM"


def test_materialize_refuses_supplied_state_leaf_symlink(tmp_path: Path):
    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config

    plugin = tmp_path / "plugin"
    modules = plugin / "modules"
    modules.mkdir(parents=True)
    (modules / "main.js").write_text("export default class X {}\n", encoding="utf-8")
    state = tmp_path / "state"
    bookclerk = state / ".bookclerk"
    bookclerk.mkdir(parents=True)
    victim = tmp_path / "victim.js"
    victim.write_text("VICTIM", encoding="utf-8")
    (bookclerk / "adapter.js").symlink_to(victim)
    manifest = {
        "api_version": 3,
        "id": "leaf",
        "runtime": "workerd",
        "entrypoints": ["cli"],
        "workerd": {
            "compatibility_date": "2026-08-01",
            "main_module": "main.js",
            "modules_dir": "modules",
            "entrypoint": "default",
        },
        "capabilities": {"network": {"mode": "deny"}},
    }
    with pytest.raises(ValueError, match="symlink"):
        materialize_config(
            plugin,
            manifest,
            listen_port=0,
            bridge_token="token",
            state_dir=state,
        )
    assert victim.read_text(encoding="utf-8") == "VICTIM"


def test_materialize_nested_modules_and_double_dot_name(tmp_path: Path):
    import shutil

    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config

    plugin = tmp_path / "plugin"
    main = plugin / "dist" / "modules" / "nested" / "edition..2.js"
    main.parent.mkdir(parents=True)
    main.write_text("export default class Nested {}\n", encoding="utf-8")
    generated = materialize_config(
        plugin,
        {
            "api_version": 3,
            "id": "nested",
            "runtime": "workerd",
            "entrypoints": ["cli"],
            "workerd": {
                "compatibility_date": "2026-08-01",
                "main_module": "nested/edition..2.js",
                "modules_dir": "dist/modules",
                "entrypoint": "default",
            },
            "capabilities": {"network": {"mode": "deny"}},
        },
        listen_port=0,
        bridge_token="token",
    )
    text = generated.config_path.read_text(encoding="utf-8")
    assert "/dist/modules/nested/edition..2.js" in text
    shutil.rmtree(generated.state_dir, ignore_errors=True)


def test_materialize_falls_back_when_compatibility_date_is_newer_than_pin(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
):
    from bookclerk_plugin_sdk.sparse_workerd.config import materialize_config
    from bookclerk_plugin_sdk.tools import WORKERD_PIN_COMPAT_DATE

    # One day past the pin, so the boundary tracks every pin bump.
    newer = (date.fromisoformat(WORKERD_PIN_COMPAT_DATE) + timedelta(days=1)).isoformat()
    plugin = tmp_path / "plugin"
    modules = plugin / "modules"
    modules.mkdir(parents=True)
    (modules / "index.js").write_text("export default class X {}\n", encoding="utf-8")
    generated = materialize_config(
        plugin,
        {
            "api_version": 3,
            "id": "echo",
            "runtime": "workerd",
            "entrypoints": ["cli"],
            "workerd": {
                "compatibility_date": newer,
                "main_module": "index.js",
                "modules_dir": "modules",
                "entrypoint": "default",
            },
            "capabilities": {"network": {"mode": "deny"}},
        },
        listen_port=0,
        bridge_token="token",
    )
    text = generated.config_path.read_text(encoding="utf-8")
    assert f'compatibilityDate = "{WORKERD_PIN_COMPAT_DATE}"' in text
    assert newer not in text
    assert "Falling back" in capsys.readouterr().err


def test_workerd_cache_and_currency(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    from bookclerk_plugin_sdk.sparse_workerd.ensure import (
        _is_current,
        binary_name,
        default_cache_dir,
        ensure_workerd,
        load_pin,
    )

    cache = tmp_path / "wd-cache"
    monkeypatch.setenv("BOOKCLERK_WORKERD_CACHE", str(cache))
    assert default_cache_dir() == cache.resolve()

    pin = load_pin()
    stamp_dir = tmp_path / "stamped"
    stamp_dir.mkdir()
    (stamp_dir / pin["version_stamp"]).write_text(pin["release_tag"] + "\n", encoding="utf-8")
    missing = stamp_dir / "workerd"
    assert _is_current(missing, pin) is False
    present = stamp_dir / "present-workerd"
    present.write_bytes(b"not-executable-needed")
    assert _is_current(present, pin) is True

    # Symlink to a stamped regular file still counts as current (override path).
    link = stamp_dir / "link-workerd"
    link.symlink_to(present)
    assert _is_current(link, pin) is True

    probe_dir = tmp_path / "probe"
    probe_dir.mkdir()
    script = probe_dir / "fake-workerd"
    script.write_text(
        f"#!/bin/sh\nprintf '%s\\n' '{pin['release_tag']}'\n",
        encoding="utf-8",
    )
    script.chmod(0o755)
    assert _is_current(script, pin) is True
    script_link = probe_dir / "fake-workerd-link"
    script_link.symlink_to(script)
    assert _is_current(script_link, pin) is True

    # Explicit absolute override that is a symlink must be accepted without download.
    monkeypatch.setenv("BOOKCLERK_WORKERD_BIN", str(link))

    def _forbid_download(*_a, **_k):  # pragma: no cover - must not run
        raise AssertionError("ensure_workerd must not download when override matches")

    monkeypatch.setattr(
        "bookclerk_plugin_sdk.sparse_workerd.ensure.urllib.request.urlopen",
        _forbid_download,
    )
    got = ensure_workerd(cache_dir=cache)
    assert Path(got).resolve() == present.resolve()

    # No-stamp --version symlink override.
    monkeypatch.setenv("BOOKCLERK_WORKERD_BIN", str(script_link))
    got2 = ensure_workerd(cache_dir=cache)
    assert Path(got2).resolve() == script.resolve()

    # Mismatched override falls through; managed cache leaf symlink is refused.
    bad = tmp_path / "wrong-workerd"
    bad.write_bytes(b"nope")
    monkeypatch.setenv("BOOKCLERK_WORKERD_BIN", str(bad))
    managed = cache / binary_name()
    cache.mkdir(parents=True, exist_ok=True)
    if managed.exists() or managed.is_symlink():
        managed.unlink()
    outside = tmp_path / "outside-bin"
    outside.write_bytes(b"OUT")
    managed.symlink_to(outside)
    try:
        ensure_workerd(cache_dir=cache)
        raise AssertionError("expected managed cache symlink refusal")
    except ValueError as err:
        assert "symlink" in str(err).lower()
    assert outside.read_bytes() == b"OUT"


def test_manifest_capabilities_report_queues():
    from bookclerk_plugin_sdk.sparse_workerd.config import manifest_capabilities

    caps = manifest_capabilities(
        {
            "id": "q",
            "entrypoints": ["cli"],
            "queues": {
                "producers": [
                    {"queue": "jobs", "binding": "JOBS"},
                    {"queue": "jobs", "binding": "JOBS_AGAIN"},
                ],
                "consumers": [{"queue": "notify"}],
            },
        }
    )
    assert caps["queueConsumers"] == ["notify"]
    assert caps["queueProducers"] == ["jobs"]
    assert caps["bindings"] == ["JOBS", "JOBS_AGAIN"]


# The `types` stub for the every-section fixture, reviewed by hand once and
# compared byte for byte so a change to any binding, type or doc line shows.
ENV_GOLD = Path(__file__).parent / "golden" / "fmt-full.env.txt"


def test_render_env_types_matches_gold():
    import tomllib

    from bookclerk_plugin_sdk.tools import render_env_types

    manifest = tomllib.loads((FIXTURES / "fmt-full" / "plugin.toml").read_text(encoding="utf-8"))
    assert render_env_types(manifest) == ENV_GOLD.read_text(encoding="utf-8")


def test_render_env_types_minimal_manifest_imports_nothing_extra():
    from bookclerk_plugin_sdk.tools import render_env_types

    stub = render_env_types({"id": "bare"})
    assert "    CONFIG: dict[str, Any]\n" in stub
    assert "DatabaseBinding" not in stub
    assert "bookclerk_plugin_sdk.workerd" not in stub
    assert [name for name, _, _ in env_properties_for({"id": "bare", "vars": {}})] == ["CONFIG"]


def test_env_properties_default_binding_names():
    manifest = {
        "id": "defaults",
        "secrets": {},
        "work_fs": {},
        "kv_namespaces": [{}],
        "oauth": {},
        "events": {"producers": [{"type": "a_done"}, {"type": "b_done"}]},
    }
    props = {name: (type_, doc) for name, type_, doc in env_properties_for(manifest)}
    assert list(props) == ["CONFIG", "SECRETS", "EVENTS", "WORK_FS", "KV", "OAUTH"]
    assert props["EVENTS"][1] == "`[[events.producers]]` outbox publisher (a_done, b_done)."


def test_env_properties_var_types():
    manifest = {"id": "v", "vars": {"t": {"k": 1}, "d": date(2026, 1, 1)}}
    config = env_properties_for(manifest)[0][1]
    assert config == 'dict[str, Any]  # {"d": Any, "t": dict[str, Any]}'


@pytest.mark.parametrize("binding", ["CONFIG", "SECRETS", "EVENTS", "WORK_FS", "KV", "OAUTH"])
def test_env_properties_database_cannot_take_a_host_binding(binding: str):
    with pytest.raises(ValueError, match="collides with a Bookclerk binding"):
        env_properties_for({"id": "x", "databases": [{"binding": binding}]})


def test_env_properties_refuse_a_binding_declared_twice():
    manifest = {"id": "x", "databases": [{"binding": "DB"}], "kv_namespaces": [{"binding": "DB"}]}
    with pytest.raises(ValueError, match="declared twice"):
        env_properties_for(manifest)


def _native_plugin(tmp_path: Path, extra: str = "") -> Path:
    """Copy the native fixture beside a stand-in binary and return its root."""
    plugin = tmp_path / "native"
    plugin.mkdir()
    toml = (FIXTURES / "valid-native" / "plugin.toml").read_text(encoding="utf-8")
    (plugin / "plugin.toml").write_text(toml + extra, encoding="utf-8")
    binary = plugin / "echo-tools"
    binary.write_bytes(b"\x7fELF stand-in")
    binary.chmod(0o600)
    return plugin


def _members(archive: Path) -> dict[str, tuple[int, bytes]]:
    """Each regular file in an archive: its mode bits and bytes."""
    import tarfile

    with tarfile.open(archive, "r:gz") as tar:
        return {
            info.name: (info.mode & 0o777, tar.extractfile(info).read())  # type: ignore[union-attr]
            for info in tar.getmembers()
            if info.isfile()
        }


def test_package_native_archive_layout_and_checksum(tmp_path: Path):
    import hashlib

    from bookclerk_plugin_sdk.tools import _host_target

    plugin = _native_plugin(tmp_path)
    out = tmp_path / "dist" / "nested"
    archive = package_plugin(plugin, out)

    assert archive == out / f"bookclerk-plugin-echo_tools-0.1.0-{_host_target()}.tar.gz"
    members = _members(archive)
    assert set(members) == {"./plugin.toml", "./echo-tools"}
    assert members["./plugin.toml"][1] == (plugin / "plugin.toml").read_bytes()
    assert members["./echo-tools"] == (0o755, b"\x7fELF stand-in")
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    assert (out / "SHA256SUMS").read_text(encoding="utf-8") == f"{digest}  {archive.name}\n"
    # Only the archive and its checksums stay behind: no staging or attempt dirs.
    assert sorted(p.name for p in out.iterdir()) == sorted([archive.name, "SHA256SUMS"])


def test_package_native_replaces_its_own_checksum_line(tmp_path: Path):
    import hashlib

    plugin = _native_plugin(tmp_path)
    out = tmp_path / "dist"
    out.mkdir()
    (out / "SHA256SUMS").write_text("abc  other.tar.gz\n\n", encoding="utf-8")
    package_plugin(plugin, out)
    (plugin / "echo-tools").write_bytes(b"rebuilt")
    archive = package_plugin(plugin, out)
    lines = (out / "SHA256SUMS").read_text(encoding="utf-8").splitlines()
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    assert lines == ["abc  other.tar.gz", f"{digest}  {archive.name}"]


def test_package_native_reuses_a_stale_staging_dir(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    out = tmp_path / "dist"
    stale = out / ".staging-echo_tools"
    stale.mkdir(parents=True)
    (stale / "leftover").write_text("old", encoding="utf-8")
    archive = package_plugin(plugin, out)
    assert "./leftover" not in _members(archive)
    assert not stale.exists()


def test_package_native_without_version_uses_zero(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    (plugin / "plugin.toml").write_text(toml.replace('version = "0.1.0"\n', ""), encoding="utf-8")
    assert "-0.0.0-" in package_plugin(plugin, tmp_path / "dist").name


def test_package_native_absolute_command(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    built = tmp_path / "build" / "echo-tools-bin"
    built.parent.mkdir()
    built.write_bytes(b"absolute")
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('command = "./echo-tools"', f"command = {str(built)!r}")
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    members = _members(package_plugin(plugin, tmp_path / "dist"))
    assert members["./echo-tools-bin"] == (0o755, b"absolute")


def test_package_native_missing_binary(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    (plugin / "echo-tools").unlink()
    with pytest.raises(FileNotFoundError, match="native binary not found for package"):
        package_plugin(plugin, tmp_path / "dist")


def test_package_native_refuses_a_binary_symlink(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    real = tmp_path / "real-binary"
    real.write_bytes(b"outside")
    (plugin / "echo-tools").unlink()
    (plugin / "echo-tools").symlink_to(real)
    with pytest.raises((ValueError, FileNotFoundError)):
        package_plugin(plugin, tmp_path / "dist")


def test_package_copies_an_embedded_logo(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('runtime = "native"', 'logo = "assets/logo.png"\nruntime = "native"')
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    (plugin / "assets").mkdir()
    (plugin / "assets" / "logo.png").write_bytes(b"\x89PNG")
    members = _members(package_plugin(plugin, tmp_path / "dist"))
    assert members["./assets/logo.png"][1] == b"\x89PNG"


def test_package_refuses_a_missing_embedded_logo(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('runtime = "native"', 'logo = "assets/logo.png"\nruntime = "native"')
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    (plugin / "assets").mkdir()
    with pytest.raises(FileNotFoundError, match="embedded logo missing for package"):
        package_plugin(plugin, tmp_path / "dist")


def test_package_skips_a_url_logo(tmp_path: Path):
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace(
        'runtime = "native"', 'logo = "https://example.com/logo.png"\nruntime = "native"'
    )
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    assert set(_members(package_plugin(plugin, tmp_path / "dist"))) == {
        "./plugin.toml",
        "./echo-tools",
    }


def test_validate_accepts_and_rejects_cron_triggers():
    from bookclerk_plugin_sdk.tools import MAX_CRON_TRIGGERS, validate_manifest

    base = {
        "api_version": 3,
        "id": "echo",
        "runtime": "native",
        "command": "./echo",
        "capabilities": {"network": {"mode": "deny"}},
    }
    # Crons alone satisfy "declare at least one entrypoint or trigger".
    validate_manifest({**base, "triggers": {"crons": ["*/30 * * * *", "0 3 * * MON-FRI"]}})
    with pytest.raises(ValueError, match="array of strings"):
        validate_manifest({**base, "triggers": {"crons": "* * * * *"}})
    with pytest.raises(ValueError, match="array of strings"):
        validate_manifest({**base, "entrypoints": ["cli"], "triggers": {"crons": False}})
    with pytest.raises(ValueError, match="at most"):
        validate_manifest(
            {
                **base,
                "triggers": {"crons": [f"{m} * * * *" for m in range(MAX_CRON_TRIGGERS + 1)]},
            }
        )
    with pytest.raises(ValueError, match="ASCII string"):
        validate_manifest({**base, "triggers": {"crons": [5]}})
    with pytest.raises(ValueError, match="needs 5 fields"):
        validate_manifest({**base, "triggers": {"crons": ["* * * *"]}})
    with pytest.raises(ValueError, match="is not recognized"):
        validate_manifest({**base, "triggers": {"crons": ["@daily * * * *"]}})
    # The host's field bounds: minute 59 passes, 60 does not.
    validate_manifest({**base, "triggers": {"crons": ["59 * * * *", "0 0 1-31/2 jan-dec 7"]}})
    with pytest.raises(ValueError, match="minute value 60 is outside 0-59"):
        validate_manifest({**base, "triggers": {"crons": ["60 * * * *"]}})
    with pytest.raises(ValueError, match="range 5-3 is reversed"):
        validate_manifest({**base, "triggers": {"crons": ["0 5-3 * * *"]}})
    with pytest.raises(ValueError, match="step 0 is outside"):
        validate_manifest({**base, "triggers": {"crons": ["*/0 * * * *"]}})
    # Schedules decode before any rule, and the list rules run after the
    # registry rule.
    no_command = {k: v for k, v in base.items() if k != "command"}
    with pytest.raises(ValueError, match="minute value 60"):
        validate_manifest(
            {**no_command, "entrypoints": ["cli"], "triggers": {"crons": ["60 * * * *"]}}
        )
    with pytest.raises(ValueError, match="cannot be combined"):
        validate_manifest(
            {
                **base,
                "entrypoints": ["storage"],
                "triggers": {"crons": ["0 3 * * *", "0 3 * * *"]},
            }
        )
    with pytest.raises(ValueError, match="is duplicated"):
        validate_manifest({**base, "triggers": {"crons": ["0 * * * *", "0  *  * * *"]}})
    media = {"works": ["book"], "lists": ["audio"]}
    for registry in ("storefront", "storage", "databaseAdapter"):
        with pytest.raises(ValueError, match="cannot be combined"):
            validate_manifest(
                {
                    **base,
                    "entrypoints": [registry],
                    "triggers": {"crons": ["0 0 * * *"]},
                    **({"media": media} if registry == "storefront" else {}),
                }
            )


def test_smoke_health_probe_covers_every_health_entrypoint() -> None:
    from bookclerk_plugin_sdk.sparse_workerd.smoke import _health_ifaces

    assert _health_ifaces(["cli", "metadata", "storefront"]) == [
        "ContentSource",
        "MetadataProvider",
    ]
    assert _health_ifaces(["remoteLibrary"]) == ["RemoteLibrary"]
    assert _health_ifaces(["cli"]) == []
    assert _health_ifaces([]) == []


def test_smoke_health_fails_when_not_ready() -> None:
    from bookclerk_plugin_sdk.sparse_workerd.smoke import _require_healthy

    ready = {"ok": True, "detail": ""}
    assert _require_healthy("MetadataProvider", ready) is ready
    with pytest.raises(RuntimeError, match="not ready: catalog down"):
        _require_healthy("MetadataProvider", {"ok": False, "detail": "catalog down"})
    with pytest.raises(RuntimeError, match="not ready: no detail"):
        _require_healthy("ContentSource", {"ok": False})


def test_smoke_health_codecs_cover_every_health_interface() -> None:
    from bookclerk_plugin_sdk import _wire
    from bookclerk_plugin_sdk.sparse_workerd.smoke import _HEALTH_INTERFACES, _health_codecs

    for _, iface in _HEALTH_INTERFACES:
        params, results = _health_codecs(iface)
        assert params is not None and results is not None
    assert _health_codecs("MetadataFiles") == (
        _wire._metadata_files_health_params_codec,
        _wire._metadata_files_health_results_codec,
    )
    assert _health_codecs("MediaDownloader") == (
        _wire._media_downloader_health_params_codec,
        _wire._media_downloader_health_results_codec,
    )
    assert _health_codecs("MetadataProvider") == (
        _wire._metadata_provider_health_params_codec,
        _wire._metadata_provider_health_results_codec,
    )
    with pytest.raises(ValueError, match="no health probe"):
        _health_codecs("Storage")


# Shared with the Rust and TypeScript checkers: every SDK must classify each
# logo the same way and give the same error text.
LOGO_CASES = json.loads((FIXTURES / "logo-cases.json").read_text(encoding="utf-8"))
COMPAT_DATES = json.loads((FIXTURES / "compat-date-cases.json").read_text(encoding="utf-8"))


def _plain_id(text: str) -> str:
    """Spell a case input as a test id that pytest accepts back on its command line.

    pytest escapes backslashes and non-ASCII characters in the ids it reports,
    and a node id written that way is not found again, so mutmut, which runs
    tests by node id, cannot select the case. Every other character is written
    as ``U+XXXX``.

    Args:
        text: The case's input.

    Returns:
        A printable-ASCII id without backslashes (``empty`` for ``""``).
    """
    if not text:
        return "empty"
    return "".join(c if " " <= c <= "~" and c != "\\" else f"U+{ord(c):04X}" for c in text)


@pytest.mark.parametrize("case", LOGO_CASES, ids=lambda c: _plain_id(c["input"]))
def test_validate_logo_matches_shared_cases(case: dict[str, str]) -> None:
    from bookclerk_plugin_sdk.tools import validate_logo

    if "error" in case:
        with pytest.raises(ValueError) as err:
            validate_logo(case["input"])
        assert str(err.value) == case["error"]
    else:
        kind = "remote" if "remote" in case else "embedded"
        assert validate_logo(case["input"]) == (kind, case[kind])


@pytest.mark.parametrize("date_text", COMPAT_DATES["valid"])
def test_compatibility_date_accepts_shared_valid(date_text: str) -> None:
    from bookclerk_plugin_sdk.tools import validate_author_compatibility_date

    validate_author_compatibility_date(date_text)


@pytest.mark.parametrize("date_text", COMPAT_DATES["invalid"], ids=_plain_id)
def test_compatibility_date_rejects_shared_invalid(date_text: str) -> None:
    from bookclerk_plugin_sdk.tools import validate_author_compatibility_date

    with pytest.raises(
        ValueError,
        match=r"^plugin\.toml: workerd\.compatibility_date must be a calendar YYYY-MM-DD$",
    ):
        validate_author_compatibility_date(date_text)


BINDING_SCAN_CASES = json.loads((FIXTURES / "binding-scan-cases.json").read_text(encoding="utf-8"))


@pytest.mark.parametrize("case", BINDING_SCAN_CASES["cases"], ids=lambda c: c["name"])
def test_binding_warnings_match_shared_cases(case: dict[str, Any]) -> None:
    """Calls and ``[bindings]`` rows are compared as the Rust checker does."""
    import tomllib

    from bookclerk_plugin_sdk._binding_scan import binding_warnings
    from bookclerk_plugin_sdk.tools import format_manifest, validate_manifest

    manifest = tomllib.loads(
        f"{MANIFEST_CASES['prelude']}{MANIFEST_CASES['top']}\n"
        f"{MANIFEST_CASES['base_tables']}\n{case['tables']}"
    )
    validate_manifest(manifest)
    assert binding_warnings(manifest, [("js", case["js"])]) == case["warnings"]
    assert binding_warnings(manifest, [("python", case["py"])]) == case["warnings"]
    formatted = tomllib.loads(format_manifest(manifest))
    assert formatted.get("bindings") == manifest.get("bindings")


THEME_CASES = json.loads((FIXTURES / "theme-cases.json").read_text(encoding="utf-8"))["cases"]


@pytest.mark.parametrize("case", THEME_CASES, ids=lambda c: c["name"])
def test_check_theme_matches_shared_cases(case: dict[str, Any]) -> None:
    import base64

    from bookclerk_plugin_sdk._theme import check_theme

    files = {name: base64.b64decode(text) for name, text in case.get("files", {}).items()}
    got = None
    try:
        check_theme(case["document"].encode(), case.get("plugin_name", "Test"), files.get)
    except ValueError as exc:
        got = str(exc)
    assert got == case["error"]


MANIFEST_CASES = json.loads((FIXTURES / "manifest-cases.json").read_text(encoding="utf-8"))


# The host refuses `decode_cases` too, with its TOML parser's own message.
@pytest.mark.parametrize(
    "case",
    MANIFEST_CASES["decode_cases"] + MANIFEST_CASES["cases"],
    ids=lambda c: c["name"],
)
def test_validate_manifest_matches_shared_cases(case: dict[str, Any]) -> None:
    import tomllib

    from bookclerk_plugin_sdk.tools import validate_manifest

    text = (
        MANIFEST_CASES["prelude"]
        + case.get("top", MANIFEST_CASES["top"])
        + "\n"
        + case.get("base_tables", MANIFEST_CASES["base_tables"])
        + "\n"
        + case.get("tables", "")
    )
    manifest = tomllib.loads(text)
    if case["error"] is None:
        validate_manifest(manifest)
    else:
        with pytest.raises(ValueError) as err:
            validate_manifest(manifest)
        assert str(err.value) == case["error"]


@pytest.mark.parametrize(
    ("row", "message"),
    [
        ('binding = "FILES"\nprefix = "private/"', "takes only a `binding` string"),
        ('binding = "FILES\\n"', "binding must be `[A-Z][A-Z0-9_]*`"),
    ],
    ids=["extra-key", "trailing-newline"],
)
def test_validate_manifest_refuses_bucket_rows_rust_refuses(row: str, message: str) -> None:
    """A row Rust refuses is refused here too, so ``fmt`` never rewrites it."""
    import tomllib

    from bookclerk_plugin_sdk.tools import validate_manifest

    text = (
        MANIFEST_CASES["prelude"]
        + MANIFEST_CASES["top"]
        + "\n"
        + MANIFEST_CASES["base_tables"]
        + "\n[[buckets]]\n"
        + row
        + "\n"
    )
    with pytest.raises(ValueError, match=message.replace("[", r"\[").replace("*", r"\*")):
        validate_manifest(tomllib.loads(text))


MAIN_MODULE_CASES = json.loads((FIXTURES / "main-module-cases.json").read_text(encoding="utf-8"))


@pytest.mark.parametrize("case", MAIN_MODULE_CASES, ids=lambda c: c["name"])
def test_check_main_module_source_matches_shared_cases(case: dict[str, Any]) -> None:
    from bookclerk_plugin_sdk.tools import check_main_module_source

    main = "index.js" if case["language"] == "js" else "main.py"
    args = (main, case["src"], case["entrypoints"], case["language"])
    if case["error"] is None:
        check_main_module_source(*args)
    else:
        with pytest.raises(ValueError) as err:
            check_main_module_source(*args)
        assert str(err.value) == case["error"]


def _python_workerd_plugin(tmp_path: Path) -> Path:
    staging = tmp_path / "plugin"
    staging.mkdir()
    shutil.copyfile(ECHO_PY / "plugin.toml", staging / "plugin.toml")
    return staging


def test_sync_embed_writes_the_sdk_package(tmp_path: Path) -> None:
    from bookclerk_plugin_sdk.tools import _sdk_workerd_embed_src

    staging = _python_workerd_plugin(tmp_path)
    pkg = staging / "modules" / "bookclerk_plugin_sdk"
    assert sync_embed(staging) == f"synced {pkg / 'workerd.py'}"
    assert (pkg / "workerd.py").read_bytes() == _sdk_workerd_embed_src().read_bytes()
    assert (pkg / "__init__.py").read_text(encoding="utf-8") == (
        '"""Bookclerk plugin SDK (vendored for workerd). Prefer .workerd."""\n'
    )
    assert sorted(p.name for p in pkg.iterdir()) == ["__init__.py", "workerd.py"]


def test_sync_embed_keeps_an_existing_init(tmp_path: Path) -> None:
    staging = _python_workerd_plugin(tmp_path)
    pkg = staging / "modules" / "bookclerk_plugin_sdk"
    pkg.mkdir(parents=True)
    (pkg / "__init__.py").write_text("# the author's own\n", encoding="utf-8")
    sync_embed(staging)
    assert (pkg / "__init__.py").read_text(encoding="utf-8") == "# the author's own\n"


def test_sync_embed_refuses_a_native_plugin(tmp_path: Path) -> None:
    staging = tmp_path / "plugin"
    shutil.copytree(FIXTURES / "valid-native", staging)
    with pytest.raises(ValueError) as err:
        sync_embed(staging)
    assert str(err.value) == 'sync-embed requires runtime = "workerd"'
    assert not (staging / "modules").exists()


def test_sync_embed_refuses_a_javascript_plugin(tmp_path: Path) -> None:
    staging = tmp_path / "plugin"
    shutil.copytree(FIXTURES / "valid-workerd", staging)
    with pytest.raises(ValueError) as err:
        sync_embed(staging)
    assert str(err.value) == (
        "sync-embed (Python SDK): main_module must end with .py (got 'index.js')"
    )
    assert not (staging / "modules" / "bookclerk_plugin_sdk").exists()


@pytest.mark.parametrize(
    ("sysname", "machine", "target"),
    [
        ("linux", "x86_64", "linux-x64-gnu"),
        ("linux", "AMD64", "linux-x64-gnu"),
        ("linux", "aarch64", "linux-arm64"),
        ("linux", "ARM64", "linux-arm64"),
        ("darwin", "arm64", "macos-arm64"),
        ("darwin", "aarch64", "macos-arm64"),
        ("darwin", "x86_64", "macos-x64"),
        ("darwin", "amd64", "macos-x64"),
        ("win32", "AMD64", "windows-x64"),
        ("win32", "x86_64", "windows-x64"),
        ("win32", "ARM64", "win32-arm64"),
        ("linux", "riscv64", "linux-riscv64"),
        ("freebsd14", "amd64", "freebsd14-amd64"),
        ("darwinish", "arm64", "darwinish-arm64"),
    ],
)
def test_host_target_names_each_platform(
    monkeypatch: pytest.MonkeyPatch, sysname: str, machine: str, target: str
) -> None:
    import platform
    import sys

    from bookclerk_plugin_sdk.tools import _host_target

    monkeypatch.setattr(sys, "platform", sysname)
    monkeypatch.setattr(platform, "machine", lambda: machine)
    assert _host_target() == target


def _copy_fixture(tmp_path: Path, name: str) -> Path:
    staging = tmp_path / name
    shutil.copytree(FIXTURES / name, staging)
    return staging


def _rewrite(path: Path, old: str, new: str) -> None:
    text = path.read_text(encoding="utf-8")
    assert old in text
    path.write_text(text.replace(old, new), encoding="utf-8")


def test_check_plugin_reports_every_entrypoint(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-workerd")
    _rewrite(staging / "plugin.toml", 'entrypoints = ["cli"]', 'entrypoints = ["cli", "storage"]')
    _rewrite(
        staging / "modules" / "index.js",
        "export class Cli",
        "export class Storage extends StorageEntrypoint {}\nexport class Cli",
    )
    assert (
        check_plugin(staging) == "ok id=echo_workerd_tools entrypoints=cli,storage runtime=workerd"
    )


def test_check_plugin_runs_the_author_model_check_on_js(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-workerd")
    _rewrite(staging / "modules" / "index.js", "export class Cli", "class Cli")
    with pytest.raises(ValueError) as err:
        check_plugin(staging)
    assert str(err.value) == (
        'index.js: entrypoints = ["cli"] requires `export class Cli extends CliEntrypoint`'
    )


def test_check_plugin_runs_the_author_model_check_on_mjs(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-workerd")
    _rewrite(staging / "plugin.toml", 'main_module = "index.js"', 'main_module = "index.mjs"')
    main = staging / "modules" / "index.mjs"
    (staging / "modules" / "index.js").rename(main)
    _rewrite(main, "export class Cli", "class Cli")
    with pytest.raises(ValueError) as err:
        check_plugin(staging)
    assert str(err.value).startswith('index.mjs: entrypoints = ["cli"] requires `export class')


def test_check_plugin_names_a_missing_modules_dir(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-workerd")
    shutil.rmtree(staging / "modules")
    with pytest.raises(FileNotFoundError) as err:
        check_plugin(staging)
    assert str(err.value) == f"workerd modules_dir missing: {staging / 'modules'}"


def test_check_plugin_names_a_missing_main_module(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-workerd")
    (staging / "modules" / "index.js").unlink()
    with pytest.raises(FileNotFoundError) as err:
        check_plugin(staging)
    assert str(err.value) == f"workerd main_module missing: {staging / 'modules' / 'index.js'}"


def test_check_plugin_names_a_missing_embedded_logo(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-logo-path")
    (staging / "assets" / "logo.png").unlink()
    with pytest.raises(FileNotFoundError) as err:
        check_plugin(staging)
    assert str(err.value) == f"embedded logo missing: {staging / 'assets' / 'logo.png'}"


def test_check_plugin_does_not_look_for_a_remote_logo(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-logo-url")
    assert check_plugin(staging).startswith("ok id=")


def test_check_plugin_native_binary_is_optional_by_default(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-native")
    assert check_plugin(staging) == "ok id=echo_tools entrypoints=cli runtime=native"


def test_check_plugin_require_binary_refuses_a_missing_command(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-native")
    (staging / ".require-binary").touch()
    with pytest.raises(FileNotFoundError) as err:
        check_plugin(staging)
    assert str(err.value) == f"native command not found: {staging / 'echo-tools'}"
    (staging / "echo-tools").touch()
    assert check_plugin(staging) == "ok id=echo_tools entrypoints=cli runtime=native"


def test_check_plugin_require_binary_resolves_an_absolute_command(tmp_path: Path) -> None:
    staging = _copy_fixture(tmp_path, "valid-native")
    binary = tmp_path / "elsewhere" / "echo-tools"
    _rewrite(
        staging / "plugin.toml", 'command = "./echo-tools"', f'command = "{binary.as_posix()}"'
    )
    (staging / ".require-binary").touch()
    with pytest.raises(FileNotFoundError) as err:
        check_plugin(staging)
    assert str(err.value) == f"native command not found: {binary}"
    binary.parent.mkdir()
    binary.touch()
    assert check_plugin(staging).startswith("ok id=echo_tools")


@pytest.mark.parametrize(
    ("host", "valid"),
    [
        ("api.example.com", True),
        ("*.Libro.fm.", True),
        ("*.bücher.example", True),
        ("*.", False),
        (" * ", False),
        ("api.example.com:443", False),
        ("https://api.example.com", False),
        ("a b.example", False),
        ("x%41.example", False),
        ("bad\u200e.example", False),
        ("a,b.example", False),
        ("a.example\uff0cb.example", False),
        ("xn--.b\u00fccher.example", False),
        ("xn--.example", False),
        ("xn--99999999.example", False),
        ("xn--bcher-kva.example", True),
        ("*.api.123", True),
    ],
    ids=[
        "exact",
        "wildcard-trailing-dot",
        "unicode-wildcard",
        "bare-wildcard-dot",
        "padded-star",
        "port",
        "scheme",
        "space",
        "percent",
        "disallowed-idna",
        "comma",
        "fullwidth-comma",
        "unicode-with-empty-punycode",
        "empty-punycode",
        "bad-punycode",
        "a-label",
        "numeric-last-label",
    ],
)
def test_own_user_agent_hosts_match_the_host_rules(host: str, valid: bool) -> None:
    from bookclerk_plugin_sdk.tools import _is_own_user_agent_host

    assert _is_own_user_agent_host(host) is valid


@pytest.mark.parametrize(
    ("own", "message"),
    [
        ("not a table", "capabilities.network.own_user_agent must be a table"),
        ({"hosts": [], "reason": "r"}, "hosts must list between 1 and 32 hosts"),
        ({"hosts": ["a.example"] * 33, "reason": "r"}, "hosts must list between 1 and 32 hosts"),
        ({"hosts": "a.example", "reason": "r"}, "hosts must list between 1 and 32 hosts"),
        ({"hosts": ["a.example"], "reason": None}, "reason must be one line"),
        ({"hosts": [7], "reason": "r"}, "hosts entry `7` is not a valid hostname"),
        ({"hosts": ["a.example"], "reason": "x" * 301}, "reason must be one line"),
        ({"hosts": ["a.example"], "reason": "two\nlines"}, "reason must be one line"),
        (
            {"hosts": ["a.example"], "reason": "r", "extra": True},
            "unknown field `extra`",
        ),
    ],
)
def test_own_user_agent_table_is_validated(own: Any, message: str) -> None:
    from bookclerk_plugin_sdk.tools import _validate_own_user_agent

    with pytest.raises(ValueError, match=message):
        _validate_own_user_agent({"mode": "outbound", "own_user_agent": own})


@pytest.mark.parametrize(
    ("runtime", "gpu", "message"),
    [
        ("workerd", {"reason": "r"}, 'needs runtime = "native"'),
        ("native", "yes", "capabilities.gpu must be a table"),
        ("native", {}, "reason must be one line"),
        ("native", {"reason": " "}, "reason must be one line"),
        ("native", {"reason": "two\nlines"}, "reason must be one line"),
        ("native", {"reason": "x" * 301}, "reason must be one line"),
        # The host does not trim U+001C, and refuses it as a control character.
        ("native", {"reason": "\x1cr"}, "reason must be one line"),
        ("native", {"reason": "r", "devices": ["/dev/sda"]}, "unknown field `devices`"),
    ],
)
def test_a_graphics_card_table_is_validated(runtime: str, gpu: Any, message: str) -> None:
    from bookclerk_plugin_sdk.tools import _validate_gpu

    with pytest.raises(ValueError, match=message):
        _validate_gpu({"runtime": runtime}, {"gpu": gpu})


def test_a_native_plugin_may_ask_for_a_graphics_card() -> None:
    from bookclerk_plugin_sdk.tools import _validate_gpu

    _validate_gpu({"runtime": "workerd"}, {})
    _validate_gpu({}, {"gpu": {"reason": "Runs the model on the card."}})
    _validate_gpu({"runtime": "native"}, {"gpu": {"reason": "Runs the model on the card."}})
    # The host trims U+0085 with the rest of Unicode's white space.
    _validate_gpu({"runtime": "native"}, {"gpu": {"reason": "\x85r\u3000"}})


def test_own_user_agent_needs_outbound_mode() -> None:
    from bookclerk_plugin_sdk.tools import _validate_own_user_agent

    _validate_own_user_agent({"mode": "outbound"})
    _validate_own_user_agent(
        {"mode": "outbound", "own_user_agent": {"hosts": ["a.example"], "reason": "App API."}}
    )
    with pytest.raises(ValueError, match='needs mode = "outbound"'):
        _validate_own_user_agent(
            {"mode": "deny", "own_user_agent": {"hosts": ["a.example"], "reason": "r"}}
        )


def test_own_user_agent_hosts_are_put_in_ascii_form() -> None:
    from bookclerk_plugin_sdk.sparse_workerd.config import own_user_agent_hosts_for

    assert own_user_agent_hosts_for(
        [" *.Bücher.example. ", "API.example.com", 7, "\u200e", ""]
    ) == ["*.xn--bcher-kva.example", "api.example.com"]
    # UTS 46 keeps `ß` (IDNA 2003 would map it to `ss`), as Node and the host do.
    assert own_user_agent_hosts_for(["*.Faß.de", "xn--.example"]) == ["*.xn--fa-hia.de"]
    # Case and compatibility forms map first, as the host's IDNA step does.
    assert own_user_agent_hosts_for(["*.FAẞ.de", "*.ｆａß.de", "*.ＥＸＡＭＰＬＥ．com"]) == [
        "*.xn--fa-hia.de",
        "*.xn--fa-hia.de",
        "*.example.com",
    ]
    # Characters UTS 46 ignores are dropped; a joiner outside a virama is refused.
    assert own_user_agent_hosts_for(["*.fa\u00adß.de", "x\ufe0fy.example", "a\u200db.example"]) == [
        "*.xn--fa-hia.de",
        "xy.example",
    ]


def test_format_manifest_writes_the_defaults_a_manifest_leaves_out():
    import tomllib

    rendered = format_manifest(
        {
            "api_version": 3,
            "id": "echo",
            "workerd": {
                "compatibility_date": "2026-08-01",
                "main_module": "index.js",
                "limits": {},
            },
            "modules": [{"name": "index.js"}],
            "events": {"consumers": [{"type": "book.added", "filter": {}}]},
            "cli": {"commands": [{"name": "greet", "args": [{"name": "who"}]}]},
            "oidc": {
                "clients": [
                    {
                        "client_id": "echo",
                        "callback_path": "/cb",
                        "origin_config_key": "origin",
                    }
                ]
            },
        }
    )
    parsed = tomllib.loads(rendered)
    assert parsed["runtime"] == "native"
    assert "args" not in parsed
    workerd = parsed["workerd"]
    assert "compatibility_flags" not in workerd
    assert "limits" not in workerd
    assert workerd["modules_dir"] == "modules"
    assert workerd["entrypoint"] == "default"
    assert parsed["modules"] == [{"name": "index.js", "type": "js"}]
    consumer = parsed["events"]["consumers"][0]
    assert consumer["schema_versions"] == [1]
    assert consumer["resource_class"] == "network"
    # The Rust formatter keeps an empty filter table (`Some({})`).
    assert consumer["filter"] == {}
    assert parsed["capabilities"]["network"] == {"mode": "deny"}
    assert parsed["cli"]["commands"][0]["args"][0]["kind"] == "string"
    client = parsed["oidc"]["clients"][0]
    assert client["public_client"] is True
    assert client["issue_refresh_token"] is True
    assert rendered.endswith("\n") and not rendered.endswith("\n\n")


def test_format_manifest_keeps_the_values_a_manifest_gives():
    import tomllib

    def limits_of(limits: dict[str, int]) -> dict[str, Any]:
        rendered = format_manifest(
            {
                "api_version": 3,
                "id": "echo",
                "runtime": "workerd",
                "args": ["--serve", "--quiet"],
                "workerd": {
                    "compatibility_date": "2026-08-01",
                    "compatibility_flags": ["nodejs_compat"],
                    "main_module": "index.js",
                    "limits": limits,
                },
                "events": {
                    "consumers": [
                        {
                            "type": "book.added",
                            "resource_class": "cpu",
                            "filter": {"source": "libro"},
                        }
                    ]
                },
                "oidc": {
                    "clients": [
                        {
                            "client_id": "echo",
                            "callback_path": "/cb",
                            "public_client": False,
                            "issue_refresh_token": False,
                            "origin_config_key": "origin",
                        }
                    ]
                },
            }
        )
        return tomllib.loads(rendered)

    parsed = limits_of({"subrequests": 5})
    assert parsed["args"] == ["--serve", "--quiet"]
    assert parsed["workerd"]["compatibility_flags"] == ["nodejs_compat"]
    assert parsed["workerd"]["limits"] == {"subrequests": 5}
    assert limits_of({"cpu_ms": 50})["workerd"]["limits"] == {"cpu_ms": 50}
    consumer = parsed["events"]["consumers"][0]
    assert consumer["resource_class"] == "cpu"
    assert consumer["filter"] == {"source": "libro"}
    client = parsed["oidc"]["clients"][0]
    assert client["public_client"] is False
    assert client["issue_refresh_token"] is False


def _echo_python_copy(tmp_path: Path, modules_dir: str | None) -> Path:
    """Copy the Python workerd example with its modules under ``modules_dir``.

    ``None`` leaves ``modules_dir`` out of the manifest, so the default applies.
    """
    plugin = tmp_path / "py"
    shutil.copytree(ECHO_PY, plugin)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    if modules_dir is None:
        toml = toml.replace('modules_dir = "modules"\n', "")
    else:
        toml = toml.replace('modules_dir = "modules"', f"modules_dir = {modules_dir!r}")
        (plugin / "modules").rename(plugin / modules_dir)
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    return plugin


@pytest.mark.parametrize("modules_dir", [None, "src"])
def test_package_python_workerd_vendors_the_sdk_under_its_modules(
    tmp_path: Path, modules_dir: str | None
) -> None:
    from bookclerk_plugin_sdk.tools import _sdk_workerd_embed_src

    plugin = _echo_python_copy(tmp_path, modules_dir)
    archive = package_plugin(plugin, tmp_path / "dist")
    assert archive.name == "bookclerk-plugin-echo_workerd_python-1.0.0-workerd.tar.gz"
    members = _members(archive)
    folder = modules_dir or "modules"
    assert members["./plugin.toml"][1] == (plugin / "plugin.toml").read_bytes()
    assert members[f"./{folder}/plugin.py"][1] == (plugin / folder / "plugin.py").read_bytes()
    assert members[f"./{folder}/bookclerk_plugin_sdk/__init__.py"][1] == (
        b'"""Bookclerk plugin SDK (vendored for workerd)."""\n'
    )
    assert (
        members[f"./{folder}/bookclerk_plugin_sdk/workerd.py"][1]
        == _sdk_workerd_embed_src().read_bytes()
    )


def test_package_python_workerd_replaces_an_authored_sdk_folder(tmp_path: Path) -> None:
    plugin = _echo_python_copy(tmp_path, None)
    (plugin / "modules" / "bookclerk_plugin_sdk").mkdir()
    (plugin / "modules" / "bookclerk_plugin_sdk" / "__init__.py").write_text(
        "stale\n", encoding="utf-8"
    )
    members = _members(package_plugin(plugin, tmp_path / "dist"))
    assert members["./modules/bookclerk_plugin_sdk/__init__.py"][1].startswith(b'"""Bookclerk')


def test_package_never_replaces_a_license_file_with_the_binary(tmp_path: Path) -> None:
    plugin = _native_plugin(tmp_path)
    manifest = plugin / "plugin.toml"
    toml = manifest.read_text(encoding="utf-8")
    command = next(line for line in toml.splitlines() if line.startswith("command = "))
    (plugin / "NOTICE").write_text("terms", encoding="utf-8")
    (plugin / "NOTICE").chmod(0o644)
    (plugin / "bin").mkdir(exist_ok=True)
    (plugin / "bin" / "NOTICE").write_text("#!/bin/sh\n", encoding="utf-8")
    manifest.write_text(toml.replace(command, 'command = "bin/NOTICE"'), encoding="utf-8")
    with pytest.raises(ValueError, match="rename the binary"):
        package_plugin(plugin, tmp_path / "dist")

    # One file that is both is packed once, and stays executable.
    manifest.write_text(toml.replace(command, 'command = "./NOTICE"'), encoding="utf-8")
    members = _members(package_plugin(plugin, tmp_path / "dist"))
    assert set(members) == {"./plugin.toml", "./NOTICE"}
    assert members["./NOTICE"][0] & 0o111 == 0o111


def _nothing_published(out: Path, secret: bytes) -> bool:
    """Whether ``out`` holds no archive, no checksums and no byte of ``secret``."""
    files = [path for path in out.rglob("*") if path.is_file()]
    return (
        not any(path.name.endswith(".tar.gz") for path in files)
        and not (out / "SHA256SUMS").exists()
        and not any(secret in path.read_bytes() for path in files)
    )


def test_package_keeps_nested_module_folders(tmp_path: Path) -> None:
    plugin = _echo_python_copy(tmp_path, "modules")
    nested = {
        "helpers/__init__.py": b"",
        "helpers/deep/er/table.py": b"TABLE = 1\n",
        "helpers/deep/table.py": b"TABLE = 2\n",
        "table.py": b"TABLE = 3\n",
    }
    for name, contents in nested.items():
        path = plugin / "modules" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(contents)
    members = _members(package_plugin(plugin, tmp_path / "dist"))
    packed = {
        name: contents
        for name, (_, contents) in members.items()
        if name.startswith("./modules/") and "/bookclerk_plugin_sdk/" not in name
    }
    assert packed == {
        f"./{path.relative_to(plugin)}": path.read_bytes()
        for path in (plugin / "modules").rglob("*")
        if path.is_file() and "bookclerk_plugin_sdk" not in path.parts
    }
    assert {f"./modules/{name}" for name in nested} <= set(packed)


@pytest.mark.parametrize("target", ["file", "folder", "dangling", "inside"])
def test_package_refuses_a_link_in_a_nested_module_folder(tmp_path: Path, target: str) -> None:
    plugin = _echo_python_copy(tmp_path, "modules")
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "secret.py").write_bytes(b"SECRET_OUTSIDE_BYTES")
    deep = plugin / "modules" / "helpers" / "deep"
    deep.mkdir(parents=True)
    (deep / "leak").symlink_to(
        {
            "file": outside / "secret.py",
            "folder": outside,
            "dangling": tmp_path / "missing",
            "inside": plugin / "modules" / "plugin.py",
        }[target]
    )
    out = tmp_path / "dist"
    with pytest.raises(ValueError, match="refusing symlink"):
        package_plugin(plugin, out)
    assert _nothing_published(out, b"SECRET_OUTSIDE_BYTES")


@pytest.mark.parametrize("modules_dir", ["modules", "src/modules"])
def test_package_refuses_a_linked_modules_folder(tmp_path: Path, modules_dir: str) -> None:
    plugin = _echo_python_copy(tmp_path, "modules")
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace("modules_dir = 'modules'", f"modules_dir = '{modules_dir}'")
    assert f"modules_dir = '{modules_dir}'" in toml
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    outside = tmp_path / "outside"
    (plugin / "modules").rename(outside)
    (outside / "secret.py").write_bytes(b"SECRET_OUTSIDE_BYTES")
    if modules_dir == "modules":
        (plugin / "modules").symlink_to(outside)
    else:
        # The link is a parent of the modules folder, not the folder itself.
        (tmp_path / "parent").mkdir()
        outside.rename(tmp_path / "parent" / "modules")
        (plugin / "src").symlink_to(tmp_path / "parent")
    out = tmp_path / "dist"
    with pytest.raises(ValueError, match="refusing symlink"):
        package_plugin(plugin, out)
    assert _nothing_published(out, b"SECRET_OUTSIDE_BYTES")


def test_package_refuses_a_module_that_is_no_file(tmp_path: Path) -> None:
    import os

    plugin = _echo_python_copy(tmp_path, "modules")
    (plugin / "modules" / "helpers").mkdir()
    os.mkfifo(plugin / "modules" / "helpers" / "pipe")
    out = tmp_path / "dist"
    with pytest.raises(ValueError, match="unsupported package source type"):
        package_plugin(plugin, out)
    assert _nothing_published(out, b"SECRET_OUTSIDE_BYTES")


@pytest.mark.parametrize("linked", ["assets/logo.png", "assets"])
def test_package_refuses_a_linked_logo(tmp_path: Path, linked: str) -> None:
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('runtime = "native"', 'logo = "assets/logo.png"\nruntime = "native"')
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "logo.png").write_bytes(b"SECRET_OUTSIDE_BYTES")
    (plugin / linked).parent.mkdir(exist_ok=True)
    (plugin / linked).symlink_to(outside if linked == "assets" else outside / "logo.png")
    out = tmp_path / "dist"
    with pytest.raises(ValueError, match="refusing symlink"):
        package_plugin(plugin, out)
    assert _nothing_published(out, b"SECRET_OUTSIDE_BYTES")


@pytest.mark.parametrize(
    ("command", "refusal"),
    [("bin/tool", "refusing symlink"), ("../outside/tool", r"must not contain '\.\.'")],
    ids=["linked-parent", "parent-directory"],
)
def test_package_refuses_a_native_command_outside_the_plugin(
    tmp_path: Path, command: str, refusal: str
) -> None:
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('command = "./echo-tools"', f'command = "{command}"')
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "tool").write_bytes(b"SECRET_OUTSIDE_BYTES")
    (plugin / "bin").symlink_to(outside)
    out = tmp_path / "dist"
    with pytest.raises(ValueError, match=refusal):
        package_plugin(plugin, out)
    assert _nothing_published(out, b"SECRET_OUTSIDE_BYTES")


@pytest.mark.parametrize("failure", ["link", "tar"])
def test_a_failed_package_keeps_the_archive_before_it(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, failure: str
) -> None:
    import subprocess

    plugin = _echo_python_copy(tmp_path, "modules")
    out = tmp_path / "dist"
    archive = package_plugin(plugin, out)
    before = {path.name: path.read_bytes() for path in out.iterdir() if path.is_file()}
    assert set(before) == {archive.name, "SHA256SUMS"}
    if failure == "link":
        (plugin / "modules" / "leak").symlink_to(tmp_path)
        refusal = pytest.raises(ValueError, match="refusing symlink")
    else:
        # A `tar` that stops after part of the archive.
        (tmp_path / "bin").mkdir()
        tar = tmp_path / "bin" / "tar"
        tar.write_text("#!/bin/sh\nprintf partial\nexit 2\n", encoding="utf-8")
        tar.chmod(0o755)
        monkeypatch.setenv("PATH", str(tmp_path / "bin"), prepend=":")
        refusal = pytest.raises(subprocess.CalledProcessError)
    with refusal:
        package_plugin(plugin, out)
    assert not list(out.glob(".packaging-attempt-*"))
    assert {path.name: path.read_bytes() for path in out.iterdir() if path.is_file()} == before


def test_package_treats_a_manifest_without_runtime_as_native(tmp_path: Path) -> None:
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    (plugin / "plugin.toml").write_text(toml.replace('runtime = "native"\n', ""), encoding="utf-8")
    members = _members(package_plugin(plugin, tmp_path / "dist"))
    assert set(members) == {"./plugin.toml", "./echo-tools"}


@pytest.mark.parametrize("logo", ["logo.png", "assets/img/logo.png"])
def test_package_copies_an_embedded_logo_at_any_depth(tmp_path: Path, logo: str) -> None:
    plugin = _native_plugin(tmp_path)
    toml = (plugin / "plugin.toml").read_text(encoding="utf-8")
    toml = toml.replace('runtime = "native"', f'logo = {logo!r}\nruntime = "native"')
    (plugin / "plugin.toml").write_text(toml, encoding="utf-8")
    (plugin / logo).parent.mkdir(parents=True, exist_ok=True)
    (plugin / logo).write_bytes(b"\x89PNG")
    members = _members(package_plugin(plugin, tmp_path / "dist"))
    assert members[f"./{logo}"][1] == b"\x89PNG"


def test_package_writes_the_archive_readable_but_not_executable(tmp_path: Path) -> None:
    import os

    umask = os.umask(0)
    os.umask(umask)
    archive = package_plugin(_native_plugin(tmp_path), tmp_path / "dist")
    assert archive.stat().st_mode & 0o777 == 0o644 & ~umask


def test_sockets_need_outbound_and_a_free_binding():
    from bookclerk_plugin_sdk.tools import validate_manifest

    base = {
        "api_version": 3,
        "id": "echo",
        "runtime": "native",
        "command": "./echo",
        "entrypoints": ["cli"],
        "capabilities": {"network": {"mode": "deny"}},
    }
    with pytest.raises(ValueError, match=r"\[sockets\] needs capabilities.network.mode"):
        validate_manifest({**base, "sockets": {}})
    outbound = {**base, "capabilities": {"network": {"mode": "outbound", "tcp": []}}}
    validate_manifest({**outbound, "sockets": {}})
    with pytest.raises(ValueError, match=r"\[sockets\]\[0\] binding must be"):
        validate_manifest({**outbound, "sockets": {"binding": "push"}})
    with pytest.raises(ValueError, match=r"\[kv_namespaces\]\[0\] binding collides"):
        validate_manifest({**outbound, "sockets": {}, "kv_namespaces": [{"binding": "SOCKETS"}]})
    with pytest.raises(ValueError, match=r"\[sockets\]\[0\] binding collides"):
        validate_manifest(
            {
                **outbound,
                "sockets": {"binding": "EVENTS"},
                "events": {"producers": [{"type": "echo_done"}]},
            }
        )
    with pytest.raises(ValueError, match=r"\[sockets\]\[0\] binding collides"):
        validate_manifest(
            {
                **outbound,
                "sockets": {"binding": "EVENTS"},
                "events": {"producers": [{"type": "echo_done", "binding": "CUSTOM"}]},
            }
        )


def test_sockets_types_and_format():
    manifest = {"id": "abs", "sockets": {"binding": "PUSH"}}
    props = {name: type_ for name, type_, _ in env_properties_for(manifest)}
    assert props["PUSH"] == "SocketsBinding"
    from bookclerk_plugin_sdk.tools import render_env_types

    stub = render_env_types(manifest)
    assert "from bookclerk_plugin_sdk.workerd import SocketsBinding" in stub
    assert "    PUSH: SocketsBinding" in stub
    with pytest.raises(ValueError, match="collides with a Bookclerk binding"):
        env_properties_for({"id": "x", "databases": [{"binding": "SOCKETS"}]})
    text = format_manifest(
        {
            "api_version": 3,
            "id": "echo",
            "runtime": "native",
            "command": "./echo",
            "entrypoints": ["cli"],
            "oauth": {},
            "sockets": {"binding": "PUSH"},
            "capabilities": {"network": {"mode": "outbound", "tcp": []}},
        }
    )
    assert '[oauth]\n\n[sockets]\nbinding = "PUSH"\n' in text


def test_acquire_rejects_fields_the_host_does_not_know() -> None:
    """``[acquire]`` refuses unknown keys, as the host's parser does."""
    from bookclerk_plugin_sdk.tools import validate_manifest

    base = {
        "api_version": 3,
        "id": "store",
        "runtime": "native",
        "command": "./store",
        "entrypoints": ["storefront"],
        "capabilities": {"network": {"mode": "deny"}},
        "media": {"works": ["book"], "lists": ["audio"], "fetches": ["audio"]},
    }
    validate_manifest({**base, "acquire": {}})
    validate_manifest({**base, "acquire": {"downloads_per_day": 100}})
    with pytest.raises(ValueError, match="unknown field `downloads_per_days`"):
        validate_manifest({**base, "acquire": {"downloads_per_days": 100}})
    for scalar in (False, 100, "fast", [1], date(1979, 5, 27)):
        with pytest.raises(ValueError, match=r"`\[acquire\]` must be a table"):
            validate_manifest({**base, "acquire": scalar})


_DECODE_BASE: dict[str, Any] = {
    "api_version": 3,
    "id": "echo",
    "version": "0.1.0",
    "runtime": "native",
    "command": "./echo",
    "entrypoints": ["cli"],
    "capabilities": {"network": {"mode": "deny"}},
}


@pytest.mark.parametrize(
    ("label", "extra", "needle"),
    [
        (
            "credentials enum",
            {"entrypoints": ["storefront"], "credentials": "bogus"},
            "`credentials` must be `shareable` or `single_keeper`",
        ),
        (
            "tcp port range",
            {
                "capabilities": {
                    "network": {
                        "mode": "outbound",
                        "tcp": [{"host": "example.com", "ports": [65536]}],
                    }
                }
            },
            "ports must be integers from 0 to 65535",
        ),
        (
            "tcp port bool",
            {
                "capabilities": {
                    "network": {
                        "mode": "outbound",
                        "tcp": [{"host": "example.com", "ports": [True]}],
                    }
                }
            },
            "ports must be integers from 0 to 65535",
        ),
        (
            "schema version range",
            {"events": {"consumers": [{"type": "book_added", "schema_versions": [-1]}]}},
            "schema_versions entries must be integers",
        ),
        (
            "bad cron before the registry rule",
            {"entrypoints": ["storage"], "triggers": {"crons": ["bad"]}},
            "5 fields",
        ),
        ("settings row shape", {"settings": [42]}, "row 0 must be a table"),
        ("settings list shape", {"settings": {"key": "x"}}, "must be an array of tables"),
        (
            "webhook encoding",
            {
                "settings": [{"key": "hook_key", "type": "secret"}],
                "webhooks": [
                    {
                        "name": "push",
                        "signature": {
                            "scheme": "hmac-sha256",
                            "header": "x-signature",
                            "secret_setting": "hook_key",
                            "encoding": "base64url",
                        },
                    }
                ],
            },
            "signature.encoding must be `hex` or `base64`",
        ),
    ],
)
def test_validate_refuses_what_the_host_cannot_decode(label: str, extra: dict, needle: str) -> None:
    """Values the host refuses while decoding are refused by ``check`` too."""
    from bookclerk_plugin_sdk.tools import validate_manifest

    with pytest.raises(ValueError, match=None) as err:
        validate_manifest({**_DECODE_BASE, **extra})
    assert needle in str(err.value), (label, str(err.value))


def test_secret_lookup_ignores_malformed_setting_keys() -> None:
    """A list-valued setting key reaches settings validation, not a ``TypeError``."""
    from bookclerk_plugin_sdk.tools import validate_manifest

    with pytest.raises(ValueError):
        validate_manifest({**_DECODE_BASE, "settings": [{"key": ["hook_key"], "type": "secret"}]})


def test_long_port_and_cidr_text_is_refused_as_a_grant_error() -> None:
    """Oversized digit runs are reported as bad grants, not int-conversion errors."""
    from bookclerk_plugin_sdk.tools import validate_manifest

    digits = "9" * 5000
    for network in (
        {
            "mode": "outbound",
            "tcp": [{"host": "example.com", "ports": [443]}],
            "address_cidrs": [f"10.0.0.0/{digits}"],
        },
    ):
        with pytest.raises(ValueError, match="invalid CIDR prefix"):
            validate_manifest({**_DECODE_BASE, "capabilities": {"network": network}})
    ok = {
        "mode": "outbound",
        "tcp": [{"host": "example.com", "ports": [443]}],
        "address_cidrs": ["10.0.0.0/0008"],
    }
    validate_manifest({**_DECODE_BASE, "capabilities": {"network": ok}})


def test_fmt_keeps_free_form_values_and_normalizes_crons() -> None:
    """Keys needing quotes, array-of-tables rows and cron spacing survive ``fmt``."""
    import tomllib

    text = format_manifest(
        {
            **_DECODE_BASE,
            "triggers": {"crons": ["0  3 * * MON"]},
            "vars": {"key\n": "v", "rows": [{"id": 1}, {"meta": {"x": 2}}]},
        }
    )
    assert 'crons = ["0 3 * * MON"]' in text
    back = tomllib.loads(text)
    assert back["vars"]["key\n"] == "v"
    assert back["vars"]["rows"] == [{"id": 1}, {"meta": {"x": 2}}]


def test_shape_rules_the_host_decodes() -> None:
    """Wrong-shaped webhooks, headers, prefixes, columns and vars are refused."""
    from bookclerk_plugin_sdk.tools import validate_manifest

    hook = {"name": "inbound", "signature": {"scheme": "none"}}
    cases = [
        ({"webhooks": {}}, "`webhooks` must be an array"),
        ({"webhooks": [{**hook, "headers": "x"}]}, "headers must be an array"),
        (
            {"webhooks": [{"name": "inbound", "signature": {"scheme": "none", "header": "x"}}]},
            "does not apply to",
        ),
        (
            {
                "webhooks": [
                    {
                        "name": "inbound",
                        "signature": {
                            "scheme": "hmac-sha256",
                            "header": "x-sig",
                            "secret_setting": "hook_key",
                            "algorithm": "sha1",
                        },
                    }
                ]
            },
            "signature.algorithm is not a field",
        ),
        (
            {
                "webhooks": [
                    {
                        "name": "inbound",
                        "signature": {
                            "scheme": "hmac-sha256",
                            "header": "x-sig",
                            "secret_setting": "hook_key",
                            "prefix": 123,
                        },
                    }
                ],
                "settings": [{"key": "hook_key", "label": "Key", "type": "secret"}],
                "secrets": {},
            },
            "prefix must be a string",
        ),
        (
            {"settings": [{"key": "rows", "label": "Rows", "type": "table", "columns": [42]}]},
            "column 1 must be a table",
        ),
        (
            {"settings": [{"key": "x", "label": "X", "type": "string", "columns": ""}]},
            "`columns` must be an array",
        ),
        (
            {"settings": [{"key": "x", "label": "X", "type": "string"}], "vars": []},
            "requires the `[vars]` binding",
        ),
    ]
    for extra, needle in cases:
        with pytest.raises(ValueError, match=re.escape(needle)):
            validate_manifest({**_DECODE_BASE, **extra})
    validate_manifest({**_DECODE_BASE, "webhooks": [], "vars": {}})
    validate_manifest(
        {
            **_DECODE_BASE,
            "settings": [{"key": "x", "label": "X", "type": "string"}],
            "vars": {},
        }
    )


def test_wildcard_suffix_is_trimmed_like_the_host() -> None:
    """``*. example.com`` normalizes to ``*.example.com`` as the host does."""
    from bookclerk_plugin_sdk.tools import validate_manifest

    network = {"mode": "outbound", "tcp": [{"host": "*. example.com", "ports": [443]}]}
    validate_manifest({**_DECODE_BASE, "capabilities": {"network": network}})


# Exact reads (#1388): floats in integer fields and nanosecond date-times.

EXACT_BASE = (
    'api_version = 3\nid = "exact"\nruntime = "native"\ncommand = "./x"\nentrypoints = ["cli"]\n'
)


@pytest.mark.parametrize(
    ("tables", "where"),
    [
        (
            '[[events.consumers]]\ntype = "book_acquired"\nschema_versions = [1.0]\n',
            "`events.consumers[0].schema_versions[0]`",
        ),
        ('[[capabilities.network.tcp]]\nhost = "a.example"\nports = [993.0]\n', "`capabilities"),
    ],
    ids=["schema-version", "tcp-port"],
)
def test_read_manifest_refuses_floats_in_integer_fields(tables: str, where: str) -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text

    with pytest.raises(ValueError, match="must be an integer, not a float") as err:
        read_manifest_text(EXACT_BASE + tables)
    assert where in str(err.value)


@pytest.mark.parametrize(
    "tables",
    [
        "[vars]\nratio = 1.5\n",
        '[[events.consumers]]\ntype = "book_acquired"\n[events.consumers.filter]\nmin = 2.5\n',
        '[[settings]]\nkey = "x"\nlabel = "X"\nkind = "string"\ndefault = 1.5\n',
    ],
    ids=["vars", "filter", "setting-default"],
)
def test_read_manifest_keeps_free_form_floats(tables: str) -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text

    read_manifest_text(EXACT_BASE + tables)


def test_read_manifest_keeps_floats_in_ignored_keys() -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text

    read_manifest_text(EXACT_BASE + "[cli]\nextra = 1.5\n")


@pytest.mark.parametrize(
    ("tables", "message"),
    [
        ("[vars]\nn = 9223372036854775808\n", "`vars.n` is outside the signed 64-bit"),
        ("[vars]\nn = -9223372036854775809\n", "outside the signed 64-bit"),
        (
            '[[events.consumers]]\ntype = "book_acquired"\nfilter = { n = 18446744073709551616 }\n',
            "`events.consumers[0].filter.n` is outside the 64-bit",
        ),
        (
            '[[events.consumers]]\ntype = "book_acquired"\nmax_retries = 9007199254740993\n',
            "`events.consumers[0].max_retries` must be between 0 and 4294967295",
        ),
        (
            '[[capabilities.network.tcp]]\nhost = "a.example"\nports = [70000]\n',
            "`capabilities.network.tcp[0].ports[0]` must be between 0 and 65535",
        ),
    ],
    ids=["vars-high", "vars-low", "filter-high", "u32-field", "u16-field"],
)
def test_read_manifest_refuses_integers_the_host_cannot_hold(tables: str, message: str) -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text

    with pytest.raises(ValueError, match=re.escape(message)):
        read_manifest_text(EXACT_BASE + tables)


def test_read_manifest_keeps_filter_integers_up_to_u64() -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text

    read_manifest_text(
        EXACT_BASE
        + '[[events.consumers]]\ntype = "book_acquired"\nfilter = { n = 18446744073709551615 }\n'
    )


@pytest.mark.parametrize(
    ("value", "ok"),
    [
        ("9223372036854775807", True),
        ("9223372036854775808", False),
        ("18446744073709551615", False),
    ],
)
def test_integer_setting_default_fits_signed_64_bits(value: str, ok: bool) -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text
    from bookclerk_plugin_sdk.tools import validate_manifest

    view, _ = read_manifest_text(
        EXACT_BASE
        + f'[vars]\n[[settings]]\nkey = "n"\nlabel = "N"\ntype = "integer"\ndefault = {value}\n'
    )
    if ok:
        validate_manifest(view)
    else:
        with pytest.raises(ValueError, match="must be an integer"):
            validate_manifest(view)


def test_read_manifest_keeps_thousands_of_date_times() -> None:
    from bookclerk_plugin_sdk._toml_exact import read_manifest_text

    lines = ["[vars]"]
    for i in range(9500):
        lines.append(f"d{i} = " + (f"1979-05-27T07:32:{i % 60:02d}Z" if i % 2 else "07:32:00.5"))
    _, exact = read_manifest_text(EXACT_BASE + "\n".join(lines) + "\n")
    assert exact["vars"]["d9499"].text == "1979-05-27T07:32:19Z"
    assert exact["vars"]["d9498"].text == "07:32:00.5"


def test_swap_datetimes_skips_strings_comments_and_keys() -> None:
    from bookclerk_plugin_sdk._toml_exact import swap_datetimes

    text, tokens = swap_datetimes(
        'a = "12:00:00.5" # 12:00:00.5\n2024-01-01 = 1979-05-27\n[t]\n'
        "x = [07:00:00, { y = 1979-05-27 07:32:00Z }]\n"
        "s = '''it''s 01:02:03'''\n"
    )
    assert tokens == ["1979-05-27", "07:00:00", "1979-05-27 07:32:00Z"]
    assert text.startswith('a = "12:00:00.5" # 12:00:00.5\n2024-01-01 = 1000-01-01\n')
    assert "it''s 01:02:03" in text


@pytest.mark.parametrize(
    ("token", "want"),
    [
        ("12:00:00.123456789123", "12:00:00.123456789"),
        ("12:00:00.000", "12:00:00.0"),
        ("12:00", "12:00"),
        ("1979-05-27 07:32:00.50z", "1979-05-27T07:32:00.5Z"),
        ("1979-05-27T07:32:00-00:00", "1979-05-27T07:32:00+00:00"),
        ("1979-05-27t07:32:00-07:00", "1979-05-27T07:32:00-07:00"),
    ],
)
def test_canonical_datetime_matches_the_host(token: str, want: str) -> None:
    from bookclerk_plugin_sdk._toml_exact import canonical_datetime

    assert canonical_datetime(token) == want


def test_metadata_table_and_its_call_units_must_be_tables():
    from bookclerk_plugin_sdk.tools import validate_manifest

    base = {
        "api_version": 3,
        "id": "lookup",
        "runtime": "native",
        "command": "./lookup",
        "entrypoints": ["metadata", "storefront"],
        "capabilities": {"network": {"mode": "deny"}},
        "vars": {},
        "media": {"works": ["book"], "lists": ["ebook"]},
        "settings": [{"key": "lookup_account", "type": "account", "label": "Account"}],
    }
    budget = {"account": "lookup", "units_per_day": 5000}
    validate_manifest({**base, "metadata": {**budget, "call_units": {"search": 3}}})
    with pytest.raises(ValueError, match=r"`\[metadata\].account` must be `lookup`"):
        validate_manifest({**base, "metadata": {"account": "patron"}})
    with pytest.raises(ValueError, match=r"`\[metadata\]` must be a table"):
        validate_manifest({**base, "metadata": "lookup"})
    with pytest.raises(ValueError, match=r"`\[metadata.call_units\]` must be a table"):
        validate_manifest({**base, "metadata": {**budget, "call_units": 3}})


def test_an_account_value_is_an_account_id_without_control_characters():
    from bookclerk_plugin_sdk.tools import _setting_value_error

    entry = {"key": "lookup_account", "type": "account"}
    assert _setting_value_error(entry, "") is None
    assert _setting_value_error(entry, "hardcover-42") is None
    assert (
        _setting_value_error(entry, 42) == "setting `lookup_account` must be an account id string"
    )
    for bad in ("line\nbreak", "x" * 5000):
        err = _setting_value_error(entry, bad)
        assert err is not None and "must name an account" in err


def test_two_plugins_never_share_a_host_variable() -> None:
    s3 = host_env_variable("s3", "AWS_SECRET_ACCESS_KEY")
    assert s3 == "BOOKCLERK_PLUGIN_S3__AWS_SECRET_ACCESS_KEY"
    assert s3 != host_env_variable("s3_aws", "SECRET_ACCESS_KEY")


def test_protected_names_stay_protected_in_moved_user_folders():
    from bookclerk_plugin_sdk.tools import is_valid_host_file_path

    for path in ("xdg-config/gh/hosts.yml", "xdg-data/keyrings", "xdg-cache/Google/Chrome/x"):
        assert not is_valid_host_file_path(path), path
    for path in ("xdg-config", "xdg-config/rclone", "xdg-data/gh", "xdg-documents/gh"):
        assert is_valid_host_file_path(path), path
