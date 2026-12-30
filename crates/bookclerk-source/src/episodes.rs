//! Types of [`crate::ContentSource::list_episodes`]: asking a store for a
//! show's episodes, and what stopped it.
//!
//! See `docs/adr/followed-shows.md`.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// Shortest path and query of an address that log redaction hides alone.
const MIN_SECRET_PATH_BYTES: usize = 16;

/// Where a show is read from when a patron named it by address (a podcast
/// feed).
///
/// A member's feed carries its key in the address, so every address is kept
/// like a password: sealed at rest, hidden from logs for as long as a value
/// is held, and `Debug` never prints it.
#[derive(Clone)]
pub struct ShowAddress {
    /// The URL as given, without spaces around it.
    address: String,
    /// Keeps the address, and what a site would repeat of it, with log
    /// redaction until the last clone is dropped.
    _held: Arc<[bookclerk_config::SecretHold]>,
}

impl PartialEq for ShowAddress {
    fn eq(&self, other: &Self) -> bool {
        self.address == other.address
    }
}

impl Eq for ShowAddress {}

impl ShowAddress {
    /// Takes `address` as a show's address.
    ///
    /// # Arguments
    ///
    /// * `address` - An `https` or `http` URL. A name and password in it are
    ///   kept: some members' feeds are given out that way.
    ///
    /// # Returns
    ///
    /// The address without spaces around it, or `None` when it is no such
    /// URL, names no host or is over
    /// [`bookclerk_plugin_abi::MAX_SHOW_ADDRESS_BYTES`].
    #[must_use]
    pub fn parse(address: &str) -> Option<Self> {
        let address = address.trim();
        if address.len() > bookclerk_plugin_abi::MAX_SHOW_ADDRESS_BYTES
            || address.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        let url = url::Url::parse(address).ok()?;
        if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
            return None;
        }
        let mut held = vec![
            bookclerk_config::hold_secret(address),
            bookclerk_config::hold_secret(url.as_str()),
        ];
        // What a site's own error page would repeat. A short path (`/feed`)
        // is no secret, and hiding it would blank other log lines.
        let rest = &url[url::Position::BeforePath..url::Position::AfterQuery];
        if rest.len() >= MIN_SECRET_PATH_BYTES {
            held.push(bookclerk_config::hold_secret(rest));
        }
        Some(Self {
            address: address.to_owned(),
            _held: held.into(),
        })
    }

    /// The address itself, for the store's call and for sealing. Never log
    /// it or put it in an answer.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.address
    }

    /// The name of the site it is on, the only part a page may show.
    #[must_use]
    pub fn site(&self) -> String {
        url::Url::parse(&self.address)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// Whether the address carries a name or a password of its own, which
    /// only one person's feed does.
    #[must_use]
    pub fn names_a_person(&self) -> bool {
        url::Url::parse(&self.address)
            .is_ok_and(|url| !url.username().is_empty() || url.password().is_some())
    }
}

impl fmt::Debug for ShowAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShowAddress(<redacted>)")
    }
}

/// The show an episode belongs to, as its store needs it named to fetch the
/// episode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeShow {
    /// The show's product id at the store.
    pub id: String,
    /// The show's address, for a store that finds shows by address.
    pub address: Option<ShowAddress>,
}

/// One [`crate::ContentSource::list_episodes`] request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeQuery {
    /// The show's product id at the store; empty when `address` names a show
    /// the library does not follow yet.
    pub show_id: String,
    /// The show's address, for a store that finds shows by address.
    pub address: Option<ShowAddress>,
    /// Token from the show's last read; empty reads every episode.
    pub token: String,
    /// Cursor from the previous page; empty for the first page.
    pub cursor: String,
}

/// How a store lists shows ([`crate::ContentSource::show_support`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShowSupport {
    /// It lists none.
    #[default]
    None,
    /// By product ids found in its own catalog
    /// (`CatalogCapabilities.episodeListing`).
    ByProductId,
    /// By an address a patron gives (`CatalogCapabilities.showAddresses`).
    ByAddress,
}

/// Why a store could not list a show's episodes.
#[derive(Debug, thiserror::Error)]
pub enum EpisodeListError {
    /// The store has no show there: the address answers with something else,
    /// or the show is gone.
    #[error("{0}")]
    NotFound(String),
    /// The show asks who is reading: a member's feed whose sign-in failed.
    #[error("{0}")]
    SignInNeeded(String),
    /// The store asked to be left alone, for as long as it said.
    #[error("rate limited by the store")]
    RateLimited(Option<Duration>),
    /// Anything else: the site did not answer, or the reply broke a rule.
    #[error("{0}")]
    Failed(String),
}

/// What an address keeps to itself, and what it is.
#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::expect_used)]
mod tests {
    use super::*;

    /// Only web addresses with a host are taken, trimmed.
    #[test]
    fn an_address_is_a_web_url_with_a_host() {
        for good in [
            "https://example.org/feed.xml",
            " http://example.org/a?key=b ",
            "https://me:pw@example.org/feed",
        ] {
            let address = ShowAddress::parse(good).expect(good);
            assert_eq!(address.expose(), good.trim());
            assert_eq!(address.site(), "example.org");
        }
        let long = format!("https://example.org/{}", "a".repeat(2048));
        for bad in [
            "",
            "example.org/feed",
            "ftp://example.org/a",
            "https://",
            "https://a b.org/",
            &long,
        ] {
            assert_eq!(ShowAddress::parse(bad), None, "{bad}");
        }
    }

    /// `Debug` shows nothing of it, and a name in it is noticed.
    #[test]
    fn an_address_is_never_printed() {
        let member = ShowAddress::parse("https://me:pw@example.org/feed").expect("parses");
        assert!(member.names_a_person());
        assert_eq!(format!("{member:?}"), "ShowAddress(<redacted>)");
        let open = ShowAddress::parse("https://example.org/feed").expect("parses");
        assert!(!open.names_a_person());
    }
}
