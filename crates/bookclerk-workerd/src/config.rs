//! Generate a real workerd Cap'n Proto config for one plugin isolate.

use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use bookclerk_plugin_abi::{Entrypoint, PluginDescribe};
use bookclerk_plugin_manifest::{
    apply_author_compatibility_date, manifest_needs_python, module_load_key,
    validate_author_compatibility_flags, with_python_runtime_hosts, workerd_module_is_embedded,
    EffectiveWorkerdLimits, NetworkMode, PluginManifest,
};

use crate::egress::EgressProxy;
use crate::pin::BUNDLED_WORKERD_COMPAT_DATE;

/// Require a relative manifest path (`modules_dir`, `main_module`).
///
/// Multiple normal components are valid (`dist/modules`, `nested/main.js`).
/// A `..` sequence inside a filename (`edition..2.js`) is not traversal.
/// Parent, root, prefix, absolute, empty, and NUL paths are rejected.
/// Containment is still `canonicalize` + `starts_with` at the join site.
fn require_relative_manifest_path<'a>(label: &str, value: &'a str) -> Result<&'a str> {
    if value.is_empty() || value.contains('\0') {
        bail!("{label} is empty or contains NUL");
    }
    let path = Path::new(value);
    if path.is_absolute() {
        bail!("{label} must be a relative path: {value}");
    }
    let mut saw_normal = false;
    for comp in path.components() {
        match comp {
            Component::Normal(name) => {
                let s = name
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("{label} is not valid UTF-8: {value}"))?;
                if s.is_empty() || s == "." || s == ".." {
                    bail!("{label} must not contain parent or empty components: {value}");
                }
                saw_normal = true;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("{label} must not contain parent or root components: {value}");
            }
        }
    }
    if !saw_normal {
        bail!("{label} is empty: {value}");
    }
    Ok(value)
}

/// Require one relative filename (no separators). `edition..2.js` is allowed.
fn require_single_path_component<'a>(label: &str, value: &'a str) -> Result<&'a str> {
    let value = require_relative_manifest_path(label, value)?;
    let mut normals = Path::new(value).components().filter_map(|c| match c {
        Component::Normal(s) => Some(s),
        Component::CurDir => None,
        _ => None,
    });
    match (normals.next(), normals.next()) {
        (Some(name), None) => name
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("{label} is not valid UTF-8: {value}")),
        _ => bail!("{label} must be a single path component: {value}"),
    }
}

/// Refuse an existing symlink at `path`. A missing final component is allowed.
fn refuse_symlink_component(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            bail!("refusing symlink in path: {}", path.display());
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("stat {}", path.display())),
    }
}

/// Join `root` / `rel` and require the result stays under `root`.
///
/// Requires `root` to already exist and canonicalize. For missing leaves,
/// canonicalizes the nearest existing parent and rejoins the suffix — never
/// returns a raw path that skipped canonicalize + `starts_with`.
#[cfg(test)]
fn join_under(root: &Path, rel: impl AsRef<Path>) -> Result<PathBuf> {
    let rel = rel.as_ref();
    if rel.is_absolute() {
        bail!(
            "refusing absolute path under {}: {}",
            root.display(),
            rel.display()
        );
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => {
                bail!(
                    "refusing path traversal under {}: {}",
                    root.display(),
                    rel.display()
                );
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!(
                    "refusing rooted path under {}: {}",
                    root.display(),
                    rel.display()
                );
            }
        }
    }
    let root_norm = bookclerk_sandbox::canonicalize(root)
        .with_context(|| format!("canonicalize root {}", root.display()))?;
    let mut out = root_norm.clone();
    for comp in rel.components() {
        if let Component::Normal(name) = comp {
            out.push(name);
        }
    }
    require_under(&root_norm, &out)
}

/// Returns `path` when it stays under `root` after canonicalize + `starts_with`.
///
/// Missing leaves: canonicalize the nearest existing parent and rejoin. Existing
/// dangling symlinks are refused. No raw-path fallback.
fn require_under(root: &Path, path: &Path) -> Result<PathBuf> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("refusing path with '..': {}", path.display());
    }
    let root_norm = bookclerk_sandbox::canonicalize(root)
        .with_context(|| format!("canonicalize root {}", root.display()))?;
    // Lexical under-root barrier *before* canonicalize/symlink_metadata sinks.
    // Compare against both the caller root and its canonical form: Windows
    // canonicalize rewrites `C:\Users\RUNNER~1\...` to `\\?\C:\Users\runneradmin\...`,
    // so a same-form `starts_with(root)` still holds when the canonical form does not.
    let lexical = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root_norm.join(path)
    };
    #[cfg(not(windows))]
    if !lexical.starts_with(&root_norm) && !lexical.starts_with(root) {
        // Unix paths share one prefix form; a miss here is a real escape.
        // Windows 8.3 / verbatim prefixes disagree until canonicalize, so this
        // early reject is unix-only. The canonical `starts_with` below still
        // applies on every platform.
        bail!(
            "path {} escapes root {}",
            lexical.display(),
            root_norm.display()
        );
    }
    let path_norm = match bookclerk_sandbox::canonicalize(&lexical) {
        Ok(c) => c,
        Err(err) => {
            match fs::symlink_metadata(&lexical) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    bail!(
                        "refusing dangling or unresolvable symlink {}: {err}",
                        lexical.display()
                    );
                }
                Ok(_) => {
                    bail!(
                        "could not canonicalize existing path {}: {err}",
                        lexical.display()
                    );
                }
                Err(meta_err) if meta_err.kind() != std::io::ErrorKind::NotFound => {
                    bail!("could not stat path {}: {meta_err}", lexical.display());
                }
                Err(_) => {}
            }
            let mut suffix = Vec::new();
            let mut cursor = lexical.clone();
            loop {
                // Keep walking only while the cursor stays under the caller root
                // or its canonical form. Windows short-name temps fail the
                // canonical comparison until an ancestor is canonicalized, so
                // the early reject is unix-only.
                #[cfg(not(windows))]
                if !cursor.starts_with(&root_norm) && !cursor.starts_with(root) {
                    bail!(
                        "path {} escapes root {}",
                        cursor.display(),
                        root_norm.display()
                    );
                }
                match bookclerk_sandbox::canonicalize(&cursor) {
                    Ok(canon) => {
                        let mut out = canon;
                        for part in suffix.iter().rev() {
                            out.push(part);
                        }
                        break out;
                    }
                    Err(canon_err) => {
                        match fs::symlink_metadata(&cursor) {
                            Ok(meta) if meta.file_type().is_symlink() => {
                                bail!(
                                    "refusing dangling or unresolvable symlink {}: {canon_err}",
                                    cursor.display()
                                );
                            }
                            Ok(_) => {
                                bail!(
                                    "could not canonicalize path {}: {canon_err}",
                                    cursor.display()
                                );
                            }
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                                bail!("could not stat path {}: {e}", cursor.display());
                            }
                            Err(_) => {}
                        }
                        let name = cursor
                            .file_name()
                            .ok_or_else(|| {
                                anyhow::anyhow!("path has no file name: {}", path.display())
                            })?
                            .to_os_string();
                        suffix.push(name);
                        match cursor.parent() {
                            Some(parent) if !parent.as_os_str().is_empty() => {
                                cursor = parent.to_path_buf();
                            }
                            _ => {
                                bail!(
                                    "could not canonicalize path {} under {}: {canon_err}",
                                    path.display(),
                                    root.display()
                                );
                            }
                        }
                    }
                }
            }
        }
    };
    if !path_norm.starts_with(&root_norm) {
        bail!(
            "path {} escapes root {}",
            path_norm.display(),
            root_norm.display()
        );
    }
    Ok(path_norm)
}

/// Create `root` / `rel` as a directory, then return its canonical path under `root`.
///
/// Performs `create_dir_all`, canonicalize, and `starts_with` in this function so
/// Default Setup path-injection queries can barrier the same value used at the
/// filesystem sink.
fn ensure_dir_under(root: &Path, rel: impl AsRef<Path>) -> Result<PathBuf> {
    let rel = rel.as_ref();
    let root_norm = bookclerk_sandbox::canonicalize(root)
        .with_context(|| format!("canonicalize root {}", root.display()))?;
    let mut out = root_norm.clone();
    for comp in rel.components() {
        match comp {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!(
                    "refusing unsafe dir under {}: {}",
                    root.display(),
                    rel.display()
                );
            }
        }
    }
    fs::create_dir_all(&out).with_context(|| format!("create {}", out.display()))?;
    let canon = bookclerk_sandbox::canonicalize(&out)
        .with_context(|| format!("canonicalize {}", out.display()))?;
    if !canon.starts_with(&root_norm) {
        bail!(
            "path {} escapes root {}",
            canon.display(),
            root_norm.display()
        );
    }
    Ok(canon)
}

/// Write `contents` to `root` / `name` (single component) after canonicalize + `starts_with`.
///
/// Creates parent directories and the file (if missing) so canonicalize succeeds,
/// then writes through the canonical path in this function (sink + barrier colocated).
fn write_file_under(root: &Path, name: &str, contents: impl AsRef<[u8]>) -> Result<PathBuf> {
    let name = require_single_path_component("file name", name)?;
    let root_norm = bookclerk_sandbox::canonicalize(root)
        .with_context(|| format!("canonicalize root {}", root.display()))?;
    let out = root_norm.join(name);
    if !out.starts_with(&root_norm) {
        bail!(
            "path {} escapes root {}",
            out.display(),
            root_norm.display()
        );
    }
    refuse_symlink_component(&out)?;
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    if !out.exists() {
        fs::File::create(&out).with_context(|| format!("create {}", out.display()))?;
    }
    let canon = bookclerk_sandbox::canonicalize(&out)
        .with_context(|| format!("canonicalize {}", out.display()))?;
    if !canon.starts_with(&root_norm) {
        bail!(
            "path {} escapes root {}",
            canon.display(),
            root_norm.display()
        );
    }
    fs::write(&canon, contents).with_context(|| format!("write {}", canon.display()))?;
    Ok(canon)
}

/// Create `root` / `rel` (and parents). Used by tests writing under TempDir.
#[cfg(test)]
fn create_dir_under(root: &Path, rel: impl AsRef<Path>) -> PathBuf {
    ensure_dir_under(root, rel).expect("under root")
}

/// Write `contents` to `root` / `rel`. Used by tests writing under TempDir.
#[cfg(test)]
fn write_under(root: &Path, rel: impl AsRef<Path>, contents: impl AsRef<[u8]>) {
    let rel = rel.as_ref();
    let comps: Vec<_> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    match comps.as_slice() {
        [name] => {
            write_file_under(root, name, contents).expect("write");
        }
        _ => {
            let path = join_under(root, rel).expect("under root");
            if let Some(parent) = path.parent() {
                if parent != root {
                    fs::create_dir_all(parent).expect("mkdir parent");
                }
            }
            // Re-barrier after parent create for multi-segment test helpers.
            let path = require_under(root, &path).expect("under root");
            fs::write(&path, contents).expect("write");
        }
    }
}

/// Read a path that must stay under `root` (tests).
#[cfg(test)]
fn read_under(root: &Path, path: &Path) -> String {
    let path = require_under(root, path).expect("under root");
    fs::read_to_string(&path).expect("read")
}

/// Clone a TempDir / session path for test filesystem access.
///
/// Session dirs often live under `$TMPDIR`, not the plugin root, so
/// [`require_under`] against the plugin path cannot apply.
#[cfg(test)]
fn test_fs_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// Host↔isolate RPC bridge script materialized into the workerd state dir.
const BRIDGE_JS: &str = include_str!("../bridge/bridge.js");
/// Isolate-side egress proxy that enforces the operator domain grant.
const EGRESS_JS: &str = include_str!("../bridge/egress.js");
/// Incoming CONNECT (`connect()` via `globalOutbound`) is experimental-gated
/// in workerd (workerd#6059). Only the egress worker needs this flag.
///
/// The `$experimental` annotation also requires [`WORKERD_SERVE_EXPERIMENTAL`]
/// on `workerd serve`; the compat flag alone is not enough.
const EGRESS_COMPAT_FLAGS: &str = r#"compatibilityFlags = ["experimental"],"#;
/// `workerd serve` flag that unlocks `$experimental` compatibility flags.
///
/// Required so the egress worker can export a `connect()` handler. Author
/// isolates do not receive this compat flag unless their own manifest lists it.
pub const WORKERD_SERVE_EXPERIMENTAL: &str = "--experimental";
/// Stub `host` module injected so guest JS can call host RPCs inside the isolate.
/// Injected as `@bookclerk/plugin-sdk/workerd`; `@bookclerk/plugin-sdk`
/// re-exports it ([`sdk_js_modules`]).
///
/// The minified build: V8 keeps the source of every module an isolate
/// loads, so the readable one costs each plugin process megabytes.
const SDK_WORKERD_JS: &str =
    include_str!("../../../packages/plugin-sdk/embed/bookclerk_plugin.min.js");
