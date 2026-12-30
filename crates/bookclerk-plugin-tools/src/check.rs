//! `bookclerk-plugin check` and optional workerd embed sync.
//!
//! Audience: authors validating on-disk plugin layout before packaging or
//! loading. Library entry points back the `bookclerk-plugin check` and
//! `sync-embed` subcommands.

use std::path::{Path, PathBuf};

use bookclerk_plugin_manifest::{
    apply_author_compatibility_date, module_load_key, parse, validate_author_compatibility_flags,
    workerd_module_is_embedded, Entrypoint, PluginManifest, PluginRuntimeKind,
};

use bookclerk_plugin_sdk::{Result, SdkError};

/// Validates `plugin.toml` and the on-disk layout under `plugin_dir`.
///
/// Checks embedded logo paths, native `command` presence when
/// `.require-binary` is set, and workerd `modules_dir` / `main_module` plus the
/// api_version 3 author-model heuristics of [`check_main_module_source`].
///
/// # Arguments
///
/// * `plugin_dir` - Directory containing `plugin.toml` (usually `.` or the
///   staged plugin root).
///
/// # Returns
///
/// Human-readable success line (`ok id=… kind=… runtime=…`) for CLI stdout.
///
/// # Errors
///
/// Returns [`SdkError`] when the manifest is missing/invalid, required files
/// are absent, or a workerd main module fails the author-model heuristics
/// (removed `BookclerkPlugin`, bare `WorkerEntrypoint`, missing entrypoint class).
pub fn check_plugin(plugin_dir: &Path) -> Result<String> {
    let toml_path = plugin_dir.join("plugin.toml");
    let text = std::fs::read_to_string(&toml_path)
        .map_err(|e| SdkError::message(format!("read {}: {e}", toml_path.display())))?;
    let manifest = parse(&text).map_err(|e| SdkError::message(e.to_string()))?;
    manifest
        .package_version()
        .map_err(|e| SdkError::message(e.to_string()))?;

    let reached = manifest.notification_hosts_requested();
    if !reached.is_empty() {
        eprintln!(
            "warning: plugin.toml asks to reach chat, push or mail services ({}) without the \
             `notifier` entrypoint; its consent screen will say it can send messages outside \
             Bookclerk. Declare `[[notifications.types]]` and raise them through `env.NOTIFY` \
             instead.",
            reached.join(", ")
        );
    }

    if manifest.requires_every_scope() {
        eprintln!(
            "warning: plugin.toml says the plugin cannot run without any of its [events] and \
             [bindings] rows, so an Administrator can only accept them all or leave the plugin off. Mark only \
             the ones it cannot do without as `required`."
        );
    }

    if let Some(logo) = manifest.logo.as_deref() {
        let kind = bookclerk_plugin_manifest::validate_logo(logo)
            .map_err(|e| SdkError::message(e.to_string()))?;
        if let bookclerk_plugin_manifest::LogoKind::EmbeddedPath(rel) = kind {
            let path = plugin_dir.join(&rel);
            if !path.is_file() {
                return Err(SdkError::message(format!(
                    "embedded logo missing: {}",
                    path.display()
                )));
            }
        }
    }

    match manifest.runtime {
        PluginRuntimeKind::Native => {
            let Some(cmd) = manifest.command.as_ref() else {
                return Err(SdkError::message("native plugin missing command"));
            };
            let resolved = resolve_plugin_path(plugin_dir, cmd);
            if !resolved.exists() && plugin_dir.join(".require-binary").exists() {
                return Err(SdkError::message(format!(
                    "native command not found: {}",
                    resolved.display()
                )));
            }
        }
        PluginRuntimeKind::Data => {
            packaged_theme(plugin_dir, &manifest)?;
        }
        PluginRuntimeKind::Workerd => {
            let w = manifest
                .workerd
                .as_ref()
                .ok_or_else(|| SdkError::message("workerd config missing"))?;
            if let Ok(applied) = apply_author_compatibility_date(&w.compatibility_date) {
                if let Some(warning) = applied.warning {
                    eprintln!("{warning}");
                }
            }
            let modules_dir = plugin_dir.join(&w.modules_dir);
            if !modules_dir.is_dir() {
                return Err(SdkError::message(format!(
                    "workerd modules_dir missing: {}",
                    modules_dir.display()
                )));
            }
            let main = modules_dir.join(&w.main_module);
            if !main.is_file() {
                return Err(SdkError::message(format!(
                    "workerd main_module missing: {}",
                    main.display()
                )));
            }
            let main_lower = w.main_module.to_ascii_lowercase();
            let language = if main_lower.ends_with(".js") || main_lower.ends_with(".mjs") {
                Some(MainModuleLanguage::Js)
            } else if main_lower.ends_with(".py") {
                Some(MainModuleLanguage::Python)
            } else {
                None
            };
            if let Some(language) = language {
                let src = std::fs::read_to_string(&main).unwrap_or_default();
                check_main_module_source(&w.main_module, &src, &manifest.entrypoints, language)?;
            }
            enforce_workerd_load_set(&manifest, &modules_dir)?;
            for warning in
                crate::binding_scan::binding_warnings(&manifest, &author_sources(&modules_dir)?)
            {
                eprintln!("{warning}");
            }
        }
    }

    Ok(format!(
        "ok id={} family={} entrypoints=[{}] runtime={:?}",
        manifest.id,
        manifest.primary_family().as_str(),
        manifest
            .entrypoints
            .iter()
            .map(|e| e.wire_name())
            .collect::<Vec<_>>()
            .join(","),
        manifest.runtime
    ))
}

