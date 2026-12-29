//! Static HTTPS / local JSON registry.

use bookclerk_tls::ureq;
use std::fs;

use serde::{Deserialize, Serialize};

use crate::adapters::RegistryAdapter;
use crate::catalog::{CatalogHit, SearchQuery, CATALOG_DTO_SCHEMA_VERSION};
use crate::coordinate::{PackageCoordinate, RegistrySource};
use crate::error::{CatalogError, Result};
use crate::install::{check_remote_url, local_path};
use crate::kind::RuntimeIdentity;
use crate::manifest::BookclerkPackageManifest;

/// Top-level static index document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaticIndex {
    /// DTO schema version for CLI/UI JSON compatibility.
    pub schema_version: u32,
    /// Packages listed in this static registry index.
    #[serde(default)]
    pub packages: Vec<StaticPackage>,
}

/// One package entry in a static registry index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaticPackage {
    /// Package name within `source`.
    pub name: String,
    /// Known versions and manifests for this static package.
    #[serde(default)]
    pub versions: std::collections::BTreeMap<String, BookclerkPackageManifest>,
}

/// Load a static index from a file path or `file://` URL.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn load_static_index(path_or_url: &str) -> Result<StaticIndex> {
    let path = local_path(path_or_url);
    if path.exists() {
        let text = fs::read_to_string(path)?;
        return Ok(serde_json::from_str(&text)?);
    }
    if let Ok(url) = check_remote_url(path_or_url) {
        let mut response = ureq::get(url.as_str())
            .header(
                "User-Agent",
                concat!("bookclerk/", env!("CARGO_PKG_VERSION"), " (plugin-catalog)"),
            )
            .config()
            // An encrypted transfer is never redirected to a plain one.
            .https_only(url.scheme() == "https")
            .build()
            .call()
            .map_err(|e| CatalogError::message(format!("static index fetch failed: {e}")))?;
        if !response.status().is_success() {
            return Err(CatalogError::message(format!(
                "static index HTTP {}",
                response.status()
            )));
        }
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| CatalogError::message(e.to_string()))?;
        return Ok(serde_json::from_str(&text)?);
    }
    Err(CatalogError::message(format!(
        "cannot load static index from `{path_or_url}`"
    )))
}

/// Adapter over an in-memory or remote static index.
pub struct StaticAdapter {
    /// Absolute URL of the static registry index document.
    pub index_url: String,
    /// Parsed static registry index used for search and manifest hydration.
    index: StaticIndex,
}

impl StaticAdapter {
    /// Downloads and parses a static registry index from `index_url`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn open(index_url: impl Into<String>) -> Result<Self> {
        let index_url = index_url.into();
        let index = load_static_index(&index_url)?;
        Ok(Self { index_url, index })
    }

    /// Wraps an already-parsed static index without fetching.
    #[must_use]
    pub fn from_index(index_url: impl Into<String>, index: StaticIndex) -> Self {
        Self {
            index_url: index_url.into(),
            index,
        }
    }
}