/// Injected as `bookclerk_plugin_sdk/workerd.py`.
const SDK_WORKERD_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/workerd.py");
/// Injected as `bookclerk_plugin_sdk/db_value.py` (imported by `workerd.py`).
const SDK_DB_VALUE_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/db_value.py");
/// Injected as `bookclerk_plugin_sdk/_abi.py` (generated product constants).
const SDK_PRODUCT_ABI_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/_abi.py");
/// Injected as `bookclerk_plugin_sdk/_capnp.py` (Cap'n Proto reader and
/// builder, imported by `db_value.py` and `_wire.py`).
const SDK_CAPNP_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/_capnp.py");
/// Injected as `bookclerk_plugin_sdk/_wire.py` (generated ABI codecs,
/// imported by `db_value.py`). Compiled only when an isolate imports
/// `db_value`, so a guest without a database binding does not pay for it.
const SDK_WIRE_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/_wire.py");
/// Injected as `bookclerk_plugin_sdk/guest_sql.py` (imported by `db_value.py`).
const SDK_GUEST_SQL_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/guest_sql.py");
/// Injected as `bookclerk_plugin_sdk/limits.py` (imported by `workerd.py` and `db_value.py`).
const SDK_LIMITS_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/limits.py");
/// Injected as `bookclerk_plugin_sdk/plugin_migration.py` (imported by
/// `workerd.py` when the adapter asks for a binding's migrations).
const SDK_PLUGIN_MIGRATION_PY: &str = include_str!(
    "../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/plugin_migration.py"
);
/// Injected as `bookclerk_plugin_sdk/scan_page.py` (the storefront paging
/// helper authors import directly).
const SDK_SCAN_PAGE_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/scan_page.py");
/// Injected as `bookclerk_plugin_sdk/object_store.py` (the object-store
/// destination and queue change-feed helpers authors import directly).
const SDK_OBJECT_STORE_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/object_store.py");
/// Injected as `bookclerk_plugin_sdk/tcp.py` (the TCP `connect()` with a
/// working `start_tls()` that authors import directly).
const SDK_TCP_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/tcp.py");
/// Injected as `bookclerk_plugin_sdk/fetch_stream.py` (streamed `fetchTitle`
/// bodies, which `workerd.py` imports and authors import directly).
const SDK_FETCH_STREAM_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/fetch_stream.py");
/// Injected as `bookclerk_plugin_sdk/storefront.py` (the storefront record
/// helpers authors import directly).
const SDK_STOREFRONT_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/storefront.py");
/// Injected as `bookclerk_plugin_sdk/html_tree.py` (the store-page HTML
/// reader authors import directly).
const SDK_HTML_TREE_PY: &str =
    include_str!("../../../packages/plugin-sdk-python/src/bookclerk_plugin_sdk/html_tree.py");
/// First-party adapter isolate: owns GRANTED / BRIDGE_TOKEN (author `PLUGIN`).
const ADAPTER_JS: &str = r#"import { wrapPluginFromBinding } from "@bookclerk/plugin-sdk/workerd";
export default wrapPluginFromBinding();
"#;
/// Generated native-behind-workerd adapter: control plane only (`describe`
/// merge, `open` policy, `shutdown`) against `PLUGIN_DESCRIBE`; no author
/// isolate and no data-plane binding — the launcher forwards entrypoint calls
/// to the native guest as typed Cap'n Proto.
const NATIVE_ADAPTER_JS: &str = r#"import { wrapPluginFromNative } from "@bookclerk/plugin-sdk/workerd";
export default wrapPluginFromNative();
"#;
/// Sparse `bookclerk_plugin_sdk/__init__.py` pointing authors at the workerd guest SDK.
const SDK_PY_INIT: &str = concat!(
    "\"\"\"Bookclerk plugin SDK (workerd isolate).\n\n",
    "Use: from bookclerk_plugin_sdk.workerd import BookclerkEntrypoint, js\n\n",
    "Native guests use Rust serve() / PluginWorker instead.\n",
    "\"\"\"\n"
);

/// Package import names authors use for the workerd `BookclerkEntrypoint` SDK.
///
/// The first names the module itself, every other one a re-export of it.
pub const SDK_JS_MODULE_NAMES: &[&str] =
    &["@bookclerk/plugin-sdk/workerd", "@bookclerk/plugin-sdk"];

/// Writes the JS SDK under `bookclerk_dir` and answers its config entries,
/// `(module name, entry)`, one per name in [`SDK_JS_MODULE_NAMES`].
///
/// The SDK is embedded once. The other names re-export it, so an isolate
/// parses and keeps one copy, and a class imported by either name is the
/// same class.
///
/// # Errors
///
/// Returns an error when a module file cannot be written.
fn sdk_js_modules(bookclerk_dir: &Path) -> Result<Vec<(&'static str, String)>> {
    /// File of the SDK itself.
    const SDK_FILE: &str = "sdk-workerd.js";
    /// File that re-exports it.
    const ALIAS_FILE: &str = "sdk-alias.js";
    let Some((sdk, aliases)) = SDK_JS_MODULE_NAMES.split_first() else {
        return Ok(Vec::new());
    };
    write_file_under(bookclerk_dir, SDK_FILE, SDK_WORKERD_JS)?;
    write_file_under(
        bookclerk_dir,
        ALIAS_FILE,
        &format!("export * from \"{sdk}\";\n"),
    )?;
    let entry = |name: &'static str, file: &str| {
        (
            name,
            format!(
                r#"(name = "{}", esModule = embed ".bookclerk/{file}")"#,
                escape_capnp(name)
            ),
        )
    };
    Ok(std::iter::once(entry(sdk, SDK_FILE))
        .chain(aliases.iter().map(|alias| entry(alias, ALIAS_FILE)))
        .collect())
}

/// Python package path for `from bookclerk_plugin_sdk.workerd import …`.
pub const SDK_PY_WORKERD_MODULE: &str = "bookclerk_plugin_sdk/workerd.py";
/// Python module path for typed SQL value / execute codec helpers.
pub const SDK_PY_DB_VALUE_MODULE: &str = "bookclerk_plugin_sdk/db_value.py";
/// Python module path for the generated product ABI constants.
pub const SDK_PY_PRODUCT_ABI_MODULE: &str = "bookclerk_plugin_sdk/_abi.py";
/// Python module path for the Cap'n Proto reader and builder.
pub const SDK_PY_CAPNP_MODULE: &str = "bookclerk_plugin_sdk/_capnp.py";
/// Python module path for the generated ABI codecs.
pub const SDK_PY_WIRE_MODULE: &str = "bookclerk_plugin_sdk/_wire.py";
/// Python module path for guest-side SQL statement classification helpers.
pub const SDK_PY_GUEST_SQL_MODULE: &str = "bookclerk_plugin_sdk/guest_sql.py";
/// Python module path for the typed `limit_exceeded` helpers.
pub const SDK_PY_LIMITS_MODULE: &str = "bookclerk_plugin_sdk/limits.py";
/// Python module path for the plugin-owned migration registration checks.
pub const SDK_PY_PLUGIN_MIGRATION_MODULE: &str = "bookclerk_plugin_sdk/plugin_migration.py";
/// Python module path for the storefront `scan` paging helper.
pub const SDK_PY_SCAN_PAGE_MODULE: &str = "bookclerk_plugin_sdk/scan_page.py";
/// Python module path for the object-store destination and queue feed helpers.
pub const SDK_PY_OBJECT_STORE_MODULE: &str = "bookclerk_plugin_sdk/object_store.py";
/// Python module path for the TCP `connect()` and `start_tls()`.
pub const SDK_PY_TCP_MODULE: &str = "bookclerk_plugin_sdk/tcp.py";
/// Python module path for streamed `fetchTitle` bodies.
pub const SDK_PY_FETCH_STREAM_MODULE: &str = "bookclerk_plugin_sdk/fetch_stream.py";
/// Python module path for the storefront record helpers.
pub const SDK_PY_STOREFRONT_MODULE: &str = "bookclerk_plugin_sdk/storefront.py";
/// Python module path for the store-page HTML reader.
pub const SDK_PY_HTML_TREE_MODULE: &str = "bookclerk_plugin_sdk/html_tree.py";
/// Python module path that initializes the sparse workerd guest SDK.
pub const SDK_PY_INIT_MODULE: &str = "bookclerk_plugin_sdk/__init__.py";

/// One Python SDK module the launcher injects into every Python isolate.
struct InjectedPyModule {
    /// Import path inside the isolate (`bookclerk_plugin_sdk/<file>.py`).
    module: &'static str,
    /// File name written under the state dir's `.bookclerk/` and embedded.
    embed_file: &'static str,
    /// Module source compiled into the launcher.
    source: &'static str,
}

/// Every Python SDK module a Python isolate can import, in dependency order.
///
/// This is the import closure of `workerd.py` inside the package (lazy
/// imports included); `python_sdk_injection_covers_the_import_closure` fails
/// when an SDK import reaches a module missing from this list. The sparse
/// workerd configs in both SDKs carry the same list.
const SDK_PY_MODULES: &[InjectedPyModule] = &[
    InjectedPyModule {
        module: SDK_PY_INIT_MODULE,
        embed_file: "sdk-init.py",
        source: SDK_PY_INIT,
    },
    InjectedPyModule {
        module: SDK_PY_PRODUCT_ABI_MODULE,
        embed_file: "sdk-product-abi.py",
        source: SDK_PRODUCT_ABI_PY,
    },
    InjectedPyModule {
        module: SDK_PY_CAPNP_MODULE,
        embed_file: "sdk-capnp.py",
        source: SDK_CAPNP_PY,
    },
    InjectedPyModule {
        module: SDK_PY_WIRE_MODULE,
        embed_file: "sdk-wire.py",
        source: SDK_WIRE_PY,
    },
    InjectedPyModule {
        module: SDK_PY_GUEST_SQL_MODULE,
        embed_file: "sdk-guest-sql.py",
        source: SDK_GUEST_SQL_PY,
    },
    InjectedPyModule {
        module: SDK_PY_LIMITS_MODULE,
        embed_file: "sdk-limits.py",
        source: SDK_LIMITS_PY,
    },
    InjectedPyModule {
        module: SDK_PY_PLUGIN_MIGRATION_MODULE,
        embed_file: "sdk-plugin-migration.py",
        source: SDK_PLUGIN_MIGRATION_PY,
    },
    InjectedPyModule {
        module: SDK_PY_DB_VALUE_MODULE,
        embed_file: "sdk-db-value.py",
        source: SDK_DB_VALUE_PY,
    },
    InjectedPyModule {
        module: SDK_PY_WORKERD_MODULE,
        embed_file: "sdk-workerd.py",
        source: SDK_WORKERD_PY,
    },
    InjectedPyModule {
        module: SDK_PY_SCAN_PAGE_MODULE,
        embed_file: "sdk-scan-page.py",
        source: SDK_SCAN_PAGE_PY,
    },
    InjectedPyModule {
        module: SDK_PY_OBJECT_STORE_MODULE,
        embed_file: "sdk-object-store.py",
        source: SDK_OBJECT_STORE_PY,
    },
    InjectedPyModule {
        module: SDK_PY_TCP_MODULE,
        embed_file: "sdk-tcp.py",
        source: SDK_TCP_PY,
    },
    InjectedPyModule {
        module: SDK_PY_FETCH_STREAM_MODULE,
        embed_file: "sdk-fetch-stream.py",
        source: SDK_FETCH_STREAM_PY,
    },
    InjectedPyModule {
        module: SDK_PY_STOREFRONT_MODULE,
        embed_file: "sdk-storefront.py",
        source: SDK_STOREFRONT_PY,
    },
    InjectedPyModule {
        module: SDK_PY_HTML_TREE_MODULE,
        embed_file: "sdk-html-tree.py",
        source: SDK_HTML_TREE_PY,
    },
];

// Re-export so call sites / docs can discover the shared list beside workerd config.
pub use bookclerk_plugin_manifest::PYODIDE_EGRESS_HOSTS;

/// Hex chars of the plugin-root SHA-256 prefix in a state-dir leaf.
const PLUGIN_ROOT_PREFIX_HEX: usize = 8;
/// Hex chars of the per-session nonce (`2` random bytes).
const SESSION_NONCE_HEX: usize = 4;

/// Short SHA-256 prefix that groups sessions for one plugin install root.
pub(crate) fn plugin_root_prefix(plugin_root: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(plugin_root.to_string_lossy().as_bytes());
    hex::encode(&hasher.finalize()[..PLUGIN_ROOT_PREFIX_HEX / 2])
}

/// Stable leaf under `$TMPDIR` for one materialization session.
///
/// Unix `sockaddr_un` is about 108 bytes. Guest scratch is already
/// `$FILES_DIR/plugin-state/<PluginKey fs-id>/tmp` (or that path under a
/// joined library's `plugin-state/link-<32 hex>/` on a branch). Eight hex chars identify
/// the plugin root; four more are a per-session nonce so concurrent
/// `materialize` callers of the *same* root cannot clobber
/// `workerd-config.capnp`. Unix sockets no longer need this leaf to keep
/// absolute paths under `sockaddr_un` (Linux abstract / relative GRANTED).
fn workerd_state_leaf(plugin_root: &Path, nonce_hex: &str) -> String {
    debug_assert_eq!(nonce_hex.len(), SESSION_NONCE_HEX);
    format!("w{}{nonce_hex}", plugin_root_prefix(plugin_root))
}

/// Writable parent for isolate state (`$TMPDIR`, or `.bookclerk-state` beside the root).
pub(crate) fn workerd_state_base(plugin_root: &Path) -> PathBuf {
    std::env::var_os("TMPDIR")
        .or_else(|| std::env::var_os("TEMP"))
        .or_else(|| std::env::var_os("TMP"))
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| plugin_root.join(".bookclerk-state"))
}