/// Reads and checks the theme of a `runtime = "data"` package.
///
/// # Errors
///
/// Returns [`SdkError`] when the manifest has no `[theme]`, a file is
/// missing or a link, or the theme breaks a rule of its format.
pub(crate) fn packaged_theme(
    plugin_dir: &Path,
    manifest: &PluginManifest,
) -> Result<bookclerk_theme::PackagedTheme> {
    let theme = manifest
        .theme
        .as_ref()
        .ok_or_else(|| SdkError::message("theme config missing"))?;
    let name = manifest.name.as_deref().unwrap_or(&manifest.id);
    bookclerk_theme::PackagedTheme::read(plugin_dir, &theme.file, name)
        .map_err(|err| SdkError::message(err.to_string()))
}

/// Requires every `[[modules]]` row to be a file the modules walk embeds.
/// Python flags follow the manifest declaration. A `.py` file the walk finds
/// but the manifest does not declare fails even when both flags are set. An
/// explicit `path` must be in the load set; `name` is the source only when
/// `path` is omitted.
///
/// # Errors
///
/// Returns [`SdkError`] when a row is missing, a symlink is present, Python
/// flags disagree with the manifest, or a `.py` file is not declared.
fn enforce_workerd_load_set(manifest: &PluginManifest, modules_dir: &Path) -> Result<()> {
    let load_set = collect_author_module_keys(modules_dir)?;
    let modules_dir_name = manifest
        .workerd
        .as_ref()
        .map(|w| w.modules_dir.as_str())
        .unwrap_or("modules");
    for module in &manifest.modules {
        // An explicit path is the file to embed. `name` is only the source when
        // `path` was omitted, so a typoed path cannot pass because `name` exists.
        let path = if module.path.is_empty() {
            module.name.as_str()
        } else {
            module.path.as_str()
        };
        let key = module_load_key(modules_dir_name, path);
        let loaded = !key.is_empty() && load_set.iter().any(|have| have == &key);
        if !loaded {
            if workerd_module_is_embedded(path) {
                return Err(SdkError::message(format!(
                    "plugin.toml: [[modules]] `{path}` is not in the workerd load set"
                )));
            }
            return Err(SdkError::message(format!(
                "plugin.toml: [[modules]] `{path}` is not implemented yet"
            )));
        }
    }
    let disk_python = load_set
        .iter()
        .any(|name| name.to_ascii_lowercase().ends_with(".py"));
    if let Some(w) = manifest.workerd.as_ref() {
        validate_author_compatibility_flags(&w.compatibility_flags, manifest.declares_python())
            .map_err(|err| SdkError::message(err.to_string()))?;
        if disk_python && !manifest.declares_python() {
            return Err(SdkError::message(
                "plugin.toml: undeclared Python file in the workerd modules tree",
            ));
        }
    }
    Ok(())
}

/// The JavaScript and Python modules under `modules_dir`, with the language of
/// each. One that is not UTF-8 is left out: the loader refuses it later.
///
/// # Errors
///
/// Returns [`SdkError`] when the tree cannot be read or holds a symlink.
fn author_sources(modules_dir: &Path) -> Result<Vec<(MainModuleLanguage, String)>> {
    let mut sources = Vec::new();
    for key in collect_author_module_keys(modules_dir)? {
        let lower = key.to_ascii_lowercase();
        let language = if lower.ends_with(".js") || lower.ends_with(".mjs") {
            MainModuleLanguage::Js
        } else if lower.ends_with(".py") {
            MainModuleLanguage::Python
        } else {
            continue;
        };
        if let Ok(source) = std::fs::read_to_string(modules_dir.join(&key)) {
            sources.push((language, source));
        }
    }
    Ok(sources)
}

