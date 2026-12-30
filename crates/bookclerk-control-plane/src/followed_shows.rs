//! What a person sends to follow a show: the bodies of `POST /api/shows`
//! and `PUT /api/shows/{id}/follow`, read sans IO by [`parse_add_show`] and
//! [`parse_show_follow`] (the fuzzed boundary).
//!
//! A show is named by an address, and a members' address is a key to what
//! somebody pays for. So every address is kept like a password from here on:
//! `Debug` never prints one and no refusal repeats one. See
//! `docs/adr/followed-shows.md`.

use bookclerk_library::{EpisodeDownloads, ShowFollowChoice};
use bookclerk_node_proto::is_store_id;
use bookclerk_plugin_abi::MAX_SHOW_ADDRESS_BYTES;
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::error::{LibraryError, Result};

/// `POST /api/shows` body: the show to add and follow.
#[derive(utoipa::ToSchema)]
// Read by the schema only (no unknown fields); `AddShowFields` enforces it.
#[serde(deny_unknown_fields)]
pub struct AddShowBody {
    /// Where the show is read from: for a podcast, the address of its feed,
    /// or of a web page that names it.
    #[schema(value_type = String, example = "https://feeds.example.org/night-desk")]
    address: Zeroizing<String>,
    /// The store that reads it; left out, the one store here that takes an
    /// address.
    #[schema(value_type = Option<String>, example = "podcasts")]
    store: Option<String>,
    /// See [`ShowFollowBody`].
    #[schema(inline, value_type = Option<bool>, example = true)]
    notify: Option<bool>,
    /// See [`ShowFollowBody`].
    #[schema(value_type = Option<EpisodeDownloads>)]
    downloads: Option<EpisodeDownloads>,
}

/// [`AddShowBody`]'s fields as JSON carries them; read only from a JSON
/// object, never from an array.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddShowFields {
    /// See [`AddShowBody::address`].
    address: Zeroizing<String>,
    /// See [`AddShowBody::store`].
    #[serde(default)]
    store: Option<String>,
    /// See [`AddShowBody::notify`].
    #[serde(default)]
    notify: Option<bool>,
    /// See [`AddShowBody::downloads`].
    #[serde(default)]
    downloads: Option<EpisodeDownloads>,
}

impl<'de> Deserialize<'de> for AddShowBody {
    /// Reads the body from a JSON object only.
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let fields: AddShowFields =
            super::library_links::from_object(deserializer, "a JSON object with address")?;
        Ok(Self {
            address: fields.address,
            store: fields.store,
            notify: fields.notify,
            downloads: fields.downloads,
        })
    }
}

/// `PUT /api/shows/{id}/follow` body: what the caller wants of the show. A
/// field left out keeps its value.
#[derive(Debug, Clone, Copy, utoipa::ToSchema)]
// Read by the schema only (no unknown fields); `ShowFollowFields` enforces it.
#[serde(deny_unknown_fields)]
pub struct ShowFollowBody {
    /// Whether new episodes send the caller a notification; on for a new
    /// follow.
    #[schema(value_type = Option<bool>, example = true)]
    notify: Option<bool>,
    /// Which episodes are downloaded for the caller: `new` for a new follow
    /// brings the newest three, then each new one.
    #[schema(value_type = Option<EpisodeDownloads>)]
    downloads: Option<EpisodeDownloads>,
}

/// [`ShowFollowBody`]'s fields as JSON carries them; see [`AddShowFields`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShowFollowFields {
    /// See [`ShowFollowBody::notify`].
    #[serde(default)]
    notify: Option<bool>,
    /// See [`ShowFollowBody::downloads`].
    #[serde(default)]
    downloads: Option<EpisodeDownloads>,
}