/// Creates `path` exclusively with Unix mode `0700` (does not trust umask).
///
/// # Errors
///
/// Returns an I/O error when the directory cannot be created, including
/// [`std::io::ErrorKind::AlreadyExists`].
fn create_exclusive_owner_only_dir(path: &Path) -> std::io::Result<()> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing path with '..': {}", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

/// Creates `path` (and parents) with Unix mode `0700` when it does not exist.
///
/// Existing directories are chmodded to `0700` as defense in depth.
///
/// # Errors
///
/// Returns an error when the directory cannot be created or chmodded.
fn ensure_owner_only_dir(path: &Path) -> Result<()> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("refusing path with '..': {}", path.display());
    }
    if path.exists() {
        return chmod_owner_only_dir(path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        builder.mode(0o700);
        builder
            .create(path)
            .with_context(|| format!("create {}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path).with_context(|| format!("create {}", path.display()))?;
    }
    chmod_owner_only_dir(path)
}

/// Restricts a directory to owner access (`0700`) so session secrets are not group/world readable.
///
/// # Errors
///
/// Returns an error when `chmod` fails.
#[cfg(unix)]
fn chmod_owner_only_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("chmod 0700 {}", path.display()))?;
    Ok(())
}

/// No-op on non-Unix hosts (ACLs are not applied here).
///
/// # Errors
///
/// Never fails.
#[cfg(not(unix))]
fn chmod_owner_only_dir(_path: &Path) -> Result<()> {
    Ok(())
}

/// Writes `contents` to `root` / `name` with Unix mode `0600` after
/// canonicalize + `starts_with` (token-bearing Cap'n Proto configs).
///
/// Creates the file when missing so canonicalize succeeds, then opens the
/// canonical path in this function (sink + barrier colocated).
///
/// # Errors
///
/// Returns an error when the path escapes `root` or the file cannot be written.
fn write_owner_only_file_under(
    root: &Path,
    name: &str,
    contents: impl AsRef<[u8]>,
) -> Result<PathBuf> {
    use std::io::Write;

    let name = require_single_path_component("file name", name)?;
    let root_norm = bookclerk_sandbox::canonicalize(root)
        .with_context(|| format!("canonicalize root {}", root.display()))?;
    let out = root_norm.join(name);
    if !out.starts_with(&root_norm) {
        bail!(
            "path {} escapes root {}",
            out.display(),
            root_norm.display()
        );
    }
    refuse_symlink_component(&out)?;
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    if !out.exists() {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&out)
            .with_context(|| format!("create {}", out.display()))?;
    }
    let canon = bookclerk_sandbox::canonicalize(&out)
        .with_context(|| format!("canonicalize {}", out.display()))?;
    if !canon.starts_with(&root_norm) {
        bail!(
            "path {} escapes root {}",
            canon.display(),
            root_norm.display()
        );
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&canon)
        .with_context(|| format!("create {}", canon.display()))?;
    file.write_all(contents.as_ref())
        .with_context(|| format!("write {}", canon.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&canon, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod 0600 {}", canon.display()))?;
    }
    Ok(canon)
}

/// Where bridge assets + Cap'n Proto config are written.
///
/// Prefer `$TMPDIR` (the guest scratch dir inside a jail). The plugin install
/// root is read-only under Landlock, so materializing `.bookclerk/` there fails.
/// Each call allocates a unique leaf (`w` + root prefix + nonce) with exclusive
/// `create_dir`, so concurrent sessions of the same plugin cannot clobber
/// `workerd-config.capnp`. GRANTED / native-proxy sockets use Linux abstract
/// names (or a relative `unix:granted.sock`) so `$TMPDIR` may exceed
/// `sockaddr_un`.
///
/// Callers that bind sockets first (the launcher) must pass the returned path
/// into [`materialize`] / [`materialize_native_backend`] so config and sockets
/// share one directory.
///
/// # Arguments
///
/// * `plugin_root` - Filesystem path (`plugin_root`).
///
/// # Returns
///
/// On success, the inner `PathBuf` value.
///
/// # Errors
///
/// Returns an error when the directory cannot be created exclusively.
pub fn workerd_state_dir(plugin_root: &Path) -> Result<PathBuf> {
    use rand::Rng;

    let base = workerd_state_base(plugin_root);
    fs::create_dir_all(&base).with_context(|| format!("create {}", base.display()))?;
    let base = bookclerk_sandbox::canonicalize(&base)
        .with_context(|| format!("canonicalize state base {}", base.display()))?;
    let mut rng = rand::rng();
    for _ in 0..64 {
        let mut nonce = [0u8; SESSION_NONCE_HEX / 2];
        rng.fill_bytes(&mut nonce);
        let leaf = workerd_state_leaf(plugin_root, &hex::encode(nonce));
        let dir = base.join(&leaf);
        if dir.components().any(|c| matches!(c, Component::ParentDir)) {
            bail!("refusing path with '..': {}", dir.display());
        }
        match create_exclusive_owner_only_dir(&dir) {
            Ok(()) => {
                let canon = bookclerk_sandbox::canonicalize(&dir)
                    .with_context(|| format!("canonicalize {}", dir.display()))?;
                if !canon.starts_with(&base) {
                    bail!("path {} escapes root {}", canon.display(), base.display());
                }
                return Ok(canon);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| format!("create {}", dir.display()));
            }
        }
    }
    bail!(
        "could not allocate a unique workerd state directory under {}",
        base.display()
    )
}

/// Uses `state_dir` when provided; otherwise allocates via [`workerd_state_dir`].
///
/// Always returns a canonical absolute path so later `ensure_dir_under` /
/// `write_file_under` barriers can fire. Native-behind-workerd callers pass
/// the host session dir after [`validate_host_state_dir`].
fn resolve_state_dir(root: &Path, state_dir: Option<&Path>) -> Result<PathBuf> {
    let dir = match state_dir {
        Some(dir) => {
            ensure_owner_only_dir(dir)?;
            dir.to_path_buf()
        }
        None => workerd_state_dir(root)?,
    };
    bookclerk_sandbox::canonicalize(&dir)
        .with_context(|| format!("canonicalize state dir {}", dir.display()))
}

/// Env var the host sets to the per-session workerd state directory.
pub const WORKERD_STATE_DIR_ENV: &str = bookclerk_sandbox::WORKERD_STATE_DIR_ENV;

/// Host-chosen session directory from [`WORKERD_STATE_DIR_ENV`].
///
/// # Errors
///
/// Returns an error when the variable is unset or [`validate_host_state_dir`]
/// rejects the path.
pub fn host_state_dir() -> Result<PathBuf> {
    let raw = std::env::var_os(WORKERD_STATE_DIR_ENV).ok_or_else(|| {
        anyhow::anyhow!(
            "{WORKERD_STATE_DIR_ENV} is required for native-behind-workerd (the host owns the session directory)"
        )
    })?;
    validate_host_state_dir(Path::new(&raw))
}

/// Require `dir` to be an existing owner-only directory under `$TMPDIR`.
///
/// # Errors
///
/// Returns an error when the path is relative, contains `..`, is not a
/// directory, escapes the process temp root, or cannot be chmodded owner-only.
pub fn validate_host_state_dir(dir: &Path) -> Result<PathBuf> {
    let tmp_root = process_tmp_root().ok_or_else(|| {
        anyhow::anyhow!(
            "{WORKERD_STATE_DIR_ENV} requires TMPDIR/TEMP/TMP so the session dir can be checked"
        )
    })?;
    validate_host_state_dir_under(dir, &tmp_root)
}

/// Same checks as [`validate_host_state_dir`] against an explicit temp root.
///
/// Tests pass `tmp_root` directly so they do not retarget process `TMPDIR`
/// (parallel tests create directories there).
fn validate_host_state_dir_under(dir: &Path, tmp_root: &Path) -> Result<PathBuf> {
    if dir.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("refusing path with '..': {}", dir.display());
    }
    if !dir.is_absolute() {
        bail!(
            "{WORKERD_STATE_DIR_ENV} must be an absolute directory, got {}",
            dir.display()
        );
    }
    if !dir.is_dir() {
        bail!(
            "{WORKERD_STATE_DIR_ENV} is not a directory: {}",
            dir.display()
        );
    }
    let tmp_root = bookclerk_sandbox::canonicalize(tmp_root)
        .with_context(|| format!("canonicalize temp root {}", tmp_root.display()))?;
    ensure_owner_only_dir(dir)?;
    let canon = bookclerk_sandbox::canonicalize(dir)
        .with_context(|| format!("canonicalize state dir {}", dir.display()))?;
    if !canon.starts_with(&tmp_root) {
        bail!(
            "{WORKERD_STATE_DIR_ENV} {} is not under the process temp root {}",
            canon.display(),
            tmp_root.display()
        );
    }
    Ok(canon)
}

/// `$TMPDIR`, else `TEMP`, else `TMP`. Empty values are ignored.
fn process_tmp_root() -> Option<PathBuf> {
    std::env::var_os("TMPDIR")
        .or_else(|| std::env::var_os("TEMP"))
        .or_else(|| std::env::var_os("TMP"))
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// How the bridge HTTP socket is exposed to `bookclerk-workerd`.
#[derive(Debug, Clone)]
pub enum ListenSpec {
    /// `127.0.0.1:port` — workerd binds a port the caller chose (unconfined smoke).
    TcpLoopback(u16),
    /// workerd binds `127.0.0.1:0` itself and reports the port the operating
    /// system picked on its control channel (`--control-fd`, read with
    /// [`crate::control::listen_port`]). Used on Windows, which has no
    /// `--socket-fd`: reserving a port, releasing it and letting workerd
    /// rebind it races every other bind on the host (issue #781).
    ///
    /// The generated config turns on structured logging with this variant, so
    /// isolate `console.*` output on the shared stdout cannot pose as a
    /// control message.
    ReportedTcp,
    /// The launcher already bound the bridge listener (a Unix socket) and
    /// workerd inherits it with `--socket-fd`. Neither process needs an IP
    /// socket, so the jail can deny them all.
    Inherited,
}

impl ListenSpec {
    /// Cap'n Proto `sockets` entry for the bridge RPC listener.
    ///
    /// Inherited FDs omit `address` — workerd gets `--socket-fd=rpc=<fd>`.
    #[must_use]
    pub fn workerd_socket_line(&self) -> String {
        match self {
            Self::TcpLoopback(port) => format!(
                r#"(name = "rpc", address = "127.0.0.1:{}", http = (capnpConnectHost = "plugin"), service = "bridge")"#,
                port
            ),
            Self::ReportedTcp => {
                r#"(name = "rpc", address = "127.0.0.1:0", http = (capnpConnectHost = "plugin"), service = "bridge")"#
                    .to_string()
            }
            Self::Inherited => {
                r#"(name = "rpc", http = (capnpConnectHost = "plugin"), service = "bridge")"#
                    .to_string()
            }
        }
    }

    /// HTTP origin the workerd isolate uses to call back into Bookclerk.
    ///
    /// # Returns
    ///
    /// `None` for [`Self::ReportedTcp`], whose port is known only once workerd
    /// reports it, and for [`Self::Inherited`], which is a Unix socket.
    #[must_use]
    pub fn client_base_url(&self) -> Option<String> {
        self.port().map(|port| format!("http://127.0.0.1:{port}"))
    }

    /// TCP port the bridge socket binds.
    ///
    /// # Returns
    ///
    /// `None` for [`Self::ReportedTcp`], whose port is known only once workerd
    /// reports it on its control channel, and for [`Self::Inherited`], which
    /// is a Unix socket.
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        match self {
            Self::TcpLoopback(port) => Some(*port),
            Self::ReportedTcp | Self::Inherited => None,
        }
    }

    /// Whether workerd must report the bound port on `--control-fd`.
    #[must_use]
    pub fn reports_port(&self) -> bool {
        match self {
            Self::ReportedTcp => true,
            Self::TcpLoopback(_) | Self::Inherited => false,
        }
    }

    /// Top-level config fields this listen mode needs, each ending in a comma.
    ///
    /// [`Self::ReportedTcp`] turns on structured logging so every line an
    /// isolate writes to stdout is a JSON log object, never a bare control
    /// message (see [`crate::control`]).
    fn config_preamble(&self) -> &'static str {
        if self.reports_port() {
            "\n  logging = (structuredLogging = true),"
        } else {
            ""
        }
    }
}

/// How the plugin worker entrypoint is produced.
///
/// The hybrid executor lives above this crate (`bookclerk-plugin-host`).
/// `bookclerk-workerd` only materializes these seams. Do not add
/// `PluginExecutor` here — a later host executor consumes [`EntrypointSource`]
/// + [`BindingSpec`].
#[derive(Debug, Clone)]
pub enum EntrypointSource {
    /// Author modules from the install `modules/` directory.
    AuthorModules {
        /// Directory containing author ES modules (relative to plugin root).
        modules_dir: String,
        /// Main module filename inside `modules_dir`.
        main_module: String,
        /// Optional exported entrypoint class name.
        entrypoint: Option<String>,
    },
    /// Generated first-party backend-proxy worker (native jail / later container).
    GeneratedBackendProxy {
        /// Module source the launcher writes into the state dir.
        module_source: String,
        /// Exported entrypoint class name.
        entrypoint: String,
    },
}

