//! The platform's SQLite guest, installed for a test's host as the platform
//! package does.

use std::path::{Path, PathBuf};

use bookclerk_plugin_e2e::skip_or_fail;

/// The package and binary name of the platform's SQLite guest.
const SQLITE: &str = "bookclerk-plugin-database-sqlite";

/// The built SQLite guest, beside the other helpers or in the target
/// directory. `None` when it is not built, after saying so.
pub fn guest() -> Option<PathBuf> {
    let name = format!("{SQLITE}{}", std::env::consts::EXE_SUFFIX);
    let exe = bookclerk_sandbox::current_host_exe().expect("test executable");
    let found = bookclerk_sandbox::helper_search_dirs(&exe)
        .into_iter()
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file());
    if found.is_none() {
        skip_or_fail(&format!("{SQLITE} is not built (cargo build -p {SQLITE})"));
    }
    found
}

/// Installs the SQLite guest as the platform package does: its manifest, its
/// binary and the platform receipt.
pub fn install(files: &Path, guest: &Path) {
    let root = files.join("plugins/sqlite");
    std::fs::create_dir_all(&root).expect("install dir");
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/platform/database-sqlite/plugin.toml");
    let name = guest.file_name().expect("guest name");
    let manifest = std::fs::read_to_string(source)
        .expect("sqlite manifest")
        .replace(
            &format!("\"./{SQLITE}\""),
            &format!("\"./{}\"", name.to_string_lossy()),
        );
    std::fs::write(root.join("plugin.toml"), &manifest).expect("manifest copy");
    std::fs::copy(guest, root.join(name)).expect("guest copy");
    let manifest = bookclerk_plugin_manifest::parse(&manifest).expect("sqlite manifest");
    let version = manifest.version.clone().unwrap_or_else(|| "0.0.0".into());
    bookclerk_plugin_catalog::stamp_platform_receipt(&root, files, SQLITE, &manifest, &version)
        .expect("platform receipt");
}