impl<'de> Deserialize<'de> for ShowFollowBody {
    /// Reads the body from a JSON object only.
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let fields: ShowFollowFields = super::library_links::from_object(
            deserializer,
            "a JSON object with notify and downloads",
        )?;
        Ok(Self {
            notify: fields.notify,
            downloads: fields.downloads,
        })
    }
}

impl From<ShowFollowBody> for ShowFollowChoice {
    fn from(body: ShowFollowBody) -> Self {
        Self {
            notify: body.notify,
            downloads: body.downloads,
        }
    }
}

/// A validated [`AddShowBody`].
#[derive(Clone, PartialEq, Eq)]
pub struct AddShowAsk {
    /// The address: `https` or `http` with a host, no longer than
    /// [`MAX_SHOW_ADDRESS_BYTES`], with no spaces or control characters. A
    /// secret.
    pub address: Zeroizing<String>,
    /// The store that reads it, when the body named one.
    pub store: Option<String>,
    /// What the caller wants of the show.
    pub choice: ShowFollowChoice,
}

impl std::fmt::Debug for AddShowAsk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddShowAsk")
            .field("address", &"<redacted>")
            .field("store", &self.store)
            .field("choice", &self.choice)
            .finish()
    }
}

impl AddShowBody {
    /// Checks the body: a web address and, when one is named, a well-formed
    /// store id. Spaces around the address, as pasting leaves them, are
    /// dropped.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] naming the malformed field, never
    /// what it held.
    pub fn validate(self) -> Result<AddShowAsk> {
        let address = Zeroizing::new(self.address.trim().to_owned());
        if !is_show_address(&address) {
            return Err(LibraryError::Invalid(
                "the address must be a web address that starts with https:// or http://".into(),
            ));
        }
        if self.store.as_deref().is_some_and(|id| !is_store_id(id)) {
            return Err(LibraryError::Invalid("invalid store".into()));
        }
        Ok(AddShowAsk {
            address,
            store: self.store,
            choice: ShowFollowChoice {
                notify: self.notify,
                downloads: self.downloads,
            },
        })
    }
}

/// Whether `address` is an `https` or `http` URL with a host, within
/// [`MAX_SHOW_ADDRESS_BYTES`] and free of spaces and control characters.
fn is_show_address(address: &str) -> bool {
    // Spelled out, since a URL parser also takes `https:example.org`.
    let web = ["https://", "http://"].iter().any(|scheme| {
        address
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    });
    web && address.len() <= MAX_SHOW_ADDRESS_BYTES
        && !address.chars().any(|c| c.is_control() || c.is_whitespace())
        && url::Url::parse(address)
            .is_ok_and(|url| matches!(url.scheme(), "https" | "http") && url.has_host())
}

/// Parses and validates a `POST /api/shows` body from its raw bytes, sans
/// IO, the way the route reads it: JSON into [`AddShowBody`], then
/// [`AddShowBody::validate`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's JSON
/// shape (unknown or repeated fields, wrong types, no address) or a
/// malformed field. The message says where the JSON broke, never what it
/// held.
pub fn parse_add_show(body: &[u8]) -> Result<AddShowAsk> {
    serde_json::from_slice::<AddShowBody>(body)
        .map_err(|err| unreadable("show", &err))?
        .validate()
}

/// Parses a `PUT /api/shows/{id}/follow` body from its raw bytes, sans IO.
///
/// # Errors
///
/// As [`parse_add_show`].
pub fn parse_show_follow(body: &[u8]) -> Result<ShowFollowChoice> {
    serde_json::from_slice::<ShowFollowBody>(body)
        .map(ShowFollowChoice::from)
        .map_err(|err| unreadable("show follow", &err))
}

/// The refusal of a body that is not its JSON shape. The parser's own words
/// can repeat a value, and a value here can be somebody's key.
fn unreadable(what: &str, err: &serde_json::Error) -> LibraryError {
    LibraryError::Invalid(format!(
        "the {what} body can't be read at line {}, column {}",
        err.line(),
        err.column()
    ))
}