/// One workerd binding the wrapper or author isolate may receive.
#[derive(Debug, Clone)]
pub struct BindingSpec {
    /// Binding name (`HTTP`, `STORAGE`, `GRANTED`, …).
    pub name: String,
    /// Where the binding is realized.
    pub target: BindingTarget,
}

/// Realization of a [`BindingSpec`].
#[derive(Debug, Clone)]
pub enum BindingTarget {
    /// Another named workerd service (isolate RPC).
    IsolateService {
        /// Service name in the generated config.
        service: String,
    },
    /// External `fetch()` / raw streaming HTTP (Unix socket on POSIX).
    ExternalFetch {
        /// `unix:/path` or `host:port`.
        address: String,
    },
}

/// Bindings the generated adapter isolate receives (not the author isolate).
///
/// # Arguments
///
/// * `granted` - When true, include the host reverse-channel `GRANTED` binding.
#[must_use]
pub fn adapter_binding_plan(granted: bool) -> Vec<BindingSpec> {
    let mut out = vec![BindingSpec {
        name: "PLUGIN".into(),
        target: BindingTarget::IsolateService {
            service: "plugin".into(),
        },
    }];
    if granted {
        out.push(BindingSpec {
            name: "GRANTED".into(),
            target: BindingTarget::IsolateService {
                service: "granted".into(),
            },
        });
    }
    out
}

/// Adapter binding name and author-exported class name for one named
/// entrypoint (`storefront` → `PLUGIN_STOREFRONT` / `Storefront`).
///
/// # Arguments
///
/// * `entrypoint` - Named entrypoint from the manifest.
///
/// # Returns
///
/// `(binding, class)` pair the generated config binds on the adapter isolate.
#[must_use]
pub fn entrypoint_binding(entrypoint: Entrypoint) -> (String, String) {
    let wire = entrypoint.wire_name();
    let mut binding = String::from("PLUGIN_");
    let mut class = String::new();
    for (i, ch) in wire.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            binding.push('_');
        }
        binding.push(ch.to_ascii_uppercase());
        if i == 0 {
            class.push(ch.to_ascii_uppercase());
        } else {
            class.push(ch);
        }
    }
    (binding, class)
}

/// `PLUGIN_<ENTRYPOINT>` service bindings the adapter isolate receives for
/// every named entrypoint in `manifest.entrypoints`, in manifest order.
///
/// # Arguments
///
/// * `manifest` - Parsed plugin manifest.
///
/// # Returns
///
/// `(binding, class)` pairs; empty when the plugin exports no named entrypoint.
#[must_use]
pub fn adapter_entrypoint_bindings(manifest: &PluginManifest) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    manifest
        .entrypoints
        .iter()
        .copied()
        .filter(|e| seen.insert(*e))
        .map(entrypoint_binding)
        .collect()
}

/// Manifest-derived `PluginDescribe` bound on the adapter as `PLUGIN_DESCRIBE`.
///
/// The adapter answers `describe` from this projection and lets the author's
/// optional `describe()` refine presentation fields only.
///
/// # Arguments
///
/// * `manifest` - Parsed plugin manifest.
///
/// # Errors
///
/// Returns an error when the describe struct cannot be serialized as JSON.
pub fn manifest_describe_json(manifest: &PluginManifest) -> Result<String> {
    let describe = PluginDescribe {
        id: manifest.id.clone(),
        display_name: manifest.name.clone(),
        rpc_features: vec![
            bookclerk_plugin_abi::FEATURE_SCALAR_LIMITS.to_string(),
            bookclerk_plugin_abi::FEATURE_STREAMS.to_string(),
        ],
        capabilities: manifest.capabilities(),
        config_options: manifest.config_options(),
        cli: manifest.cli.clone().unwrap_or_default(),
        media: manifest.media_support(),
        ..PluginDescribe::default()
    };
    serde_json::to_string(&describe).context("serialize PLUGIN_DESCRIBE")
}

/// Entrypoint + bindings for a generated native-behind-workerd proxy.
///
/// Does not require an author `[workerd]` module tree and binds no data-plane
/// service: the adapter isolate only owns the control plane (`GRANTED`,
/// `BRIDGE_TOKEN`, `PLUGIN_DESCRIBE`).
#[must_use]
pub fn generated_backend_proxy_plan() -> (EntrypointSource, Vec<BindingSpec>) {
    (
        EntrypointSource::GeneratedBackendProxy {
            module_source: NATIVE_ADAPTER_JS.to_string(),
            entrypoint: "default".into(),
        },
        vec![BindingSpec {
            name: "GRANTED".into(),
            target: BindingTarget::IsolateService {
                service: "granted".into(),
            },
        }],
    )
}

/// Materialize a generated control-plane adapter isolate for a native guest
/// (no author `[workerd]` modules).
///
/// The host executor owns the process tree: it launches workerd and the
/// verified native guest, and forwards every entrypoint call to the guest as
/// typed Cap'n Proto. The adapter isolate decides `describe` / `open` policy
/// from the manifest projection bound as `PLUGIN_DESCRIBE`. Plugin input
/// cannot choose the executable or weaken the sandbox.
///
/// `state_dir` is an existing session directory from [`workerd_state_dir`], or
/// `None` to allocate a unique directory.
///
/// # Errors
///
/// Returns an error when state-dir I/O, describe serialization, or the config
/// write fails.
#[allow(clippy::too_many_arguments)]
pub fn materialize_native_backend(
    root: &Path,
    manifest: &PluginManifest,
    egress: &EgressProxy,
    limits: EffectiveWorkerdLimits,
    listen: ListenSpec,
    granted_addr: Option<&str>,
    bridge_token: &str,
    state_dir: Option<&Path>,
) -> Result<GeneratedConfig> {
    if let Some(message) = manifest.unimplemented_surface() {
        bail!("{message}");
    }
    let state_dir = resolve_state_dir(root, state_dir)?;
    let bookclerk_dir = ensure_dir_under(&state_dir, ".bookclerk")?;
    write_file_under(&bookclerk_dir, "bridge.js", BRIDGE_JS)?;
    write_file_under(&bookclerk_dir, "egress.js", EGRESS_JS)?;
    write_file_under(&bookclerk_dir, "adapter.js", NATIVE_ADAPTER_JS)?;

    let domains = egress_domains_for(false, egress.mode(), egress.allowed_initial_hosts());
    let subrequests = match egress.policy().subrequests {
        Some(granted) => limits.subrequests.min(granted),
        None => limits.subrequests,
    };
    let mut policy = egress.policy().clone();
    policy.domains = domains;
    policy.subrequests = Some(subrequests);
    // The bridge always names this build, even when the policy came from the
    // manifest alone (no host grant).
    policy.user_agent = Some(policy.effective_user_agent());
    let policy_json = policy.to_policy_json();
    let policy_escaped = escape_capnp(&policy_json.to_string());

    let socket_line = listen.workerd_socket_line();
    let config_preamble = listen.config_preamble();
    let bridge_token_binding = format!(
        r#"(name = "BRIDGE_TOKEN", text = "{}")"#,
        escape_capnp(bridge_token)
    );

    let mut extra_services = String::new();
    let mut adapter_bindings = format!(
        r#"{bridge_token_binding},
    (name = "PLUGIN_DESCRIBE", json = "{}")"#,
        escape_capnp(&manifest_describe_json(manifest)?)
    );
    if let Some(addr) = granted_addr {
        extra_services.push_str(&format!(
            r#"    (name = "granted", external = (address = "{}", http = ())),"#,
            escape_capnp(addr)
        ));
        extra_services.push('\n');
        adapter_bindings.push_str(",\n    (name = \"GRANTED\", service = \"granted\")");
    }

    let adapter_sdk_embeds: Vec<String> = sdk_js_modules(&bookclerk_dir)?
        .into_iter()
        .map(|(_, entry)| entry)
        .collect();
    let adapter_modules = format!(
        r#"(name = "adapter.js", esModule = embed ".bookclerk/adapter.js"),
    {}"#,
        adapter_sdk_embeds.join(",\n    ")
    );
    let bridge_bindings = format!(
        r#"(name = "PLUGIN", service = "adapter"),
    {bridge_token_binding}"#
    );
    let compat_date = escape_capnp(BUNDLED_WORKERD_COMPAT_DATE);

    let config = format!(
        r#"using Workerd = import "/workerd/workerd.capnp";

const bookclerkPlugin :Workerd.Config = ({config_preamble}
  services = [
    (name = "blocked", network = (allow = [])),
    (name = "egress", worker = .egressWorker),
    (name = "adapter", worker = .adapterWorker),
    (name = "bridge", worker = .bridgeWorker),
{extra_services}
  ],
  sockets = [
    {socket_line}
  ]
);

const egressWorker :Workerd.Worker = (
  modules = [
    (name = "egress.js", esModule = embed ".bookclerk/egress.js")
  ],
  compatibilityDate = "{compat_date}",
  {egress_flags}
  bindings = [
    (name = "EGRESS_POLICY", json = "{policy_escaped}")
  ],
  globalOutbound = "blocked",
);

const adapterWorker :Workerd.Worker = (
  modules = [
    {adapter_modules}
  ],
  compatibilityDate = "{compat_date}",
  bindings = [
    {adapter_bindings}
  ],
  globalOutbound = "blocked",
);

const bridgeWorker :Workerd.Worker = (
  modules = [
    (name = "bridge.js", esModule = embed ".bookclerk/bridge.js")
  ],
  compatibilityDate = "{compat_date}",
  bindings = [
    {bridge_bindings}
  ],
  globalOutbound = "blocked",
);
"#,
        socket_line = socket_line,
        compat_date = compat_date,
        adapter_modules = adapter_modules,
        policy_escaped = policy_escaped,
        extra_services = extra_services,
        adapter_bindings = adapter_bindings,
        bridge_bindings = bridge_bindings,
        egress_flags = EGRESS_COMPAT_FLAGS,
    );

    let config_path = write_owner_only_file_under(&state_dir, "workerd-config.capnp", config)?;
    let import_path = bookclerk_sandbox::canonicalize(root)
        .with_context(|| format!("canonicalize import path {}", root.display()))?;
    Ok(GeneratedConfig {
        config_path,
        listen,
        state_dir,
        import_path,
    })
}

/// Materialize bridge assets + config under `root`, return config path and socket addr hint.
pub struct GeneratedConfig {
    /// Path to the generated workerd config file.
    pub config_path: PathBuf,
    /// Listen address for the bridge socket.
    pub listen: ListenSpec,
    /// Writable state directory for the isolate (outside the install root).
    pub state_dir: PathBuf,
    /// Pass to `workerd serve -I` so Cap'n Proto `/modules/…` embeds resolve
    /// against the read-only plugin install root.
    pub import_path: PathBuf,
}

