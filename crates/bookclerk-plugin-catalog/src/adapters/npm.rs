//! npm registry adapter — search + packument `bookclerk` field.

use serde::Deserialize;
use serde_json::Value;

use crate::adapters::{answer, RegistryAdapter};
use crate::catalog::{CatalogHit, SearchQuery, CATALOG_DTO_SCHEMA_VERSION};
use crate::coordinate::{PackageCoordinate, RegistrySource};
use crate::error::{CatalogError, Result};
use crate::manifest::BookclerkPackageManifest;

/// The registry's name in error messages.
const NAME: &str = "npm";

/// npm registry adapter.
pub struct NpmAdapter {
    /// Base URL of the package registry (for example crates.io or npm).
    pub registry_url: String,
}

impl Default for NpmAdapter {
    fn default() -> Self {
        Self {
            registry_url: "https://registry.npmjs.org".into(),
        }
    }
}

impl NpmAdapter {
    /// Reads a `/-/v1/search` answer.
    ///
    /// # Arguments
    ///
    /// * `answer` - The JSON body the registry sent.
    ///
    /// # Errors
    ///
    /// Returns an error when the answer is not a search result.
    pub fn parse_search(&self, answer: &[u8]) -> Result<Vec<CatalogHit>> {
        let body: NpmSearchResponse = answer::read_json(NAME, answer)?;
        let mut hits = Vec::new();
        for obj in body.objects {
            let p = obj.package;
            hits.push(CatalogHit {
                schema_version: CATALOG_DTO_SCHEMA_VERSION,
                coordinate: Some(PackageCoordinate {
                    source: RegistrySource::Npm {
                        registry_url: self.registry_url.clone(),
                    },
                    name: p.name.clone(),
                    version: p.version.clone(),
                }),
                source_kind: "npm".into(),
                package_name: p.name,
                version: p.version,
                description: p.description,
                downloads: None,
                repository: None,
                homepage: p.links.and_then(|l| l.homepage),
                documentation: None,
                runtime: None,
                manifest: None,
            });
        }
        Ok(hits)
    }

    /// Reads the manifest of `coord` out of its package's packument: the
    /// `bookclerk` field of exactly the version asked for.
    ///
    /// # Arguments
    ///
    /// * `coord` - The package asked for, which the manifest is recorded as.
    /// * `answer` - The JSON body the registry sent.
    ///
    /// # Errors
    ///
    /// Returns an error when the packument has no such version, the version
    /// has no manifest, or the manifest may not be installed.
    pub fn parse_manifest(
        &self,
        coord: &PackageCoordinate,
        answer: &[u8],
    ) -> Result<BookclerkPackageManifest> {
        let packument: Value = answer::read_json(NAME, answer)?;
        // Looked up as a key: as part of a JSON pointer, a version with a
        // `/` in it would name something inside another version.
        let version = packument
            .get("versions")
            .and_then(|versions| versions.get(coord.version.as_str()))
            .ok_or_else(|| {
                CatalogError::message(format!(
                    "npm package `{}` has no version {}",
                    coord.name, coord.version
                ))
            })?;
        let bookclerk = version.get("bookclerk").ok_or_else(|| {
            CatalogError::message("npm package.json missing top-level `bookclerk` manifest field")
        })?;
        let mut manifest: BookclerkPackageManifest = serde_json::from_value(bookclerk.clone())?;
        manifest.coordinate = Some(coord.clone());
        manifest.validate_for_install()?;
        Ok(manifest)
    }

    /// Reads the published versions out of a packument.
    ///
    /// # Arguments
    ///
    /// * `answer` - The JSON body the registry sent.
    ///
    /// # Errors
    ///
    /// Returns an error when the answer is not JSON.
    pub fn parse_versions(&self, answer: &[u8]) -> Result<Vec<String>> {
        let packument: Value = answer::read_json(NAME, answer)?;
        let versions = packument
            .get("versions")
            .and_then(|v| v.as_object())
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        Ok(versions)
    }
}

impl RegistryAdapter for NpmAdapter {
    fn source_kind(&self) -> &'static str {
        "npm"
    }

    fn search(&self, q: &SearchQuery) -> Result<Vec<CatalogHit>> {
        let size = q.limit.clamp(1, 250);
        let text = match q.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(extra) => format!("keywords:bookclerk-plugin {extra}"),
            None => "keywords:bookclerk-plugin".into(),
        };
        let url = format!(
            "{}/-/v1/search?text={}&size={size}",
            self.registry_url.trim_end_matches('/'),
            urlencoding_encode(&text)
        );
        self.parse_search(&answer::get(NAME, &url, answer::MAX_JSON_BYTES)?)
    }

    fn fetch_manifest(&self, coord: &PackageCoordinate) -> Result<BookclerkPackageManifest> {
        let url = format!("{}/{}", self.registry_url.trim_end_matches('/'), coord.name);
        self.parse_manifest(coord, &answer::get(NAME, &url, answer::MAX_JSON_BYTES)?)
    }

    fn list_versions(&self, name: &str) -> Result<Vec<String>> {
        let url = format!("{}/{name}", self.registry_url.trim_end_matches('/'));
        self.parse_versions(&answer::get(NAME, &url, answer::MAX_JSON_BYTES)?)
    }
}

/// Percent-encodes a search `text` query using `+` for spaces (npm `/-/v1/search`).
fn urlencoding_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[derive(Debug, Deserialize)]
/// npm `/-/v1/search` envelope.
struct NpmSearchResponse {
    #[serde(default)]
    /// Hit wrappers from the registry search response.
    objects: Vec<NpmSearchObject>,
}

#[derive(Debug, Deserialize)]
/// One npm search hit wrapper.
struct NpmSearchObject {
    /// Package identity and links for this search hit.
    package: NpmPackage,
}

#[derive(Debug, Deserialize)]
/// Subset of an npm search package object used to build a catalog hit.
struct NpmPackage {
    /// Scoped or unscoped package name on the registry.
    name: String,
    /// Latest version string returned by search.
    version: String,
    #[serde(default)]
    /// Optional package description from the registry.
    description: Option<String>,
    #[serde(default)]
    /// Optional homepage and related links.
    links: Option<NpmLinks>,
}

#[derive(Debug, Deserialize)]
/// Link bag from an npm search package object.
struct NpmLinks {
    #[serde(default)]
    /// Package homepage URL when the registry provides one.
    homepage: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_with_a_slash_names_nothing_inside_another_version() {
        let manifest = serde_json::json!({
            "schema_version": 1,
            "api_version": 1,
            "kind": "integration",
            "id": "echo",
            "artifacts": [{
                "target": "linux-x64-gnu",
                "url": "https://example.com/echo.tar.gz",
                "archive_sha256": "aa".repeat(32),
                "executable": "echo"
            }]
        });
        let packument = serde_json::to_vec(&serde_json::json!({
            "versions": { "1.0.0": { "bookclerk": manifest, "extra": { "bookclerk": manifest } } }
        }))
        .unwrap();
        let coord = |version: &str| PackageCoordinate {
            source: RegistrySource::Npm {
                registry_url: "https://registry.npmjs.org".into(),
            },
            name: "echo".into(),
            version: version.into(),
        };
        let adapter = NpmAdapter::default();
        assert!(adapter.parse_manifest(&coord("1.0.0"), &packument).is_ok());
        for version in ["1.0.0/extra", "1.0.1", ""] {
            assert!(
                adapter.parse_manifest(&coord(version), &packument).is_err(),
                "{version:?}"
            );
        }
    }
}
