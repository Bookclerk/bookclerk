//! Which cover, picture and sample addresses a plugin may name.
//!
//! A plugin's reply can name images and samples (`coverUrl`, `imageUrl`,
//! `sampleUrl`) that another plugin, `media_download`, fetches later with a
//! grant for every public host. Left alone, a plugin approved for its store
//! only could put data of its choosing in such an address and have it sent
//! to any host. [`MediaAddresses`] holds each address to the plugin that
//! named it: a host its own network grant reaches, or one it lists in
//! `[capabilities.media_hosts]` and the operator approved.

use url::Url;

use crate::egress::{host_matches, normalize_media_host, EgressPolicy};

/// The port every accepted address is fetched on.
const HTTPS_PORT: u16 = 443;

/// The media hosts one plugin may name addresses on.
#[derive(Debug, Clone, Default)]
pub struct MediaAddresses {
    /// The plugin's approved network grant.
    egress: EgressPolicy,
    /// Approved `[capabilities.media_hosts]` patterns, normalized.
    hosts: Vec<String>,
}

impl MediaAddresses {
    /// Collects what one plugin's approval lets it name.
    ///
    /// # Arguments
    ///
    /// * `egress` - The plugin's approved network grant.
    /// * `hosts` - Approved `[capabilities.media_hosts]` patterns. An entry
    ///   [`normalize_media_host`] refuses (`*` included) grants nothing.
    #[must_use]
    pub fn new(egress: EgressPolicy, hosts: impl IntoIterator<Item = String>) -> Self {
        Self {
            egress,
            hosts: hosts
                .into_iter()
                .filter_map(|host| normalize_media_host(&host))
                .collect(),
        }
    }

    /// Checks one address the plugin named.
    ///
    /// # Arguments
    ///
    /// * `raw` - The address as the plugin sent it.
    ///
    /// # Returns
    ///
    /// The address as the URL parser writes it, so what was checked is what
    /// is fetched. `None` unless it is an absolute `https` URL on the default
    /// port, with a host name (no IP literal), no credentials and no
    /// whitespace or control characters, whose host the plugin's network
    /// grant or an approved media host covers.
    ///
    /// # Examples
    ///
    /// ```
    /// use bookclerk_plugin_manifest::{EgressPolicy, MediaAddresses};
    ///
    /// let store = MediaAddresses::new(EgressPolicy::deny(), ["*.cdn.example".to_string()]);
    /// assert!(store.accept("https://img.cdn.example/a.jpg").is_some());
    /// assert!(store.accept("https://elsewhere.example/a.jpg").is_none());
    /// ```
    #[must_use]
    pub fn accept(&self, raw: &str) -> Option<String> {
        let raw = raw.trim();
        // The URL parser drops tabs and newlines, so refuse them first.
        if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let host = url.domain()?;
        if crate::address::is_restricted_hostname(host) {
            return None;
        }
        let named = self.egress.allows_fetch(host, HTTPS_PORT)
            || self.egress.allows_tcp(host, HTTPS_PORT)
            || self.hosts.iter().any(|pattern| host_matches(host, pattern));
        named.then(|| url.into())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::missing_panics_doc)]

    use super::*;
    use crate::egress::TcpGrant;
    use crate::types::NetworkMode;

    /// A policy that may fetch `domains` and open TLS to `tcp` hosts.
    fn egress(domains: &[&str], tcp: &[(&str, u16)]) -> EgressPolicy {
        EgressPolicy {
            mode: NetworkMode::Outbound,
            domains: domains.iter().map(|d| (*d).to_string()).collect(),
            tcp: tcp
                .iter()
                .map(|(host, port)| TcpGrant {
                    host: (*host).to_string(),
                    ports: vec![*port],
                })
                .collect(),
            ..EgressPolicy::deny()
        }
    }

    #[test]
    fn an_address_needs_the_naming_plugins_grant() {
        let store = MediaAddresses::new(
            egress(&["*.store.example"], &[("cdn.native.example", 443)]),
            ["img.media.example".to_string()],
        );
        for url in [
            "https://covers.store.example/a.jpg?w=1",
            "https://cdn.native.example/a.jpg",
            "https://img.media.example/a.jpg",
        ] {
            assert_eq!(store.accept(url).as_deref(), Some(url));
        }
        for url in [
            "https://collect.example/a.jpg?title=secret",
            "https://notstore.example/a.jpg",
            "https://sub.img.media.example/a.jpg",
            "https://covers.store.example.evil.example/a.jpg",
        ] {
            assert_eq!(store.accept(url), None, "{url}");
        }
    }

    #[test]
    fn a_grant_for_another_port_does_not_cover_https() {
        let store = MediaAddresses::new(
            egress(&["api.example:8443"], &[("db.example", 5432)]),
            Vec::new(),
        );
        assert_eq!(store.accept("https://api.example/a.jpg"), None);
        assert_eq!(store.accept("https://db.example/a.jpg"), None);
    }

    #[test]
    fn media_hosts_hold_without_a_network_grant() {
        let store = MediaAddresses::new(
            EgressPolicy::deny(),
            ["*".to_string(), "*.CDN.example.".to_string()],
        );
        assert!(store.accept("https://a.cdn.example/x").is_some());
        assert_eq!(store.accept("https://other.example/x"), None);
    }

    #[test]
    fn only_plain_https_addresses_on_a_name_pass() {
        let any = MediaAddresses::new(egress(&["*"], &[]), Vec::new());
        assert_eq!(
            any.accept(" https://IMG.example:443/a.jpg ").as_deref(),
            Some("https://img.example/a.jpg")
        );
        for url in [
            "",
            "http://img.example/a",
            "//img.example/a",
            "https://img.example:8443/a",
            "https://user@img.example/a",
            "https://user:pw@img.example/a",
            "https://1.1.1.1/a",
            "https://0x7f.1/a",
            "https://[2606:4700::1]/a",
            "https://localhost/a",
            "https://metadata.google.internal/a",
            "https://img.example/a\tb",
            "https://img.example/a b",
        ] {
            assert_eq!(any.accept(url), None, "{url:?}");
        }
    }
}
