//! PyPI adapter — exact lookup only (no supported search API).

use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::adapters::{answer, RegistryAdapter};
use crate::catalog::{CatalogHit, SearchQuery, CATALOG_DTO_SCHEMA_VERSION};
use crate::coordinate::{PackageCoordinate, RegistrySource};
use crate::error::{CatalogError, Result};
use crate::install::check_remote_url;
use crate::manifest::BookclerkPackageManifest;

/// The registry's name in error messages.
const NAME: &str = "PyPI";

/// PyPI JSON API adapter. Search is not supported by PyPI; use static registries
/// for discovery and exact `pypi:name==version` coordinates for install.
pub struct PypiAdapter {
    /// PyPI simple/API base URL for this adapter.
    pub base_url: String,
}

impl Default for PypiAdapter {
    fn default() -> Self {
        Self {
            base_url: "https://pypi.org".into(),
        }
    }
}

impl PypiAdapter {
    /// Reads a `/pypi/{name}/json` answer as the one hit for `name`.
    ///
    /// # Arguments
    ///
    /// * `name` - The project looked up.
    /// * `answer` - The JSON body the registry sent.
    ///
    /// # Errors
    ///
    /// Returns an error when the answer is not JSON.
    pub fn parse_lookup(&self, name: &str, answer: &[u8]) -> Result<Vec<CatalogHit>> {
        let body: Value = answer::read_json(NAME, answer)?;
        let version = body
            .pointer("/info/version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let summary = body
            .pointer("/info/summary")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Ok(vec![CatalogHit {
            schema_version: CATALOG_DTO_SCHEMA_VERSION,
            coordinate: Some(PackageCoordinate {
                source: RegistrySource::Pypi {
                    simple_url: self.base_url.clone(),
                },
                name: name.to_string(),
                version: version.clone(),
            }),
            source_kind: "pypi".into(),
            package_name: name.to_string(),
            version,
            description: summary,
            downloads: None,
            repository: None,
            homepage: body
                .pointer("/info/home_page")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            documentation: None,
            runtime: None,
            manifest: None,
        }])
    }

    /// Where a release's install manifest is: its `Bookclerk-Manifest`
    /// project URL.
    ///
    /// Whoever published the project chose that address, and the host makes
    /// the request itself, so it passes the check a package's archive
    /// address does.
    ///
    /// # Arguments
    ///
    /// * `answer` - The JSON body of `/pypi/{name}/{version}/json`.
    ///
    /// # Errors
    ///
    /// Returns an error when the project names no manifest or the host may
    /// not fetch the address it names.
    pub fn parse_manifest_url(&self, answer: &[u8]) -> Result<Url> {
        let body: Value = answer::read_json(NAME, answer)?;
        let urls = body.pointer("/info/project_urls");
        let named = ["Bookclerk-Manifest", "bookclerk-manifest"]
            .into_iter()
            .find_map(|label| urls?.get(label)?.as_str())
            .ok_or_else(|| {
                CatalogError::message(
                    "PyPI project has no Bookclerk-Manifest project URL; \
                     publish a digest-complete static registry entry or project_urls[\"Bookclerk-Manifest\"]",
                )
            })?;
        check_remote_url(named)
    }

    /// Reads the manifest of `coord` out of the document its project named.
    ///
    /// # Arguments
    ///
    /// * `coord` - The package asked for, which the manifest is recorded as.
    /// * `answer` - The JSON manifest.
    ///
    /// # Errors
    ///
    /// Returns an error when the document is not a manifest or may not be
    /// installed.
    pub fn parse_manifest(
        &self,
        coord: &PackageCoordinate,
        answer: &[u8],
    ) -> Result<BookclerkPackageManifest> {
        let mut manifest: BookclerkPackageManifest = answer::read_json(NAME, answer)?;
        if let Some(c) = manifest.coordinate.as_ref() {
            if c.version != coord.version {
                tracing::debug!("manifest coordinate version differs; using request version");
            }
        }
        manifest.coordinate = Some(coord.clone());
        manifest.validate_for_install()?;
        Ok(manifest)
    }

    /// Reads the published versions out of a `/pypi/{name}/json` answer.
    ///
    /// # Arguments
    ///
    /// * `answer` - The JSON body the registry sent.
    ///
    /// # Errors
    ///
    /// Returns an error when the answer is not a project's details.
    pub fn parse_versions(&self, answer: &[u8]) -> Result<Vec<String>> {
        let body: PypiJson = answer::read_json(NAME, answer)?;
        Ok(body.releases.into_keys().collect())
    }
}

impl RegistryAdapter for PypiAdapter {
    fn source_kind(&self) -> &'static str {
        "pypi"
    }

    fn search(&self, q: &SearchQuery) -> Result<Vec<CatalogHit>> {
        // Honest limitation: PyPI has no supported general-purpose search API.
        // If the query looks like an exact project name, perform a lookup.
        let Some(name) = q.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(CatalogError::message(
                "PyPI has no search API; use an exact project name, a static registry, \
                 or `pypi:name==version` for install",
            ));
        };
        if name.contains(' ') {
            return Err(CatalogError::message(
                "PyPI adapter only supports exact project-name lookup (no full-text search)",
            ));
        }
        let url = format!("{}/pypi/{name}/json", self.base_url.trim_end_matches('/'));
        self.parse_lookup(name, &answer::get(NAME, &url, answer::MAX_JSON_BYTES)?)
    }

    fn fetch_manifest(&self, coord: &PackageCoordinate) -> Result<BookclerkPackageManifest> {
        // Exact-version endpoint so project_urls / metadata match the pin,
        // not whatever is currently latest on /pypi/{name}/json.
        let url = format!(
            "{}/pypi/{}/{}/json",
            self.base_url.trim_end_matches('/'),
            coord.name,
            coord.version
        );
        let project = answer::get(NAME, &url, answer::MAX_JSON_BYTES)?;
        let manifest_url = self.parse_manifest_url(&project)?;
        self.parse_manifest(
            coord,
            &answer::get(NAME, manifest_url.as_str(), answer::MAX_JSON_BYTES)?,
        )
    }

    fn list_versions(&self, name: &str) -> Result<Vec<String>> {
        let url = format!("{}/pypi/{name}/json", self.base_url.trim_end_matches('/'));
        self.parse_versions(&answer::get(NAME, &url, answer::MAX_JSON_BYTES)?)
    }
}

#[derive(Debug, Deserialize)]
/// Minimal `/pypi/{name}/json` body used to list published versions.
struct PypiJson {
    #[serde(default)]
    /// Version → release-file array map; only the keys are used for `list_versions`.
    releases: std::collections::BTreeMap<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release whose publisher named `url` as the manifest's address.
    fn release(url: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "info": { "project_urls": { "Bookclerk-Manifest": url } }
        }))
        .unwrap()
    }

    #[test]
    fn a_publisher_cannot_send_the_host_to_a_plain_or_internal_address() {
        let adapter = PypiAdapter::default();
        for url in [
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/admin",
            "http://example.com/manifest.json",
            "https://user:secret@example.com/manifest.json",
            "file:///etc/passwd",
        ] {
            assert!(
                adapter.parse_manifest_url(&release(url)).is_err(),
                "{url} is refused"
            );
        }
        let url = "https://example.com/manifest.json";
        assert_eq!(
            adapter.parse_manifest_url(&release(url)).unwrap().as_str(),
            url
        );
    }
}
