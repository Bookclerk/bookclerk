//! The software bill of materials every Bookclerk package carries:
//! `SBOM.cdx.json`, in the CycloneDX 1.6 format that vulnerability scanners
//! read.
//!
//! It lists the same third-party software as `THIRD-PARTY-NOTICES.txt`, from
//! the same source ([`crate::notices`]), so the two can't disagree. Two
//! builds of one commit write the same bytes: it holds no time and no random
//! serial number.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::notices::Item;

/// The bill of materials, at the top of every package's bundle.
pub(crate) const SBOM_FILE: &str = "SBOM.cdx.json";

/// Version of the CycloneDX format [`render`] writes.
const SPEC_VERSION: &str = "1.6";

/// Bookclerk's own license, as an SPDX id.
const OWN_LICENSE: &str = "AGPL-3.0-or-later";

/// Writes the bill of materials of a package that contains `items`.
///
/// # Arguments
///
/// * `name` - What the package holds: `bookclerk`, or a plugin's id.
/// * `items` - The third-party software, in the order to list it.
/// * `version` - The package's version.
///
/// # Errors
///
/// Returns an error when the document can't be serialized.
pub(crate) fn render(name: &str, items: &[Item], version: &str) -> Result<String> {
    let mut seen = BTreeSet::new();
    let components: Vec<Value> = items
        .iter()
        .map(component)
        // References must be unique, and a component listed twice is one.
        .filter(|component| seen.insert(component["bom-ref"].to_string()))
        .collect();
    let refs: Vec<&Value> = components.iter().map(|c| &c["bom-ref"]).collect();
    let own = format!("{name}@{version}");
    let document = json!({
        "bomFormat": "CycloneDX",
        "specVersion": SPEC_VERSION,
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "bom-ref": own,
                "name": name,
                "version": version,
                "licenses": [{ "license": { "id": OWN_LICENSE } }],
                "externalReferences": [
                    { "type": "vcs", "url": "https://github.com/Bookclerk/bookclerk" }
                ],
            }
        },
        "components": components,
        "dependencies": [{ "ref": own, "dependsOn": refs }],
    });
    let mut text = serde_json::to_string_pretty(&document).context("write the SBOM")?;
    text.push('\n');
    Ok(text)
}

/// One entry of the document's `components`.
fn component(item: &Item) -> Value {
    let reference = item.purl.clone().unwrap_or_else(|| {
        if item.version.is_empty() {
            item.name.clone()
        } else {
            format!("{}@{}", item.name, item.version)
        }
    });
    let mut entry = json!({
        "type": "library",
        "bom-ref": reference,
        "name": item.name,
        "licenses": [license(&item.license)],
        "externalReferences": [{ "type": "distribution", "url": item.url }],
    });
    if !item.version.is_empty() {
        entry["version"] = json!(item.version);
    }
    if let Some(purl) = &item.purl {
        entry["purl"] = json!(purl);
    }
    entry
}

/// A license as CycloneDX wants it: an SPDX expression where it is one, else
/// its name.
fn license(license: &str) -> Value {
    // Older crates write a choice as `MIT/Apache-2.0`.
    let expression = if license.contains("://") {
        license.to_owned()
    } else {
        license.replace('/', " OR ")
    };
    if is_spdx(&expression) {
        json!({ "expression": expression })
    } else {
        json!({ "license": { "name": license } })
    }
}

/// Whether `text` has the shape of an SPDX expression: license ids joined by
/// `AND`, `OR` and `WITH`, with balanced brackets. The ids themselves are
/// not looked up.
fn is_spdx(text: &str) -> bool {
    let spaced = text.replace('(', " ( ").replace(')', " ) ");
    let mut depth = 0_u32;
    let mut wants_id = true;
    for word in spaced.split_whitespace() {
        match word {
            "(" if wants_id => depth += 1,
            ")" if !wants_id && depth > 0 => depth -= 1,
            "AND" | "OR" | "WITH" if !wants_id => wants_id = true,
            "(" | ")" | "AND" | "OR" | "WITH" => return false,
            id => {
                let plain = |c: char| c.is_ascii_alphanumeric() || "-.+".contains(c);
                if !wants_id || !id.chars().all(plain) {
                    return false;
                }
                wants_id = false;
            }
        }
    }
    !wants_id && depth == 0
}

/// The package URL of a crate on crates.io.
///
/// # Arguments
///
/// * `name` - The crate's name.
/// * `version` - Its version.
pub(crate) fn cargo_purl(name: &str, version: &str) -> String {
    format!("pkg:cargo/{name}@{}", encoded(version))
}

/// The package URL of a package on npm.
///
/// # Arguments
///
/// * `name` - The package's name, with its scope.
/// * `version` - Its version.
pub(crate) fn npm_purl(name: &str, version: &str) -> String {
    format!(
        "pkg:npm/{}@{}",
        name.replacen('@', "%40", 1),
        encoded(version)
    )
}