/// Relative keys of embeddable files under `modules_dir`. Symlinks are refused.
fn collect_author_module_keys(modules_dir: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    collect_author_module_keys_inner(modules_dir, modules_dir, &mut out)?;
    Ok(out)
}

/// Recursive walk used by [`collect_author_module_keys`].
fn collect_author_module_keys_inner(dir: &Path, root: &Path, out: &mut Vec<String>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|err| {
        SdkError::message(format!(
            "read workerd modules tree {}: {err}",
            dir.display()
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| SdkError::message(format!("read modules entry: {err}")))?;
        let file_type = entry
            .file_type()
            .map_err(|err| SdkError::message(format!("stat {}: {err}", entry.path().display())))?;
        if file_type.is_symlink() {
            return Err(SdkError::message(format!(
                "refusing symlink in workerd modules tree: {}",
                entry.path().display()
            )));
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_author_module_keys_inner(&path, root, out)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if !workerd_module_is_embedded(&file_name) {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(path.as_path());
        out.push(rel.to_string_lossy().replace('\\', "/"));
    }
    Ok(())
}

/// Source language of a workerd `main_module`, chosen by file extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainModuleLanguage {
    /// `.js` / `.mjs` module authored against `@bookclerk/plugin-sdk/workerd`.
    Js,
    /// `.py` Python Worker authored against `bookclerk_plugin_sdk.workerd`.
    Python,
}

/// Exported class name the v3 author model expects for a named entrypoint
/// (`storefront` → `Storefront`, `databaseAdapter` → `DatabaseAdapter`).
///
/// # Arguments
///
/// * `entrypoint` - Named entrypoint from `plugin.toml`.
///
/// # Returns
///
/// Class name the adapter isolate resolves through `PLUGIN_<ENTRYPOINT>`.
#[must_use]
pub fn entrypoint_export_class(entrypoint: Entrypoint) -> String {
    let wire = entrypoint.wire_name();
    let mut chars = wire.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// True when `src` contains `needle` delimited by non-identifier characters.
fn contains_word(src: &str, needle: &str) -> bool {
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    let mut from = 0;
    while let Some(pos) = src[from..].find(needle) {
        let start = from + pos;
        let end = start + needle.len();
        let before_ok = start == 0 || !src[..start].chars().next_back().is_some_and(is_ident);
        let after_ok = !src[end..].chars().next().is_some_and(is_ident);
        if before_ok && after_ok {
            return true;
        }
        from = end;
    }
    false
}

/// True when a JS module exports `class` (`export class Cls` or `export { …, Cls, … }`).
fn js_exports_class(src: &str, class: &str) -> bool {
    let mut from = 0;
    while let Some(pos) = src[from..].find("export") {
        let after = &src[from + pos + "export".len()..];
        let trimmed = after.trim_start();
        let class_rest = trimmed.strip_prefix("class").filter(|rest| {
            after.starts_with(char::is_whitespace) && rest.starts_with(char::is_whitespace)
        });
        if let Some(rest) = class_rest {
            let rest = rest.trim_start();
            if rest.starts_with(class)
                && !rest[class.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
            {
                return true;
            }
        } else if let Some(rest) = trimmed.strip_prefix('{') {
            if let Some(close) = rest.find('}') {
                if contains_word(&rest[..close], class) {
                    return true;
                }
            }
        }
        from += pos + "export".len();
    }
    false
}

/// True when a Python module defines `class Cls(` at column zero, with any
/// spaces or tabs after `class` and before the parenthesis.
fn py_defines_class(src: &str, class: &str) -> bool {
    const BLANK: [char; 2] = [' ', '\t'];
    src.lines().any(|line| {
        line.strip_prefix("class")
            .filter(|rest| rest.starts_with(BLANK))
            .and_then(|rest| rest.trim_start_matches(BLANK).strip_prefix(class))
            .is_some_and(|rest| rest.trim_start_matches(BLANK).starts_with('('))
    })
}

/// Checks a workerd main module against the api_version 3 author model.
///
/// Mirrors `checkMainModuleSource` in the TypeScript SDK and
/// `check_main_module_source` in the Python SDK: the module must import the
/// SDK, must not reference the removed `BookclerkPlugin` base, must not
/// subclass bare `WorkerEntrypoint`, and must export (JS) or define (Python)
/// one class per named entrypoint in `entrypoints`.
///
/// # Arguments
///
/// * `main_name` - Module file name used in error messages.
/// * `src` - Module source text.
/// * `entrypoints` - Named entrypoints declared in `plugin.toml`.
/// * `language` - Module language chosen from the file extension.
///
/// # Errors
///
/// Returns [`SdkError`] describing the first violated rule.
pub fn check_main_module_source(
    main_name: &str,
    src: &str,
    entrypoints: &[Entrypoint],
    language: MainModuleLanguage,
) -> Result<()> {
    const BASE: &str = "BookclerkEntrypoint";
    if src.contains("BookclerkPlugin") {
        return Err(SdkError::message(format!(
            "{main_name}: `BookclerkPlugin` was removed in api_version 3; extend `{BASE}` \
             (default export with event()/job() triggers) and export named entrypoint classes \
             (Storefront, Storage, RemoteLibrary, DatabaseAdapter, Cli, Oidc, Metadata, MediaDownload, \
             MetadataFiles, Notifier, Ai)"
        )));
    }
    match language {
        MainModuleLanguage::Js => {
            let uses_package = src.contains("@bookclerk/plugin-sdk") || src.contains(BASE);
            if !uses_package {
                return Err(SdkError::message(format!(
                    "{main_name}: import {BASE} from \"@bookclerk/plugin-sdk/workerd\" \
                     (or \"@bookclerk/plugin-sdk\")"
                )));
            }
        }
        MainModuleLanguage::Python => {
            let uses_package = src.contains("bookclerk_plugin_sdk") || src.contains(BASE);
            if !uses_package {
                return Err(SdkError::message(format!(
                    "{main_name}: import {BASE} from bookclerk_plugin_sdk.workerd"
                )));
            }
        }
    }
    // Any other `…Entrypoint` name (the SDK base or a named entrypoint base)
    // means the module builds on the SDK rather than on the runtime's class.
    if src.contains("WorkerEntrypoint")
        && !src.replace("WorkerEntrypoint", "").contains("Entrypoint")
    {
        return Err(SdkError::message(format!(
            "{main_name}: subclass {BASE}, not bare WorkerEntrypoint"
        )));
    }
    for entrypoint in entrypoints {
        let class = entrypoint_export_class(*entrypoint);
        let present = match language {
            MainModuleLanguage::Js => js_exports_class(src, &class),
            MainModuleLanguage::Python => py_defines_class(src, &class),
        };
        if !present {
            let hint = match language {
                MainModuleLanguage::Js => format!("export class {class} extends {class}Entrypoint"),
                MainModuleLanguage::Python => format!("class {class}({class}Entrypoint)"),
            };
            return Err(SdkError::message(format!(
                "{main_name}: entrypoints = [\"{}\"] requires `{hint}`",
                entrypoint.wire_name()
            )));
        }
    }
    Ok(())
}

/// Optionally vendors the workerd JS embed under the plugin modules tree.
///
/// Writes [`bookclerk_plugin_sdk::workerd::EMBED_BOOKCLERK_PLUGIN_JS_SRC`] to
/// `modules/@bookclerk/plugin-sdk/workerd.js` (paths from the manifest). Hosts
/// normally inject this package at runtime — use sync only for offline /
/// hermetic trees.
///
/// # Arguments
///
/// * `plugin_dir` - Workerd plugin root (`runtime = "workerd"`).
///
/// # Returns
///
/// Success message including the destination path.
///
/// # Errors
///
/// Returns [`SdkError`] when the manifest is not workerd, `main_module` is not
/// `.js`/`.mjs`, or filesystem writes fail.
pub fn sync_embed(plugin_dir: &Path) -> Result<String> {
    let toml_path = plugin_dir.join("plugin.toml");
    let text = std::fs::read_to_string(&toml_path)
        .map_err(|e| SdkError::message(format!("read {}: {e}", toml_path.display())))?;
    let manifest = parse(&text).map_err(|e| SdkError::message(e.to_string()))?;
    if manifest.runtime != PluginRuntimeKind::Workerd {
        return Err(SdkError::message(
            "sync-embed requires runtime = \"workerd\"",
        ));
    }
    let w = manifest
        .workerd
        .as_ref()
        .ok_or_else(|| SdkError::message("workerd config missing"))?;
    let main_lower = w.main_module.to_ascii_lowercase();
    if !(main_lower.ends_with(".js") || main_lower.ends_with(".mjs")) {
        return Err(SdkError::message(format!(
            "sync-embed (Rust SDK): main_module must be .js/.mjs (got {})",
            w.main_module
        )));
    }
    let dest_dir = plugin_dir
        .join(&w.modules_dir)
        .join("@bookclerk")
        .join("plugin-sdk");
    std::fs::create_dir_all(&dest_dir).map_err(SdkError::from)?;
    let dest = dest_dir.join("workerd.js");
    std::fs::write(
        &dest,
        bookclerk_plugin_sdk::workerd::EMBED_BOOKCLERK_PLUGIN_JS_SRC,
    )
    .map_err(SdkError::from)?;
    Ok(format!(
        "synced {} (optional vendor; prefer package import + bookclerk-workerd inject)",
        dest.display()
    ))
}

/// Resolves a plugin command against `root` unless the path is already absolute.
fn resolve_plugin_path(root: &Path, command: &Path) -> PathBuf {
    if command.is_absolute() {
        command.to_path_buf()
    } else {
        root.join(command)
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    const JS_V3: &str = r#"
import { BookclerkEntrypoint, CliEntrypoint } from "@bookclerk/plugin-sdk/workerd";
export class Cli extends CliEntrypoint {}
export default class Echo extends BookclerkEntrypoint {}
"#;

    #[test]
    fn export_class_names_follow_wire_names() {
        assert_eq!(
            entrypoint_export_class(Entrypoint::Storefront),
            "Storefront"
        );
        assert_eq!(
            entrypoint_export_class(Entrypoint::DatabaseAdapter),
            "DatabaseAdapter"
        );
        assert_eq!(entrypoint_export_class(Entrypoint::Cli), "Cli");
    }

    #[test]
    fn js_v3_module_passes() {
        check_main_module_source(
            "index.js",
            JS_V3,
            &[Entrypoint::Cli],
            MainModuleLanguage::Js,
        )
        .expect("v3 module");
    }

    #[test]
    fn js_rejects_removed_base_and_bare_worker_entrypoint() {
        let err = check_main_module_source(
            "index.js",
            "import { BookclerkPlugin } from \"@bookclerk/plugin-sdk/workerd\";",
            &[],
            MainModuleLanguage::Js,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("removed in api_version 3"),
            "{err}"
        );
        let err = check_main_module_source(
            "index.js",
            "import { WorkerEntrypoint } from \"cloudflare:workers\";\nexport default class X extends WorkerEntrypoint {}",
            &[],
            MainModuleLanguage::Js,
        )
        .unwrap_err();
        assert!(err.to_string().contains("@bookclerk/plugin-sdk"), "{err}");
    }

    #[test]
    fn js_requires_exported_class_per_entrypoint() {
        let err = check_main_module_source(
            "index.js",
            JS_V3,
            &[Entrypoint::Cli, Entrypoint::Storefront],
            MainModuleLanguage::Js,
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("export class Storefront extends StorefrontEntrypoint"),
            "{err}"
        );
        let braced = format!(
            "{JS_V3}\nclass Storefront extends StorefrontEntrypoint {{}}\nexport {{ Storefront }};"
        );
        check_main_module_source(
            "index.js",
            &braced,
            &[Entrypoint::Cli, Entrypoint::Storefront],
            MainModuleLanguage::Js,
        )
        .expect("braced export list");
        let prefixed = format!("{JS_V3}\nexport class StorefrontHelper {{}}");
        assert!(check_main_module_source(
            "index.js",
            &prefixed,
            &[Entrypoint::Storefront],
            MainModuleLanguage::Js,
        )
        .is_err());
    }

    #[test]
    fn python_requires_top_level_class_per_entrypoint() {
        let src = "from bookclerk_plugin_sdk.workerd import BookclerkEntrypoint, CliEntrypoint\n\nclass Cli(CliEntrypoint):\n    pass\n\nclass Default(BookclerkEntrypoint):\n    pass\n";
        check_main_module_source(
            "plugin.py",
            src,
            &[Entrypoint::Cli],
            MainModuleLanguage::Python,
        )
        .expect("v3 python module");
        let err = check_main_module_source(
            "plugin.py",
            src,
            &[Entrypoint::Oidc],
            MainModuleLanguage::Python,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("class Oidc(OidcEntrypoint)"),
            "{err}"
        );
        let err = check_main_module_source(
            "plugin.py",
            "class Default:\n    pass\n",
            &[],
            MainModuleLanguage::Python,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("bookclerk_plugin_sdk.workerd"),
            "{err}"
        );
    }
}