/// Materialize bridge assets + Cap'n Proto config into a writable state dir.
///
/// **TMPDIR contents (guest-writable scratch)** — only generated launcher state:
/// - `.bookclerk/` — first-party bridge / egress / host stub / injected SDK
/// - `workerd-config.capnp`
/// - `granted.sock` (created by the launcher, not this function)
///
/// **Author `modules/` stay in the read-only install root.** Cap'n Proto paths
/// that look absolute (`/…`) are resolved via `--import-path` (same rules as
/// `import "/workerd/workerd.capnp"`), not the filesystem root — so embeds are
/// `/modules/…` with the plugin install root passed as `-I`.
///
/// Today's launcher materializes [`EntrypointSource::AuthorModules`] from the
/// install tree **and** a distinct adapter isolate that alone receives
/// `GRANTED` / `BRIDGE_TOKEN`. [`EntrypointSource::GeneratedBackendProxy`] and
/// [`BindingSpec`] are seams for a later host executor (native jail / container
/// behind a generated `fetch()` proxy) — that path must not require author
/// `[workerd]` modules. Direct native Cap'n Proto remains a host-selected
/// fallback, not plugin-selectable policy bypass.
///
/// `granted_addr` is an optional workerd `external` address (`host:port`,
/// `unix:/path`, `unix:granted.sock`, or Linux `unix-abstract:name`) for the
/// adapter-private `GRANTED` capability channel.
///
/// `bridge_token` is a per-isolate bearer shared by the launcher and the bridge
/// `/rpc` + `/health` routes (`BRIDGE_TOKEN` binding).
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `manifest` - Parsed plugin manifest.
/// * `egress` - `egress` input for this call.
/// * `listen` - Daemon listen address (`host:port` or URL).
/// * `granted_addr` - Optional `GRANTED` external service address.
/// * `bridge_token` - Per-isolate bridge bearer token.
/// * `state_dir` - Existing session directory from [`workerd_state_dir`], or
///   `None` to allocate a unique directory.
///
/// # Returns
///
/// On success, the inner `GeneratedConfig` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
#[allow(clippy::too_many_arguments)]
pub fn materialize(
    root: &Path,
    manifest: &PluginManifest,
    egress: &EgressProxy,
    limits: EffectiveWorkerdLimits,
    listen: ListenSpec,
    granted_addr: Option<&str>,
    bridge_token: &str,
    state_dir: Option<&Path>,
) -> Result<GeneratedConfig> {
    if let Some(message) = manifest.unimplemented_surface() {
        bail!("{message}");
    }
    let workerd = manifest
        .workerd
        .as_ref()
        .context("missing [workerd] table")?;
    let applied_date = apply_author_compatibility_date(&workerd.compatibility_date)?;
    if let Some(warning) = &applied_date.warning {
        tracing::warn!("{warning}");
    }

    let state_dir = resolve_state_dir(root, state_dir)?;
    let bookclerk_dir = ensure_dir_under(&state_dir, ".bookclerk")?;
    write_file_under(&bookclerk_dir, "bridge.js", BRIDGE_JS)?;
    write_file_under(&bookclerk_dir, "egress.js", EGRESS_JS)?;
    write_file_under(&bookclerk_dir, "adapter.js", ADAPTER_JS)?;

    let modules_name = require_relative_manifest_path("modules_dir", &workerd.modules_dir)?;
    let main_name = require_relative_manifest_path("main_module", &workerd.main_module)?;
    let modules_dir = {
        let dir = root.join(modules_name);
        require_under(root, &dir)?
    };
    if !modules_dir.is_dir() {
        bail!("modules dir missing: {}", modules_dir.display());
    }
    let main_abs = require_under(root, &modules_dir.join(main_name))?;
    if !main_abs.is_file() {
        bail!("main module missing: {}", main_abs.display());
    }

    let mut module_files = collect_modules(&modules_dir)?;
    // Ensure main module is first (workerd treats the first module as the entry).
    module_files.retain(|p| p != &main_abs);
    let mut ordered = vec![main_abs.clone()];
    ordered.extend(module_files);

    let modules_prefix = modules_name.replace('\\', "/");
    let mut module_embeds = Vec::new();
    let mut needs_python = false;
    let mut needs_js = false;
    let mut seen_names = std::collections::HashSet::<String>::new();
    for path in &ordered {
        let name = path
            .strip_prefix(&modules_dir)
            .unwrap_or(path.as_path())
            .to_string_lossy()
            .replace('\\', "/");
        // Cap'n Proto `/…` = import-path relative (see GeneratedConfig / -I),
        // not a filesystem absolute. Keeps author code on the RO install root.
        let embed = format!("/{modules_prefix}/{name}");
        // Skip legacy/local embeds — host injects package-named SDK modules.
        if is_legacy_sdk_embed(&name) {
            continue;
        }
        let (field, python) = module_field_for(&name)?;
        if python {
            needs_python = true;
        } else if name.ends_with(".js") || name.ends_with(".mjs") {
            needs_js = true;
        }
        seen_names.insert(name.clone());
        module_embeds.push(format!(
            r#"(name = "{}", {} = embed "{}")"#,
            escape_capnp(&name),
            field,
            escape_capnp(&embed)
        ));
    }
    let author_names = seen_names.clone();

    // Inject dual-stack SDK under the package import names authors use.
    if needs_js {
        for (mod_name, entry) in sdk_js_modules(&bookclerk_dir)? {
            if seen_names.insert(mod_name.to_string()) {
                module_embeds.push(entry);
            }
        }
    }
    if needs_python {
        for injected in SDK_PY_MODULES {
            write_file_under(&bookclerk_dir, injected.embed_file, injected.source)?;
            let (module_name, embed_file) = (injected.module, injected.embed_file);
            if seen_names.contains(module_name) {
                continue;
            }
            module_embeds.push(format!(
                r#"(name = "{}", pythonModule = embed ".bookclerk/{embed_file}")"#,
                escape_capnp(module_name)
            ));
            seen_names.insert(module_name.to_string());
        }
    }

    let modules_dir_key = modules_name.replace('\\', "/");
    for module in &manifest.modules {
        // An explicit path is the file to embed. `name` is only the source when
        // `path` was omitted, so a typoed path cannot pass because `name` exists.
        let path = if module.path.is_empty() {
            module.name.as_str()
        } else {
            module.path.as_str()
        };
        let key = module_load_key(&modules_dir_key, path);
        let loaded = !key.is_empty() && author_names.contains(&key);
        if !loaded {
            if workerd_module_is_embedded(path) {
                bail!("plugin.toml: [[modules]] `{path}` is not in the workerd load set");
            }
            bail!("plugin.toml: [[modules]] `{path}` is not implemented yet");
        }
    }

    // Flags follow the manifest declaration only. A `.py` file the walk found
    // but the manifest did not declare is not a Python guest, even when both
    // Python flags are already set. Do not append flags.
    validate_author_compatibility_flags(&workerd.compatibility_flags, manifest.declares_python())?;
    if needs_python && !manifest.declares_python() {
        bail!("plugin.toml: undeclared Python file in the workerd modules tree");
    }
    let flags = workerd.compatibility_flags.clone();
    let flags_line = if flags.is_empty() {
        String::new()
    } else {
        let list = flags
            .iter()
            .map(|f| format!("\"{}\"", escape_capnp(f)))
            .collect::<Vec<_>>()
            .join(", ");
        format!("compatibilityFlags = [{list}],")
    };

    // Host/adapter/bridge stay plain JS — never inherit python_workers (heavy).
    let bridge_flags = String::new();

    // Domain allowlist must match consent_request (manifest language + outbound),
    // not silently widen from on-disk .py detection alone.
    let domains = egress_domains_for(
        manifest_needs_python(manifest),
        egress.mode(),
        egress.allowed_initial_hosts(),
    );
    // Prefer the caller-supplied effective limits (manifest + optional operator
    // grant). Never raise above an egress policy subrequest ceiling already set.
    let subrequests = match egress.policy().subrequests {
        Some(granted) => limits.subrequests.min(granted),
        None => limits.subrequests,
    };
    tracing::info!(
        cpu_ms = limits.cpu_ms,
        subrequests,
        "effective workerd limits (clamped; subrequests enforced in egress)"
    );
    let mut policy = egress.policy().clone();
    policy.domains = domains;
    // Always inject clamped subrequests so the bridge can enforce (even if the
    // caller built EgressProxy without going through from_manifest).
    policy.subrequests = Some(subrequests);
    // The bridge always names this build, even when the policy came from the
    // manifest alone (no host grant).
    policy.user_agent = Some(policy.effective_user_agent());
    let policy_json = policy.to_policy_json();
    let policy_escaped = escape_capnp(&policy_json.to_string());

    let entrypoint = workerd.entrypoint.as_str();
    let plugin_service_binding = if entrypoint == "default" {
        r#"(name = "PLUGIN", service = "plugin")"#.to_string()
    } else {
        format!(
            r#"(name = "PLUGIN", service = (name = "plugin", entrypoint = "{}"))"#,
            escape_capnp(entrypoint)
        )
    };
    let adapter_service_binding = r#"(name = "PLUGIN", service = "adapter")"#;
    // One `PLUGIN_<ENTRYPOINT>` service binding per named entrypoint the
    // manifest exports, targeting the author's exported class of the same
    // name (`Storefront`, `Storage`, …), plus the manifest `PluginDescribe`
    // projection so authors need not implement `describe()`.
    let mut named_entrypoint_bindings = String::new();
    for (binding, class) in adapter_entrypoint_bindings(manifest) {
        named_entrypoint_bindings.push_str(&format!(
            ",\n    (name = \"{}\", service = (name = \"plugin\", entrypoint = \"{}\"))",
            escape_capnp(&binding),
            escape_capnp(&class)
        ));
    }
    named_entrypoint_bindings.push_str(&format!(
        ",\n    (name = \"PLUGIN_DESCRIBE\", json = \"{}\")",
        escape_capnp(&manifest_describe_json(manifest)?)
    ));

    let socket_line = listen.workerd_socket_line();
    let config_preamble = listen.config_preamble();
    // Never force unrestricted `internet` for Python under Deny. Outbound +
    // Python uses the egress proxy with Pyodide CDN hosts auto-allowlisted.
    let plugin_outbound = plugin_global_outbound(egress.mode());

    let bridge_token_binding = format!(
        r#"(name = "BRIDGE_TOKEN", text = "{}")"#,
        escape_capnp(bridge_token)
    );

    let mut extra_services = String::new();
    // Bridge talks to the adapter isolate. GRANTED / BRIDGE_TOKEN are adapter-private
    // (not author `pluginWorker` bindings). wrapPlugin stripping keys is hygiene.
    let bridge_bindings = format!("{adapter_service_binding},\n    {bridge_token_binding}");
    let mut adapter_bindings =
        format!("{plugin_service_binding}{named_entrypoint_bindings},\n    {bridge_token_binding}");
    if let Some(addr) = granted_addr {
        extra_services.push_str(&format!(
            r#"    (name = "granted", external = (address = "{}", http = ())),"#,
            escape_capnp(addr)
        ));
        extra_services.push('\n');
        adapter_bindings.push_str(",\n    (name = \"GRANTED\", service = \"granted\")");
    }

    // Adapter always loads the JS SDK (even when the author isolate is Python).
    let adapter_sdk_embeds: Vec<String> = sdk_js_modules(&bookclerk_dir)?
        .into_iter()
        .map(|(_, entry)| entry)
        .collect();
    let adapter_modules = format!(
        r#"(name = "adapter.js", esModule = embed ".bookclerk/adapter.js"),
    {}"#,
        adapter_sdk_embeds.join(",\n    ")
    );

    let config = format!(
        r#"using Workerd = import "/workerd/workerd.capnp";

const bookclerkPlugin :Workerd.Config = ({config_preamble}
  services = [
{egress_service}    (name = "blocked", network = (allow = [])),
    (name = "egress", worker = .egressWorker),
    (name = "plugin", worker = .pluginWorker),
    (name = "adapter", worker = .adapterWorker),
    (name = "bridge", worker = .bridgeWorker),
{extra_services}
  ],
  sockets = [
    {socket_line}
  ]
);

const egressWorker :Workerd.Worker = (
  modules = [
    (name = "egress.js", esModule = embed ".bookclerk/egress.js")
  ],
  compatibilityDate = "{compat_date}",
  {egress_flags}
  bindings = [
    (name = "EGRESS_POLICY", json = "{policy_escaped}")
  ],
  globalOutbound = "{egress_outbound}",
);

const pluginWorker :Workerd.Worker = (
  modules = [
    {modules}
  ],
  compatibilityDate = "{compat_date}",
  {plugin_flags}
  bindings = [],
  globalOutbound = "{plugin_outbound}",
);

const adapterWorker :Workerd.Worker = (
  modules = [
    {adapter_modules}
  ],
  compatibilityDate = "{compat_date}",
  {bridge_flags}
  bindings = [
    {adapter_bindings}
  ],
  globalOutbound = "blocked",
);

const bridgeWorker :Workerd.Worker = (
  modules = [
    (name = "bridge.js", esModule = embed ".bookclerk/bridge.js")
  ],
  compatibilityDate = "{compat_date}",
  {bridge_flags}
  bindings = [
    {bridge_bindings}
  ],
  globalOutbound = "blocked",
);
"#,
        socket_line = socket_line,
        compat_date = escape_capnp(&applied_date.applied),
        bridge_flags = bridge_flags,
        plugin_flags = flags_line,
        modules = module_embeds.join(",\n    "),
        adapter_modules = adapter_modules,
        policy_escaped = policy_escaped,
        extra_services = extra_services,
        adapter_bindings = adapter_bindings,
        bridge_bindings = bridge_bindings,
        plugin_outbound = plugin_outbound,
        egress_service = egress_relay_service(egress),
        egress_outbound = egress_relay_outbound(egress),
        egress_flags = EGRESS_COMPAT_FLAGS,
    );

    let config_path = write_owner_only_file_under(&state_dir, "workerd-config.capnp", config)?;

    let import_path = bookclerk_sandbox::canonicalize(root)
        .with_context(|| format!("canonicalize import path {}", root.display()))?;

    Ok(GeneratedConfig {
        config_path,
        listen,
        state_dir,
        import_path,
    })
}

/// Plugin isolate `globalOutbound`: Deny → blocked; Outbound → egress proxy.
///
/// # Arguments
///
/// * `mode` - Network mode from the plugin manifest.
///
/// # Returns
///
/// `&'static str` result.
#[must_use]
pub fn plugin_global_outbound(mode: NetworkMode) -> &'static str {
    match mode {
        NetworkMode::Deny => "blocked",
        NetworkMode::Outbound => "egress",
    }
}

/// The `external` service line for the launcher's egress relay, or nothing.
///
/// Workerd never gets a `network` service that dials out: its jail has no IP
/// sockets, and the relay hands every tunnel to the host's check. HTTP proxy
/// style makes workerd send each `fetch()` as an absolute-form request and
/// each `connect()` as `CONNECT host:port`.
fn egress_relay_service(egress: &EgressProxy) -> String {
    match egress.relay() {
        Some(addr) => format!(
            "    (name = \"hostegress\", external = (address = \"{}\", http = (style = proxy))),\n",
            escape_capnp(addr)
        ),
        None => String::new(),
    }
}

/// The egress worker's `globalOutbound`: the relay, or `blocked` without one.
fn egress_relay_outbound(egress: &EgressProxy) -> &'static str {
    match egress.relay() {
        Some(_) => "hostegress",
        None => "blocked",
    }
}

