//! Picks the TypeScript SDK bundle the launcher embeds.
//!
//! `npm run build` in `packages/plugin-sdk` writes the bundle twice: readable
//! (committed) and minified (not committed). The minified one names the
//! SHA-256 of the readable one it belongs to in its first line. It is embedded
//! when that matches, and the readable one otherwise, so a plain Cargo build
//! needs no Node.js and never embeds an out-of-date SDK.

use std::error::Error;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

/// The committed bundle, from this crate's folder.
const READABLE: &str = "../../packages/plugin-sdk/embed/bookclerk_plugin.js";

/// Copies the chosen bundle to `$OUT_DIR/sdk-workerd.js`.
///
/// # Errors
///
/// Returns an error when the readable bundle cannot be read or the copy cannot
/// be written.
fn main() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let readable = root.join(READABLE);
    // The folder, not the minified file: Cargo reruns a build script on every
    // build while a file it watches is missing.
    let folder = readable.parent().unwrap_or(&root);
    println!("cargo::rerun-if-changed={}", folder.display());
    println!("cargo::rerun-if-changed=build.rs");

    let minified = readable.with_extension("min.js");
    let readable = std::fs::read(&readable)?;
    let bundle = std::fs::read(minified)
        .ok()
        .filter(|minified| is_built_from(minified, &readable))
        .unwrap_or(readable);
    let out = PathBuf::from(std::env::var("OUT_DIR")?).join("sdk-workerd.js");
    std::fs::write(out, bundle)?;
    Ok(())
}

/// Whether the first line of `minified` names the SHA-256 of `readable`.
fn is_built_from(minified: &[u8], readable: &[u8]) -> bool {
    let first_line = minified.split(|byte| *byte == b'\n').next().unwrap_or(&[]);
    String::from_utf8_lossy(first_line).contains(&hex::encode(Sha256::digest(readable)))
}