/// The package URL of a project on GitHub, or `None` when `url` is not that
/// of a repository there or the version isn't known.
///
/// # Arguments
///
/// * `url` - Where the project's source is.
/// * `version` - The release in use, as its tag names it.
pub(crate) fn github_purl(url: &str, version: &str) -> Option<String> {
    let path = url.strip_prefix("https://github.com/")?;
    let (owner, name) = path.trim_end_matches('/').split_once('/')?;
    if version.is_empty() || name.contains('/') {
        return None;
    }
    Some(format!(
        "pkg:github/{}/{}@{}",
        owner.to_lowercase(),
        name.to_lowercase(),
        encoded(version)
    ))
}

/// `version` with the one character of a version that a package URL reserves,
/// the `+` of build metadata, escaped.
fn encoded(version: &str) -> String {
    version.replace('+', "%2B")
}

/// Checks that `dir` holds a bill of materials that [`render`] wrote.
///
/// # Arguments
///
/// * `dir` - A package's folder, staged or installed.
///
/// # Errors
///
/// Returns an error when the file is missing or malformed.
pub(crate) fn require(dir: &Path) -> Result<()> {
    let path = dir.join(SBOM_FILE);
    let text = fs::read_to_string(&path)
        .with_context(|| format!("the package is missing {}", path.display()))?;
    let document: Value =
        serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    if document["bomFormat"] != "CycloneDX" || !document["components"].is_array() {
        bail!("{} is not a CycloneDX document", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A component with the fields the document uses.
    fn item(name: &str, version: &str, license: &str, purl: Option<String>) -> Item {
        Item {
            name: name.to_owned(),
            version: version.to_owned(),
            license: license.to_owned(),
            url: format!("https://example.com/{name}"),
            purl,
            copyright: String::new(),
            texts: Vec::new(),
        }
    }

    #[test]
    fn the_document_lists_each_component_once_and_is_reproducible() {
        let items = [
            item(
                "serde",
                "1.0.1",
                "MIT/Apache-2.0",
                Some(cargo_purl("serde", "1.0.1")),
            ),
            item(
                "serde",
                "1.0.1",
                "MIT/Apache-2.0",
                Some(cargo_purl("serde", "1.0.1")),
            ),
            item("A font", "", "see its text", None),
        ];
        let text = render("bookclerk", &items, "1.2.3").unwrap();
        assert_eq!(text, render("bookclerk", &items, "1.2.3").unwrap());
        let document: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(document["bomFormat"], "CycloneDX");
        assert_eq!(document["metadata"]["component"]["version"], "1.2.3");
        let components = document["components"].as_array().unwrap();
        assert_eq!(components.len(), 2);
        assert_eq!(components[0]["purl"], "pkg:cargo/serde@1.0.1");
        assert_eq!(
            components[0]["licenses"],
            json!([{ "expression": "MIT OR Apache-2.0" }])
        );
        assert_eq!(
            components[1]["licenses"],
            json!([{ "license": { "name": "see its text" } }])
        );
        assert!(components[1].get("version").is_none());
        assert!(components[1].get("purl").is_none());
        assert_eq!(
            document["dependencies"][0]["dependsOn"],
            json!(["pkg:cargo/serde@1.0.1", "A font"])
        );
    }

    #[test]
    fn only_spdx_expressions_are_written_as_one() {
        for good in [
            "MIT",
            "MIT OR Apache-2.0",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "Apache-2.0 WITH LLVM-exception",
        ] {
            assert!(is_spdx(good), "{good}");
        }
        for bad in [
            "",
            "Apache-2.0 and others",
            "MIT OR",
            "OR MIT",
            "(MIT",
            "MIT)",
            "()",
            "Licence (https://doi.org/10.4400/nwgj)",
        ] {
            assert!(!is_spdx(bad), "{bad}");
        }
    }

    #[test]
    fn package_urls_escape_what_they_reserve() {
        assert_eq!(
            cargo_purl("zstd-sys", "2.0.1+zstd.1"),
            "pkg:cargo/zstd-sys@2.0.1%2Bzstd.1"
        );
        assert_eq!(
            npm_purl("@scope/name", "1.0.0"),
            "pkg:npm/%40scope/name@1.0.0"
        );
        assert_eq!(
            github_purl("https://github.com/Cloudflare/workerd", "v1.2").as_deref(),
            Some("pkg:github/cloudflare/workerd@v1.2")
        );
        assert_eq!(
            github_purl("https://github.com/cloudflare/workerd", ""),
            None
        );
        assert_eq!(github_purl("https://github.com/a/b/tree/main", "1"), None);
        assert_eq!(github_purl("https://example.com/a/b", "1"), None);
    }

    #[test]
    fn a_missing_or_foreign_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(require(dir.path()).is_err());
        fs::write(dir.path().join(SBOM_FILE), "{}").unwrap();
        assert!(require(dir.path()).is_err());
        fs::write(
            dir.path().join(SBOM_FILE),
            render("bookclerk", &[], "1.0.0").unwrap(),
        )
        .unwrap();
        require(dir.path()).unwrap();
    }
}