impl RegistryAdapter for StaticAdapter {
    fn source_kind(&self) -> &'static str {
        "registry"
    }

    fn search(&self, q: &SearchQuery) -> Result<Vec<CatalogHit>> {
        let limit = q.limit.clamp(1, 100) as usize;
        let needle = q
            .text
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let mut hits = Vec::new();
        for pkg in &self.index.packages {
            if !needle.is_empty() && !pkg.name.to_ascii_lowercase().contains(&needle) {
                continue;
            }
            if let Some(ver) = crate::version::max_version(pkg.versions.keys().map(String::as_str))
            {
                let manifest = pkg.versions.get(ver).expect("max_version key present");
                hits.push(CatalogHit {
                    schema_version: CATALOG_DTO_SCHEMA_VERSION,
                    coordinate: Some(PackageCoordinate {
                        source: RegistrySource::Static {
                            index_url: self.index_url.clone(),
                        },
                        name: pkg.name.clone(),
                        version: ver.to_string(),
                    }),
                    source_kind: "registry".into(),
                    package_name: pkg.name.clone(),
                    version: ver.to_string(),
                    description: manifest.description.clone(),
                    downloads: None,
                    repository: manifest.links.repository.clone(),
                    homepage: manifest.links.homepage.clone(),
                    documentation: manifest.links.documentation.clone(),
                    runtime: Some(RuntimeIdentity::new(manifest.kind, manifest.id.clone())),
                    manifest: Some(manifest.clone()),
                });
            }
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }

    fn fetch_manifest(&self, coord: &PackageCoordinate) -> Result<BookclerkPackageManifest> {
        let pkg = self
            .index
            .packages
            .iter()
            .find(|p| p.name == coord.name)
            .ok_or_else(|| {
                CatalogError::message(format!("package `{}` not in index", coord.name))
            })?;
        let mut manifest = pkg.versions.get(&coord.version).cloned().ok_or_else(|| {
            CatalogError::message(format!(
                "version `{}` of `{}` not in index",
                coord.version, coord.name
            ))
        })?;
        manifest.coordinate = Some(coord.clone());
        manifest.validate_for_install()?;
        Ok(manifest)
    }

    fn list_versions(&self, name: &str) -> Result<Vec<String>> {
        let pkg = self
            .index
            .packages
            .iter()
            .find(|p| p.name == name)
            .ok_or_else(|| CatalogError::message(format!("package `{name}` not in index")))?;
        Ok(pkg.versions.keys().cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kind::PluginKind;
    use crate::manifest::{ArtifactTarget, PROTOCOL_WORKERS_RPC};

    #[test]
    fn an_index_is_not_fetched_over_a_plain_or_look_alike_address() {
        for url in [
            "http://example.com/index.json",
            "http://localhost.example.com/index.json",
            "http://127.0.0.1@example.com/index.json",
            "ftp://example.com/index.json",
        ] {
            let err = load_static_index(url).unwrap_err().to_string();
            assert!(err.contains("cannot load static index"), "{url}: {err}");
        }
        // One that may be fetched is: nothing listens on this port.
        let err = load_static_index("http://127.0.0.1:1/index.json").unwrap_err();
        assert!(err.to_string().contains("fetch failed"), "{err}");
    }

    /// A local index or package is found by its path, by `file://` before
    /// the path as is, and by a proper URL, where a space is `%20` and a
    /// Windows drive follows a slash.
    #[test]
    fn a_local_index_is_read_by_path_or_by_url() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["plain", "with space", "100%25"] {
            let index = dir.path().join(folder).join("index.json");
            fs::create_dir(index.parent().unwrap()).unwrap();
            fs::write(&index, r#"{"schema_version": 1}"#).unwrap();
            let path = index.to_str().unwrap().to_owned();
            let url = url::Url::from_file_path(&index).unwrap().to_string();
            for from in [path.clone(), format!("file://{path}"), url] {
                let loaded = load_static_index(&from).expect(&from);
                assert_eq!(loaded.schema_version, 1);
                let copy = dir.path().join("copy");
                let source = crate::install::ArtifactSource::LocalFiles;
                crate::install::fetch_artifact(&from, &copy, true, source).expect(&from);
                assert_eq!(fs::read(&copy).unwrap(), fs::read(&index).unwrap());
                fs::remove_file(copy).unwrap();
            }
        }
        assert!(load_static_index("file:///no/such/index.json").is_err());
    }

    fn sample_manifest(id: &str) -> BookclerkPackageManifest {
        BookclerkPackageManifest {
            schema_version: 1,
            protocol: Some(PROTOCOL_WORKERS_RPC.into()),
            api_version: 1,
            api_version_max: None,
            min_bookclerk: None,
            kind: PluginKind::Integration,
            id: id.into(),
            display_name: Some("Echo".into()),
            description: Some("echo plugin".into()),
            coordinate: None,
            artifacts: vec![ArtifactTarget {
                target: "linux-x64-gnu".into(),
                url: "file:///tmp/echo.tar.gz".into(),
                archive_sha256: "aa".repeat(32),
                archive_root: ".".into(),
                executable: "echo".into(),
                executable_sha256: None,
            }],
            sandbox: Default::default(),
            links: Default::default(),
            yanked: false,
            released_at: None,
            publisher: None,
        }
    }

    #[test]
    fn static_search_and_fetch() {
        let mut versions = std::collections::BTreeMap::new();
        versions.insert("1.0.0".into(), sample_manifest("echo"));
        let index = StaticIndex {
            schema_version: 1,
            packages: vec![StaticPackage {
                name: "community/echo".into(),
                versions,
            }],
        };
        let adapter = StaticAdapter::from_index("file:///tmp/index.json", index);
        let hits = adapter
            .search(&SearchQuery {
                text: Some("echo".into()),
                limit: 10,
            })
            .unwrap();
        assert_eq!(hits.len(), 1);
        let coord =
            PackageCoordinate::parse("registry:file:///tmp/index.json#community/echo@1.0.0")
                .unwrap();
        // fetch uses in-memory index
        let m = adapter.fetch_manifest(&coord).unwrap();
        assert_eq!(m.id, "echo");
    }

    #[test]
    fn static_search_picks_semver_max_not_lexical() {
        let mut versions = std::collections::BTreeMap::new();
        versions.insert("2.0.0".into(), sample_manifest("echo"));
        versions.insert("10.0.0".into(), sample_manifest("echo"));
        let index = StaticIndex {
            schema_version: 1,
            packages: vec![StaticPackage {
                name: "community/echo".into(),
                versions,
            }],
        };
        let adapter = StaticAdapter::from_index("file:///tmp/index.json", index);
        let hits = adapter
            .search(&SearchQuery {
                text: Some("echo".into()),
                limit: 10,
            })
            .unwrap();
        assert_eq!(hits[0].version, "10.0.0");
    }
}