/// Egress allowlist: plugin domains, plus Pyodide CDN hosts when Python + Outbound.
///
/// Uses the same host set as [`bookclerk_plugin_manifest::consent_domains_for`] so
/// materialize cannot silently widen beyond what `consent_request` / grants cover.
///
/// # Arguments
///
/// * `needs_python` - Boolean flag `needs_python`.
/// * `mode` - Network mode from the plugin manifest.
/// * `base` - String `base` for this call.
///
/// # Returns
///
/// Collected results (may be empty).
#[must_use]
pub fn egress_domains_for(needs_python: bool, mode: NetworkMode, base: &[String]) -> Vec<String> {
    with_python_runtime_hosts(needs_python, mode, base)
}

/// Cap'n Proto module field (`esModule`, `pythonModule`, `wasm`, …) for a guest file name.
fn module_field_for(name: &str) -> Result<(&'static str, bool)> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".py") {
        Ok(("pythonModule", true))
    } else if lower.ends_with(".wasm") {
        Ok(("wasm", false))
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") {
        Ok(("esModule", false))
    } else if lower.ends_with(".json") {
        Ok(("json", false))
    } else {
        bail!("workerd module `{name}` is not implemented yet");
    }
}

/// True when the path is a legacy SDK embed that workerd injects itself (skip packaging twice).
fn is_legacy_sdk_embed(name: &str) -> bool {
    let n = name.replace('\\', "/");
    matches!(
        n.as_str(),
        "bookclerk_plugin.js"
            | "bookclerk_plugin.py"
            | "@bookclerk/plugin-sdk"
            | "@bookclerk/plugin-sdk/workerd"
            | "@bookclerk/plugin-sdk/workerd.js"
    ) || SDK_PY_MODULES.iter().any(|injected| injected.module == n)
}

/// Sorted list of `.js`/`.mjs`/`.py`/`.wasm`/`.json` files under a guest directory.
fn collect_modules(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    collect_modules_inner(dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// Recursively appends workerd-loadable module files under `dir`.
///
/// Symlinks are rejected so a nested `modules/leak -> /outside` cannot pass a
/// lexical `starts_with` check and walk/embed files outside the plugin tree.
fn collect_modules_inner(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            bail!(
                "refusing symlink in workerd modules tree: {}",
                entry.path().display()
            );
        }
        let path = entry.path();
        if !path.starts_with(dir) {
            continue;
        }
        if file_type.is_dir() {
            collect_modules_inner(&path, out)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".js")
            || lower.ends_with(".mjs")
            || lower.ends_with(".py")
            || lower.ends_with(".wasm")
            || lower.ends_with(".json")
        {
            out.push(path);
        }
    }
    Ok(())
}

/// Escapes backslashes and quotes for a Cap'n Proto string literal.
fn escape_capnp(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Native `storage` manifest for the native-behind-workerd materializer.
    fn native_manifest() -> PluginManifest {
        PluginManifest::parse(
            r#"
api_version = 3
id = "local"
runtime = "native"
command = "./bookclerk-plugin-destination-local"
entrypoints = ["storage"]

[capabilities.network]
mode = "deny"
"#,
        )
        .expect("native manifest")
    }

    #[test]
    fn module_field_python_and_wasm() {
        assert_eq!(
            module_field_for("plugin.py").unwrap(),
            ("pythonModule", true)
        );
        assert_eq!(module_field_for("echo_bg.wasm").unwrap(), ("wasm", false));
        assert_eq!(module_field_for("index.js").unwrap(), ("esModule", false));
    }

    /// An isolate gets one copy of the SDK: its second name re-exports it.
    #[test]
    fn the_js_sdk_is_embedded_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let modules = sdk_js_modules(dir.path()).expect("write the SDK");
        assert_eq!(
            modules,
            [
                (
                    "@bookclerk/plugin-sdk/workerd",
                    r#"(name = "@bookclerk/plugin-sdk/workerd", esModule = embed ".bookclerk/sdk-workerd.js")"#
                        .to_owned()
                ),
                (
                    "@bookclerk/plugin-sdk",
                    r#"(name = "@bookclerk/plugin-sdk", esModule = embed ".bookclerk/sdk-alias.js")"#
                        .to_owned()
                ),
            ]
        );
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).expect("read");
        assert_eq!(read("sdk-workerd.js"), SDK_WORKERD_JS);
        assert_eq!(
            read("sdk-alias.js"),
            "export * from \"@bookclerk/plugin-sdk/workerd\";\n"
        );
        // `export *` leaves a default export out, so the SDK has none, and
        // a character past Latin-1 would double what V8 keeps of the source.
        assert!(!SDK_WORKERD_JS.contains("as default"));
        assert!(!SDK_WORKERD_JS.contains("export default"));
        assert!(SDK_WORKERD_JS.is_ascii());
    }

    #[test]
    fn materialize_does_not_append_python_flags() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default {};",
        );
        write_under(
            dir.path(),
            Path::new("modules").join("helper.py"),
            "print('py')\n",
        );
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
entrypoint = "default"

[capabilities.network]
mode = "deny"
"#,
        )
        .expect("js manifest with an on-disk .py still parses");
        let err = materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .err()
        .expect("must not append python flags");
        let message = format!("{err:#}");
        assert!(
            message.contains("undeclared Python file"),
            "disk-only .py must fail materialize: {message}"
        );

        let mut flagged = manifest;
        flagged
            .workerd
            .as_mut()
            .expect("workerd")
            .compatibility_flags = vec![
            "python_workers".to_string(),
            "disable_python_external_sdk".to_string(),
        ];
        let flagged_err = materialize(
            dir.path(),
            &flagged,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .err()
        .expect("both flags must not legalize a disk-only .py");
        let flagged_message = format!("{flagged_err:#}");
        assert!(
            flagged_message.contains("Python module"),
            "flags require a declared module: {flagged_message}"
        );
    }

    #[test]
    fn materialize_falls_back_when_compatibility_date_is_newer_than_pin() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits, WORKERD_PIN_COMPAT_DATE};

        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default {};",
        );
        // One day past the pin, so the boundary tracks every pin bump.
        let newer = chrono::NaiveDate::parse_from_str(WORKERD_PIN_COMPAT_DATE, "%Y-%m-%d")
            .expect("pin is a calendar date")
            .succ_opt()
            .expect("day after pin")
            .to_string();
        let manifest = PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "{newer}"
main_module = "index.js"
modules_dir = "modules"
entrypoint = "default"

[capabilities.network]
mode = "deny"
"#
        ))
        .expect("newer compatibility date still parses");
        let generated = materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .expect("newer date loads at the pin");
        let capnp = read_under(&generated.state_dir, &generated.config_path);
        let pinned = format!("compatibilityDate = \"{WORKERD_PIN_COMPAT_DATE}\"");
        assert!(
            capnp.contains(&pinned),
            "workerd config should run at the pin:\n{capnp}"
        );
        assert!(
            !capnp.contains(&newer),
            "requested date must not be passed to workerd:\n{capnp}"
        );
    }

    #[test]
    fn materialize_rejects_explicit_module_path_when_name_matches_another_file() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default {};",
        );
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
entrypoint = "default"

[[modules]]
name = "index.js"
path = "missing.js"
type = "js"

[capabilities.network]
mode = "deny"
"#,
        )
        .expect("conflicting path still parses");
        let err = materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .err()
        .expect("explicit path must be in the load set");
        let message = format!("{err:#}");
        assert!(
            message.contains("missing.js") && message.contains("not in the workerd load set"),
            "{message}"
        );
    }

    /// One workerd manifest body with `extra` spliced in before
    /// `[capabilities.network]`.
    fn workerd_manifest_with(extra: &str) -> String {
        format!(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
entrypoint = "default"

{extra}
[capabilities.network]
mode = "deny"
"#
        )
    }

    #[test]
    fn materialize_accepts_kv_namespaces() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        // KV bindings are served through the bridge at open time, so the
        // generated workerd config needs no static binding for them.
        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default { async fetch() { return new Response('ok'); } };\n",
        );
        let body = workerd_manifest_with(
            "[[kv_namespaces]]\nbinding = \"KV\"\n\n[[kv_namespaces]]\nbinding = \"CURSORS\"\nnamespace = \"sync.cursors\"\n",
        );
        let manifest = PluginManifest::parse(&body).expect("kv manifest");
        assert!(manifest.unimplemented_surface().is_none());
        materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .expect("kv materializes");
    }

    #[test]
    fn materialize_accepts_queue_producers_and_consumers() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        // Queue bindings are served through the bridge at open time, so the
        // generated workerd config needs no static binding for them.
        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default { async fetch() { return new Response('ok'); } };\n",
        );
        let body = workerd_manifest_with(
            "[[queues.producers]]\nbinding = \"MY_QUEUE\"\nqueue = \"jobs\"\n\n[[queues.consumers]]\nqueue = \"jobs\"\n",
        );
        let manifest = PluginManifest::parse(&body).expect("queue manifest");
        assert!(manifest.unimplemented_surface().is_none());
        materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .expect("queues materialize");
    }

    #[test]
    fn python_sdk_injects_db_value_module() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("plugin.py"),
            "from bookclerk_plugin_sdk.workerd import BookclerkEntrypoint\n",
        );
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "echo_py"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
compatibility_flags = ["python_workers", "disable_python_external_sdk"]
main_module = "plugin.py"
modules_dir = "modules"
entrypoint = "default"

