//! Build the minified TypeScript SDK bundle that release builds embed.

use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use crate::ui::{npm_install_needed, run_npm};

/// Builds `embed/bookclerk_plugin.min.js` in the TypeScript SDK when it is
/// missing or belongs to another version of the readable bundle.
///
/// The file is not committed. `bookclerk-workerd` embeds it in place of the
/// readable bundle, which is about twice its size and is kept in memory by
/// every plugin process (`crates/bookclerk-workerd/build.rs`).
///
/// # Arguments
///
/// * `root` - Cargo workspace root (the directory that contains `packages/`).
///
/// # Errors
///
/// Returns an error when `npm` is missing or fails, or the bundle is still
/// not the current one after the build: the committed readable bundle is then
/// out of date.
pub(crate) fn ensure_minified_sdk(root: &Path) -> Result<()> {
    let sdk = root.join("packages").join("plugin-sdk");
    if minified_is_current(&sdk)? {
        return Ok(());
    }
    if npm_install_needed(&sdk) {
        run_npm(&sdk, &["ci"])?;
    }
    run_npm(&sdk, &["run", "build"])?;
    if !minified_is_current(&sdk)? {
        bail!(
            "embed/bookclerk_plugin.min.js is not current after npm run build ({})",
            sdk.display()
        );
    }
    eprintln!("built packages/plugin-sdk/embed/bookclerk_plugin.min.js");
    Ok(())
}

/// Whether the minified bundle names the SHA-256 of the readable one in its
/// first line, the test `crates/bookclerk-workerd/build.rs` applies.
///
/// # Errors
///
/// Returns an error when the readable bundle, which is committed, cannot be
/// read.
fn minified_is_current(sdk: &Path) -> Result<bool> {
    let embed = sdk.join("embed");
    let readable = embed.join("bookclerk_plugin.js");
    let readable = fs::read(&readable).with_context(|| format!("read {}", readable.display()))?;
    let Ok(minified) = fs::read_to_string(embed.join("bookclerk_plugin.min.js")) else {
        return Ok(false);
    };
    let digest = hex::encode(Sha256::digest(readable));
    Ok(minified
        .lines()
        .next()
        .is_some_and(|line| line.contains(&digest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minified_bundle_is_current_only_for_its_own_source() {
        let sdk = tempfile::tempdir().unwrap();
        let embed = sdk.path().join("embed");
        fs::create_dir_all(&embed).unwrap();
        assert!(minified_is_current(sdk.path()).is_err());

        fs::write(embed.join("bookclerk_plugin.js"), "export {};").unwrap();
        assert!(!minified_is_current(sdk.path()).unwrap());

        let digest = hex::encode(Sha256::digest("export {};"));
        let minified = embed.join("bookclerk_plugin.min.js");
        fs::write(&minified, format!("/* sha256 {digest} */\nexport{{}};")).unwrap();
        assert!(minified_is_current(sdk.path()).unwrap());

        fs::write(&minified, format!("/* other */\n{digest}")).unwrap();
        assert!(!minified_is_current(sdk.path()).unwrap());

        fs::write(embed.join("bookclerk_plugin.js"), "export { a };").unwrap();
        fs::write(&minified, format!("/* sha256 {digest} */\nexport{{}};")).unwrap();
        assert!(!minified_is_current(sdk.path()).unwrap());
    }
}