[capabilities.network]
mode = "deny"
"#,
        )
        .expect("manifest");
        let generated = materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .expect("materialize");
        let capnp = read_under(&generated.state_dir, &generated.config_path);
        assert!(capnp.contains(SDK_PY_DB_VALUE_MODULE));
        assert!(capnp.contains("sdk-db-value.py"));
        assert!(capnp.contains(SDK_PY_LIMITS_MODULE));
        assert!(capnp.contains("sdk-limits.py"));
        let state_dir = &generated.state_dir;
        assert!(state_dir.join(".bookclerk/sdk-db-value.py").is_file());
        assert!(state_dir.join(".bookclerk/sdk-limits.py").is_file());
        // `db_value.py` imports `_capnp` and `_wire`; `workerd.py` imports
        // `plugin_migration` for the adapter's migration dispatch.
        for injected in SDK_PY_MODULES {
            assert!(
                capnp.contains(&format!(
                    r#"(name = "{}", pythonModule = embed ".bookclerk/{}")"#,
                    injected.module, injected.embed_file
                )),
                "{} is embedded",
                injected.module
            );
            assert!(
                state_dir
                    .join(".bookclerk")
                    .join(injected.embed_file)
                    .is_file(),
                "{} is written",
                injected.embed_file
            );
        }
    }

    /// In-package modules one Python SDK source imports at run time.
    ///
    /// Reads `from .x import`, `from . import x`, `from bookclerk_plugin_sdk.x
    /// import` and `import bookclerk_plugin_sdk.x`, at any indentation (lazy
    /// imports count), and skips the body of `if TYPE_CHECKING:` blocks,
    /// which never run.
    fn sdk_imports(source: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut type_checking_indent: Option<usize> = None;
        for line in source.lines() {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.len() - trimmed.len();
            if let Some(block) = type_checking_indent {
                if indent > block {
                    continue;
                }
                type_checking_indent = None;
            }
            if trimmed.starts_with("if TYPE_CHECKING:") {
                type_checking_indent = Some(indent);
                continue;
            }
            let module = if let Some(rest) = trimmed.strip_prefix("from . import ") {
                rest.split([' ', ',', '(']).next()
            } else if let Some(rest) = trimmed.strip_prefix("from .") {
                rest.split([' ', '.']).next()
            } else if let Some(rest) = trimmed.strip_prefix("from bookclerk_plugin_sdk.") {
                rest.split([' ', '.']).next()
            } else if let Some(rest) = trimmed.strip_prefix("import bookclerk_plugin_sdk.") {
                rest.split([' ', '.']).next()
            } else {
                None
            };
            if let Some(module) = module.filter(|m| !m.is_empty()) {
                out.push(format!("bookclerk_plugin_sdk/{module}.py"));
            }
        }
        out
    }

    #[test]
    fn sdk_imports_reads_every_import_form() {
        let source = "from .limits import X\n\
            from . import _abi as A\n\
            def f():\n    from bookclerk_plugin_sdk.db_value import Y\n\
            import bookclerk_plugin_sdk._wire\n\
            if TYPE_CHECKING:\n    from .abi import Z\n    from .workerd import W\n\
            from ._capnp import (\n    Q,\n)\n";
        assert_eq!(
            sdk_imports(source),
            [
                "bookclerk_plugin_sdk/limits.py",
                "bookclerk_plugin_sdk/_abi.py",
                "bookclerk_plugin_sdk/db_value.py",
                "bookclerk_plugin_sdk/_wire.py",
                "bookclerk_plugin_sdk/_capnp.py",
            ]
        );
    }

    #[test]
    fn python_sdk_injection_covers_the_import_closure() {
        // Walk the imports from the modules authors import (`workerd.py`,
        // `scan_page.py`, `object_store.py`, `tcp.py`, `fetch_stream.py`,
        // `storefront.py`, `html_tree.py`) and
        // require every module reached to be injected, so an isolate never
        // meets `ModuleNotFoundError` on an SDK path.
        let mut pending = vec![
            SDK_PY_WORKERD_MODULE.to_string(),
            SDK_PY_SCAN_PAGE_MODULE.to_string(),
            SDK_PY_OBJECT_STORE_MODULE.to_string(),
            SDK_PY_TCP_MODULE.to_string(),
            SDK_PY_FETCH_STREAM_MODULE.to_string(),
            SDK_PY_STOREFRONT_MODULE.to_string(),
            SDK_PY_HTML_TREE_MODULE.to_string(),
        ];
        let mut reached = std::collections::BTreeSet::new();
        while let Some(module) = pending.pop() {
            if !reached.insert(module.clone()) {
                continue;
            }
            let injected = SDK_PY_MODULES.iter().find(|m| m.module == module);
            assert!(
                injected.is_some(),
                "{module} is imported by the Python SDK but not injected into isolates"
            );
            pending.extend(injected.map_or_else(Vec::new, |m| sdk_imports(m.source)));
        }
        assert!(reached.contains(SDK_PY_WIRE_MODULE));
        assert!(reached.contains(SDK_PY_CAPNP_MODULE));
        assert!(reached.contains(SDK_PY_PLUGIN_MIGRATION_MODULE));
    }

    #[test]
    fn vendored_sdk_modules_are_not_packaged_twice() {
        for injected in SDK_PY_MODULES {
            assert!(is_legacy_sdk_embed(injected.module), "{}", injected.module);
        }
        assert!(is_legacy_sdk_embed("bookclerk_plugin_sdk\\_wire.py"));
        assert!(!is_legacy_sdk_embed("bookclerk_plugin_sdk/cli.py"));
        assert!(!is_legacy_sdk_embed("plugin.py"));
    }

    #[test]
    fn materialize_allows_nested_modules_and_double_dot_names() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        let dir = tempfile::tempdir().expect("tempdir");
        let rel = Path::new("dist").join("modules").join("nested");
        let _ = create_dir_under(dir.path(), &rel);
        write_under(dir.path(), rel.join("edition..2.js"), "export default {};");
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "nested"
runtime = "workerd"
entrypoints = ["cli"]
[workerd]
compatibility_date = "2026-08-01"
main_module = "nested/edition..2.js"
modules_dir = "dist/modules"
[capabilities.network]
mode = "deny"
"#,
        )
        .expect("manifest");
        let generated = materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "token",
            None,
        )
        .expect("materialize nested modules");
        let capnp = read_under(&generated.state_dir, &generated.config_path);
        assert!(
            capnp.contains(r#"name = "edition..2.js""#) || capnp.contains("edition..2.js"),
            "capnp missing double-dot module name:\n{capnp}"
        );
        assert!(
            capnp.contains("/dist/modules/nested/edition..2.js"),
            "capnp missing nested embed:\n{capnp}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn materialize_refuses_leaf_symlink_in_supplied_state_dir() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default {};",
        );
        let state = tempfile::tempdir().expect("state");
        let bookclerk = state.path().join(".bookclerk");
        fs::create_dir(&bookclerk).expect("bookclerk dir");
        let victim = dir.path().join("victim.js");
        fs::write(&victim, b"VICTIM").expect("victim");
        symlink(&victim, bookclerk.join("adapter.js")).expect("symlink");
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
[capabilities.network]
mode = "deny"
"#,
        )
        .expect("manifest");
        let err = match materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "token",
            Some(state.path()),
        ) {
            Ok(_) => panic!("leaf symlink must be refused"),
            Err(err) => err,
        };
        let msg = format!("{err:#}");
        assert!(
            msg.contains("symlink"),
            "expected symlink refusal, got {msg}"
        );
        assert_eq!(fs::read(&victim).expect("victim bytes"), b"VICTIM");
    }

    #[test]
    fn python_deny_never_unrestricted_internet() {
        assert_eq!(plugin_global_outbound(NetworkMode::Deny), "blocked");
        assert_eq!(plugin_global_outbound(NetworkMode::Outbound), "egress");
        let deny_domains = egress_domains_for(true, NetworkMode::Deny, &["api.example.com".into()]);
        assert_eq!(deny_domains, vec!["api.example.com".to_string()]);
        let outbound = egress_domains_for(true, NetworkMode::Outbound, &["api.example.com".into()]);
        assert!(outbound.contains(&"api.example.com".to_string()));
        for host in PYODIDE_EGRESS_HOSTS {
            assert!(
                outbound.iter().any(|d| d == *host),
                "missing Pyodide host {host}"
            );
        }
    }

    #[test]
    fn author_module_embeds_use_import_path_form() {
        // Cap'n Proto `/x` is import-path relative (same as `/workerd/workerd.capnp`),
        // not a filesystem absolute — so we must not emit `/home/.../modules/...`.
        let modules_prefix = "modules";
        let name = "plugin.py";
        let embed = format!("/{modules_prefix}/{name}");
        assert_eq!(embed, "/modules/plugin.py");
        assert!(!embed.contains("home"));
        assert!(ListenSpec::Inherited
            .workerd_socket_line()
            .contains(r#"(name = "rpc""#));
        assert!(!ListenSpec::Inherited
            .workerd_socket_line()
            .contains("address"));
    }

    #[test]
    fn egress_policy_json_includes_clamped_subrequests() {
        use bookclerk_plugin_manifest::{EgressPolicy, NetworkMode, WorkerdLimits};

        let limits = WorkerdLimits {
            cpu_ms: Some(30_000),
            subrequests: Some(50),
        }
        .effective();
        let policy = EgressPolicy {
            mode: NetworkMode::Outbound,
            domains: vec!["api.example.com".into()],
            max_redirects: 10,
            subrequests: Some(limits.subrequests),
            ..EgressPolicy::deny()
        };
        let v = policy.to_policy_json();
        assert_eq!(v["subrequests"], 50);
        assert_eq!(v["maxRedirects"], 10);

        let capped = WorkerdLimits {
            cpu_ms: None,
            subrequests: Some(50_000),
        }
        .effective();
        assert_eq!(capped.subrequests, WorkerdLimits::MAX_SUBREQUESTS);
    }

    #[test]
    fn reported_tcp_binds_port_zero_and_wraps_isolate_output() {
        let reported = ListenSpec::ReportedTcp;
        assert!(reported.reports_port());
        assert_eq!(reported.port(), None);
        assert_eq!(reported.client_base_url(), None);
        assert!(reported
            .workerd_socket_line()
            .contains(r#"address = "127.0.0.1:0""#));
        let inherited = ListenSpec::Inherited;
        assert!(!inherited.reports_port());
        assert_eq!(inherited.port(), None);
        assert_eq!(inherited.client_base_url(), None);
        assert!(!ListenSpec::TcpLoopback(9).reports_port());

        // Both generated configs turn on structured logging exactly when
        // workerd reports its port, so isolate output cannot pose as a
        // control message on the shared stdout.
        let structured = "logging = (structuredLogging = true),";
        for (listen, wants_structured) in [
            (ListenSpec::ReportedTcp, true),
            (ListenSpec::Inherited, false),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let generated = materialize_native_backend(
                dir.path(),
                &native_manifest(),
                &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
                bookclerk_plugin_manifest::WorkerdLimits::default().effective(),
                listen.clone(),
                Some("127.0.0.1:9"),
                "token",
                None,
            )
            .expect("materialize native");
            let capnp = read_under(&generated.state_dir, &generated.config_path);
            assert_eq!(capnp.contains(structured), wants_structured, "{capnp}");

            let dir = tempfile::tempdir().expect("tempdir");
            let _modules = create_dir_under(dir.path(), "modules");
            write_under(
                dir.path(),
                Path::new("modules").join("index.js"),
                "export default {};",
            );
            let manifest = bookclerk_plugin_manifest::PluginManifest::parse(
                r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
[capabilities.network]
mode = "deny"
"#,
            )
            .expect("manifest");
            let generated = materialize(
                dir.path(),
                &manifest,
                &EgressProxy::from_manifest(&manifest),
                bookclerk_plugin_manifest::WorkerdLimits::default().effective(),
                listen,
                None,
                "token",
                None,
            )
            .expect("materialize");
            let capnp = read_under(&generated.state_dir, &generated.config_path);
            assert_eq!(capnp.contains(structured), wants_structured, "{capnp}");
        }
    }

    #[test]
    fn isolate_egress_leaves_only_through_the_launcher_relay() {
        use bookclerk_plugin_manifest::{EgressPolicy, NetworkMode, PluginManifest, WorkerdLimits};

        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
[capabilities.network]
mode = "outbound"
domains = ["api.example.com"]
"#,
        )
        .expect("manifest");
        let mut policy = EgressPolicy::from_manifest(&manifest);
        policy.mode = NetworkMode::Outbound;
        let generate = |egress: EgressProxy| {
            let dir = tempfile::tempdir().expect("tempdir");
            let _modules = create_dir_under(dir.path(), "modules");
            write_under(
                dir.path(),
                std::path::Path::new("modules/index.js"),
                "export default {};",
            );
            let generated = materialize(
                dir.path(),
                &manifest,
                &egress,
                WorkerdLimits::default().effective(),
                ListenSpec::TcpLoopback(0),
                None,
                "token",
                None,
            )
            .expect("materialize");
            read_under(&generated.state_dir, &generated.config_path)
        };

        let relayed =
            generate(EgressProxy::from_policy(policy.clone()).with_relay("unix-abstract:egress"));
        assert!(
            relayed.contains(
                r#"(name = "hostegress", external = (address = "unix-abstract:egress", http = (style = proxy))),"#
            ),
            "{relayed}"
        );
        assert!(
            relayed.contains(r#"globalOutbound = "hostegress""#),
            "the egress worker's only way out is the relay: {relayed}"
        );
        // workerd itself never opens an IP socket: no network service, so
        // no DNS, no TLS and no address allowlist inside workerd (the host
        // resolves and checks every tunnel).
        assert!(!relayed.contains(r#"(name = "internet""#), "{relayed}");
        assert!(!relayed.contains("\"public\""), "{relayed}");
        assert!(!relayed.contains("trustBrowserCas"), "{relayed}");
        assert!(
            relayed.contains(r#"compatibilityFlags = ["experimental"]"#),
            "egress worker must opt into inbound CONNECT: {relayed}"
        );
        assert_eq!(WORKERD_SERVE_EXPERIMENTAL, "--experimental");

        // No relay (network denied): nothing leaves.
        let denied = generate(EgressProxy::from_policy(policy));
        assert!(!denied.contains("hostegress"), "{denied}");
        assert!(!denied.contains(r#"(name = "internet""#), "{denied}");
        assert!(denied.contains(r#"globalOutbound = "blocked""#), "{denied}");
    }

    fn socket_names(capnp: &str) -> Vec<String> {
        let start = capnp.find("sockets = [").expect("sockets block");
        let block = &capnp[start..];
        let end = block.find(']').expect("sockets close");
        let block = &block[..end];
        block
            .split("name = \"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next().map(str::to_string))
            .collect()
    }

    fn plugin_worker_outbound(capnp: &str) -> &str {
        let start = capnp.find("const pluginWorker").expect("pluginWorker");
        let after = &capnp[start + "const pluginWorker".len()..];
        let end = after.find("const ").unwrap_or(after.len());
        let block = &after[..end];
        if block.contains("globalOutbound = \"blocked\"") {
            "blocked"
        } else if block.contains("globalOutbound = \"egress\"") {
            "egress"
        } else if block.contains("globalOutbound = \"internet\"") {
            "internet"
        } else {
            "missing"
        }
    }

    fn materialize_capnp(flags: &[&str], mode: NetworkMode) -> String {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default {};",
        );
        let flags_toml = flags
            .iter()
            .map(|f| format!("{f:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let network_toml = match mode {
            NetworkMode::Deny => "mode = \"deny\"".to_string(),
            NetworkMode::Outbound => "mode = \"outbound\"\ndomains = [\"example.com\"]".to_string(),
        };
        let manifest = PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "echo"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
compatibility_flags = [{flags_toml}]
main_module = "index.js"
modules_dir = "modules"
entrypoint = "default"

[capabilities.network]
{network_toml}
"#
        ))
        .expect("manifest");
        let generated = materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(match mode {
                NetworkMode::Deny => bookclerk_plugin_manifest::EgressPolicy::deny(),
                NetworkMode::Outbound => {
                    bookclerk_plugin_manifest::EgressPolicy::from_manifest(&manifest)
                }
            }),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            None,
            "test-bridge-token",
            None,
        )
        .expect("materialize");
        read_under(&generated.state_dir, &generated.config_path)
    }

    #[test]
    fn deny_workerd_config_exposes_only_rpc_socket_for_compat_flags() {
        use bookclerk_plugin_manifest::NetworkMode;

        // Unknown flags are rejected at parse. An empty JS flag list must not add sockets.
        let capnp = materialize_capnp(&[], NetworkMode::Deny);
        assert_eq!(socket_names(&capnp), vec!["rpc".to_string()]);
        assert_eq!(plugin_worker_outbound(&capnp), "blocked");
        assert!(
            !capnp.contains("hostWorker") && !capnp.contains("host_stub"),
            "no HOST reverse channel may be materialized"
        );
        assert!(
            capnp.contains("const bridgeWorker") && capnp.contains(r#"(name = "rpc""#),
            "rpc socket must target the bridge"
        );
        let sockets = capnp
            .split("sockets = [")
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .unwrap_or("");
        assert!(
            !sockets.contains("address"),
            "inherited rpc socket must not bind a second address: {sockets}"
        );
    }

    #[test]
    fn granted_addr_binds_adapter_not_author_plugin() {
        use bookclerk_plugin_manifest::{PluginManifest, WorkerdLimits};

        let dir = tempfile::tempdir().expect("tempdir");
        let _modules = create_dir_under(dir.path(), "modules");
        write_under(
            dir.path(),
            Path::new("modules").join("index.js"),
            "export default {};",
        );
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "stream_fixture"
runtime = "workerd"
entrypoints = ["storage"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
entrypoint = "default"

[capabilities.network]
mode = "deny"
"#,
        )
        .expect("manifest");
        let generated = materialize(
            dir.path(),
            &manifest,
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            Some("unix:/tmp/granted.sock"),
            "test-bridge-token",
            None,
        )
        .expect("materialize");
        let capnp = read_under(&generated.state_dir, &generated.config_path);
        assert!(
            capnp.contains(r#"(name = "granted", external = (address = "unix:/tmp/granted.sock""#),
            "missing granted external:\n{capnp}"
        );
        let plugin = capnp
            .split("const pluginWorker")
            .nth(1)
            .and_then(|rest| rest.split("const ").next())
            .unwrap_or("");
        assert!(
            !plugin.contains(r#"(name = "GRANTED", service = "granted")"#)
                && !plugin.contains(r#"(name = "BRIDGE_TOKEN""#),
            "author plugin worker must not receive adapter-private bindings:\n{plugin}"
        );
        let adapter = capnp
            .split("const adapterWorker")
            .nth(1)
            .and_then(|rest| rest.split("const ").next())
            .unwrap_or("");
        assert!(
            adapter.contains(r#"(name = "GRANTED", service = "granted")"#)
                && adapter.contains(r#"(name = "BRIDGE_TOKEN""#)
                && adapter.contains(r#"(name = "PLUGIN", service = "plugin")"#),
            "adapter worker must fetch GRANTED and wrap PLUGIN:\n{adapter}"
        );
        let bridge = capnp.split("const bridgeWorker").nth(1).unwrap_or("");
        assert!(
            bridge.contains(r#"(name = "PLUGIN", service = "adapter")"#),
            "bridge must bind PLUGIN to the adapter:\n{bridge}"
        );
        assert!(
            !bridge.contains(r#"(name = "GRANTED", service = "granted")"#),
            "bridge must not bind GRANTED:\n{bridge}"
        );
    }

    #[test]
    fn entrypoint_and_binding_seams_exist_without_executor() {
        let src = EntrypointSource::AuthorModules {
            modules_dir: "modules".into(),
            main_module: "index.js".into(),
            entrypoint: None,
        };
        let _ = BindingSpec {
            name: "GRANTED".into(),
            target: BindingTarget::IsolateService {
                service: "granted".into(),
            },
        };
        match src {
            EntrypointSource::AuthorModules { main_module, .. } => {
                assert_eq!(main_module, "index.js");
            }
            EntrypointSource::GeneratedBackendProxy { .. } => panic!("unexpected proxy"),
        }
        let (proxy, bindings) = generated_backend_proxy_plan();
        match proxy {
            EntrypointSource::GeneratedBackendProxy {
                module_source,
                entrypoint,
            } => {
                assert!(module_source.contains("wrapPluginFromNative"));
                assert!(!module_source.contains("wrapPluginFromBinding"));
                assert_eq!(entrypoint, "default");
            }
            EntrypointSource::AuthorModules { .. } => panic!("expected generated proxy"),
        }
        assert!(bindings.iter().any(|b| b.name == "GRANTED"));
        assert!(
            !bindings.iter().any(|b| b.name == "PLUGIN_BACKEND"),
            "native-behind-workerd adapter has no data-plane binding"
        );
        assert!(
            !bindings.iter().any(|b| b.name == "PLUGIN"),
            "native-behind-workerd adapter must not bind an author PLUGIN isolate"
        );
    }

    #[test]
    fn native_backend_materialize_does_not_need_author_modules() {
        let dir = tempfile::tempdir().expect("tempdir");
        let generated = materialize_native_backend(
            dir.path(),
            &native_manifest(),
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            bookclerk_plugin_manifest::WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            Some("unix:/tmp/granted.sock"),
            "token",
            None,
        )
        .expect("materialize native");
        let capnp = read_under(&generated.state_dir, &generated.config_path);
        assert!(
            !capnp.contains("PLUGIN_BACKEND") && !capnp.contains("nativeBackend"),
            "native-behind-workerd must not bind a data-plane service:\n{capnp}"
        );
        let adapter = capnp
            .split("const adapterWorker")
            .nth(1)
            .and_then(|rest| rest.split("const ").next())
            .unwrap_or("");
        assert!(
            adapter.contains(r#"(name = "PLUGIN_DESCRIBE", json = ""#)
                && adapter.contains(r#"(name = "GRANTED", service = "granted")"#)
                && adapter.contains(r#"(name = "BRIDGE_TOKEN""#),
            "native adapter owns the control plane (PLUGIN_DESCRIBE / GRANTED / BRIDGE_TOKEN):\n{adapter}"
        );
        assert!(
            adapter.contains(r#"\"entrypoints\":[\"storage\"]"#),
            "PLUGIN_DESCRIBE carries the manifest capabilities:\n{adapter}"
        );
        assert!(
            !adapter.contains(r#"(name = "PLUGIN","#),
            "native adapter must not bind an author PLUGIN isolate:\n{adapter}"
        );
        assert!(
            !capnp.contains("const pluginWorker"),
            "native-behind-workerd must not require an author plugin isolate:\n{capnp}"
        );
        assert!(!dir.path().join("modules").is_dir());
        // The native guest reaches the network only through the host's
        // CONNECT proxy; workerd here has no way out at all.
        assert!(
            !capnp.contains(r#"(name = "internet""#) && !capnp.contains("\"public\""),
            "native-behind-workerd has no open network service:\n{capnp}"
        );
        assert!(!capnp.contains("hostegress"), "{capnp}");
    }

    #[test]
    fn long_temp_prefix_can_overflow_sockaddr_un() {
        // Long checkout-relative temp prefix + plugin-state fs_id + workerd leaf.
        // Absolute pathname sockets overflow Linux sun_path (108); the
        // launcher uses unix-abstract / relative names instead (see unix_bind).
        let scratch = PathBuf::from(
            "/home/runner/work/bookclerk/bookclerk/.tmp/.tmpOjHB9L/plugin-state/pk-6fbbb9ca1420cebb/tmp",
        );
        let dir = scratch.join(workerd_state_leaf(
            &scratch.join("plugin-root"),
            &"f".repeat(SESSION_NONCE_HEX),
        ));
        let granted = dir.join("granted.sock");
        assert!(
            granted.to_string_lossy().len() >= 108,
            "fixture must model the GHA overflow: {} ({} bytes)",
            granted.display(),
            granted.to_string_lossy().len()
        );
    }

    #[test]
    fn granted_unix_abstract_survives_capnp() {
        use bookclerk_plugin_manifest::WorkerdLimits;

        let dir = tempfile::tempdir().expect("tempdir");
        let generated = materialize_native_backend(
            dir.path(),
            &native_manifest(),
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            Some("unix-abstract:bc-g-deadbeefcafebabe"),
            "test-bridge-token",
            None,
        )
        .expect("materialize");
        let capnp = read_under(&generated.state_dir, &generated.config_path);
        assert!(
            capnp.contains(
                r#"(name = "granted", external = (address = "unix-abstract:bc-g-deadbeefcafebabe""#
            ),
            "unix-abstract GRANTED must round-trip into workerd config:\n{capnp}"
        );
    }

    #[test]
    fn concurrent_materialize_same_plugin_root_uses_distinct_state_dirs() {
        use std::collections::HashSet;

        let plugin = tempfile::tempdir().expect("plugin");
        let n = 16;
        let handles: Vec<_> = (0..n)
            .map(|_| {
                let root = plugin.path().to_path_buf();
                std::thread::spawn(move || {
                    materialize_native_backend(
                        &root,
                        &native_manifest(),
                        &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
                        bookclerk_plugin_manifest::WorkerdLimits::default().effective(),
                        ListenSpec::Inherited,
                        Some("unix:/tmp/granted.sock"),
                        "token",
                        None,
                    )
                })
            })
            .collect();
        let mut dirs = Vec::new();
        for handle in handles {
            let generated = handle.join().expect("join").expect("materialize");
            dirs.push(generated.state_dir);
        }
        let unique: HashSet<_> = dirs.iter().cloned().collect();
        assert_eq!(
            unique.len(),
            n,
            "concurrent sessions of the same plugin root must not share a state dir"
        );
        for dir in &dirs {
            assert!(
                dir.join("workerd-config.capnp").is_file(),
                "missing config in {}",
                dir.display()
            );
            let state = test_fs_path(dir);
            let _ = std::fs::remove_dir_all(&state);
        }
    }

    #[test]
    fn concurrent_materialize_does_not_clobber_shared_tmpdir() {
        use bookclerk_plugin_manifest::NetworkMode;

        let handles: Vec<_> = (0..8)
            .map(|i| {
                std::thread::spawn(move || {
                    if i % 2 == 0 {
                        let capnp = materialize_capnp(&[], NetworkMode::Deny);
                        assert!(
                            capnp.contains(r#"(name = "rpc""#),
                            "deny config missing rpc socket"
                        );
                        assert!(
                            !capnp.contains(r#"(name = "granted""#),
                            "deny config must not grow a granted socket"
                        );
                    } else {
                        let dir = tempfile::tempdir().expect("tempdir");
                        let generated = materialize_native_backend(
                            dir.path(),
                            &native_manifest(),
                            &EgressProxy::from_policy(
                                bookclerk_plugin_manifest::EgressPolicy::deny(),
                            ),
                            bookclerk_plugin_manifest::WorkerdLimits::default().effective(),
                            ListenSpec::Inherited,
                            Some("unix:/tmp/granted.sock"),
                            "token",
                            None,
                        )
                        .expect("materialize native");
                        let capnp = read_under(&generated.state_dir, &generated.config_path);
                        assert!(
                            capnp.contains(r#"(name = "PLUGIN_DESCRIBE", json = ""#)
                                && !capnp.contains("const pluginWorker"),
                            "native config clobbered:\n{capnp}"
                        );
                        let state = test_fs_path(&generated.state_dir);
                        let _ = std::fs::remove_dir_all(&state);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("worker panicked");
        }
    }

    #[cfg(unix)]
    #[test]
    fn workerd_session_dir_is_0700_and_config_is_0600() {
        use std::os::unix::fs::PermissionsExt;

        let plugin = tempfile::tempdir().expect("plugin");
        let generated = materialize_native_backend(
            plugin.path(),
            &native_manifest(),
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            bookclerk_plugin_manifest::WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            Some("unix:/tmp/granted.sock"),
            "token",
            None,
        )
        .expect("materialize");
        let state_path = test_fs_path(&generated.state_dir);
        let dir_mode = std::fs::metadata(&state_path)
            .expect("dir meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            dir_mode,
            0o700,
            "session dir {}",
            generated.state_dir.display()
        );
        let cfg_path = test_fs_path(&generated.config_path);
        let cfg_mode = std::fs::metadata(&cfg_path)
            .expect("cfg meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            cfg_mode,
            0o600,
            "config {}",
            generated.config_path.display()
        );
        let state = test_fs_path(&generated.state_dir);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_state_dir_chmods_existing_session_dir() {
        use std::os::unix::fs::PermissionsExt;

        let plugin = tempfile::tempdir().expect("plugin");
        let session = tempfile::tempdir().expect("session");
        let session_path = test_fs_path(session.path());
        std::fs::set_permissions(&session_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod 0755");
        let generated = materialize_native_backend(
            plugin.path(),
            &native_manifest(),
            &EgressProxy::from_policy(bookclerk_plugin_manifest::EgressPolicy::deny()),
            bookclerk_plugin_manifest::WorkerdLimits::default().effective(),
            ListenSpec::Inherited,
            Some("unix:/tmp/granted.sock"),
            "token",
            Some(session.path()),
        )
        .expect("materialize");
        let session_path = test_fs_path(session.path());
        let dir_mode = std::fs::metadata(&session_path)
            .expect("dir meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            dir_mode, 0o700,
            "existing session dir must be tightened to 0700"
        );
        let cfg_path = test_fs_path(&generated.config_path);
        let cfg_mode = std::fs::metadata(&cfg_path)
            .expect("cfg meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(cfg_mode, 0o600);
    }

    #[test]
    fn validate_host_state_dir_requires_absolute_dir_under_tmpdir() {
        // Pass the fixture as the temp root. Setting process TMPDIR makes
        // parallel tests nest their temp dirs inside a directory this test deletes.
        let tmp = tempfile::tempdir().expect("tmp");
        let session = tmp.path().join("session-ab12");
        std::fs::create_dir(&session).expect("mkdir");
        let canon = validate_host_state_dir_under(&session, tmp.path()).expect("valid session");
        assert!(canon.ends_with("session-ab12"));

        let escaped = tmp.path().parent().expect("parent").join("outside-session");
        std::fs::create_dir_all(&escaped).expect("outside");
        let err = validate_host_state_dir_under(&escaped, tmp.path()).expect_err("escape");
        assert!(
            err.to_string().contains("not under the process temp root"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&escaped);

        let err = validate_host_state_dir_under(Path::new("relative/session"), tmp.path())
            .expect_err("relative");
        assert!(err.to_string().contains("absolute"), "{err}");
    }
}
